package io.github.rishibhati.intermux.debug

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.graphics.Typeface
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.widget.ArrayAdapter
import android.widget.Button
import android.widget.CheckBox
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Spinner
import android.widget.TextView
import android.widget.Toast
import io.github.rishibhati.intermux.BuildInfo
import io.github.rishibhati.intermux.Core
import io.github.rishibhati.intermux.apps.AppEntry
import io.github.rishibhati.intermux.bridge.FakeSupport
import io.github.rishibhati.intermux.bridge.RealEngine
import io.github.rishibhati.intermux.vpn.VpnConsent
import org.json.JSONArray
import org.json.JSONObject

/** Throwaway debug screen: networks, apps, routes and the raw snapshot. The real UI replaces it. */
class DebugActivity : Activity() {
    private lateinit var core: Core
    private val main = Handler(Looper.getMainLooper())
    private lateinit var status: TextView
    private lateinit var networksBox: LinearLayout
    private lateinit var routesBox: LinearLayout
    private lateinit var raw: TextView
    private lateinit var appSpinner: Spinner
    private lateinit var netSpinner: Spinner
    private var apps: List<AppEntry> = emptyList()
    private var lanes: List<Pair<String, String>> = emptyList() // iface to title
    private val poll = object : Runnable {
        override fun run() {
            refresh()
            main.postDelayed(this, 2000)
        }
    }

    private fun dp(v: Int) = (v * resources.displayMetrics.density).toInt()

    private fun text(s: String, mono: Boolean = false) = TextView(this).apply {
        text = s
        if (mono) { typeface = Typeface.MONOSPACE; textSize = 11f }
        setPadding(0, dp(2), 0, dp(2))
    }

    private fun button(label: String, onClick: () -> Unit) = Button(this).apply {
        text = label
        isAllCaps = false
        setOnClickListener { onClick() }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        core = Core.get(this)
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(12), dp(12), dp(12))
        }
        root.addView(text(BuildInfo.describe(this)))
        status = text("")
        root.addView(status)

        val fake = CheckBox(this).apply {
            text = "Use the fake engine (restart to apply)"
            isEnabled = RealEngine.AVAILABLE
            isChecked = FakeSupport.wanted(this@DebugActivity, RealEngine.AVAILABLE)
            setOnCheckedChangeListener { _, on ->
                FakeSupport.setWanted(this@DebugActivity, on)
                Toast.makeText(this@DebugActivity, "Restarting", Toast.LENGTH_SHORT).show()
                main.postDelayed({ android.os.Process.killProcess(android.os.Process.myPid()) }, 400)
            }
        }
        root.addView(fake)

        val row = LinearLayout(this)
        row.addView(button("Allow VPN") { core.bridge.call("setup_engine", JSONObject()) { toast(it) } })
        row.addView(button("Wi-Fi name") {
            requestPermissions(arrayOf(Manifest.permission.ACCESS_FINE_LOCATION), 1)
        })
        row.addView(button("Notifications") {
            if (Build.VERSION.SDK_INT >= 33) requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 2)
        })
        root.addView(row)
        val row2 = LinearLayout(this)
        row2.addView(button("Stop VPN") { core.vpn.stopFromUser() })
        row2.addView(button("Report") { core.bridge.call("save_report", JSONObject()) { r -> toast(r); core.bridge.call("open_report", JSONObject()) { } } })
        row2.addView(button("Refresh") { refresh() })
        root.addView(row2)

        root.addView(heading("Networks"))
        networksBox = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        root.addView(networksBox)

        root.addView(heading("Route an app"))
        appSpinner = Spinner(this)
        netSpinner = Spinner(this)
        root.addView(appSpinner)
        root.addView(netSpinner)
        root.addView(button("Route it") { routeSelected() })

        root.addView(heading("Routes"))
        routesBox = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        root.addView(routesBox)

        root.addView(heading("Raw snapshot"))
        raw = text("", mono = true).apply { setTextIsSelectable(true) }
        root.addView(raw)

        setContentView(ScrollView(this).apply {
            addView(root, ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
        })

        Thread {
            apps = core.catalog.list()
            main.post {
                appSpinner.adapter = ArrayAdapter(this, android.R.layout.simple_spinner_dropdown_item, apps.map { "${it.label}  (${it.packageName})" })
            }
        }.start()
    }

    private fun heading(s: String) = text(s).apply { typeface = Typeface.DEFAULT_BOLD; setPadding(0, dp(14), 0, dp(4)) }

    private fun toast(s: String) = Toast.makeText(this, s.take(200), Toast.LENGTH_LONG).show()

    override fun onResume() {
        super.onResume()
        VpnConsent.attach(this)
        poll.run()
    }

    override fun onPause() {
        main.removeCallbacks(poll)
        VpnConsent.detach(this)
        super.onPause()
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (!VpnConsent.onActivityResult(requestCode, resultCode)) {
            @Suppress("DEPRECATION") super.onActivityResult(requestCode, resultCode, data)
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == 1) core.monitor.refresh()
    }

    private fun routeSelected() {
        val app = apps.getOrNull(appSpinner.selectedItemPosition) ?: return
        val lane = lanes.getOrNull(netSpinner.selectedItemPosition) ?: return
        val op = JSONObject().put("iface", lane.first).put("app", app.packageName).put("name", app.label)
        core.bridge.call("batch", JSONObject().put("ops", JSONArray().put(op))) { reply ->
            toast(reply)
            refresh()
        }
    }

    private fun refresh() {
        core.bridge.call("snapshot", JSONObject()) { reply ->
            val parsed = try { JSONObject(reply) } catch (e: Exception) { return@call }
            if (!parsed.optBoolean("ok")) {
                status.text = "snapshot failed: ${parsed.optString("error")}"
                return@call
            }
            val snap = parsed.getJSONObject("result")
            raw.text = snap.toString(2)
            val engine = snap.optJSONObject("engine")
            status.text = "engine ${core.engine.kind} ${core.engine.version()}  |  needs setup: ${engine?.optBoolean("needs_setup")}  vpn: ${engine?.optBoolean("vpn_active")}  other vpn: ${engine?.optBoolean("other_vpn")}"
            showNetworks(snap.optJSONArray("interfaces") ?: JSONArray())
            showRoutes(snap.optJSONArray("bindings") ?: JSONArray())
        }
    }

    private fun showNetworks(list: JSONArray) {
        networksBox.removeAllViews()
        val found = ArrayList<Pair<String, String>>()
        for (i in 0 until list.length()) {
            val n = list.getJSONObject(i)
            val title = n.optString("title")
            networksBox.addView(text("${title}  [${n.optString("kind")}, ${n.optString("name")}]  ${n.optString("state")}${if (n.optBoolean("default")) "  default" else ""}\n    ${n.optJSONArray("ipv4")}  gw ${n.opt("gateway")}"))
            if (n.optString("state") == "up") found.add(n.optString("name") to title)
        }
        if (found != lanes) {
            lanes = found
            netSpinner.adapter = ArrayAdapter(this, android.R.layout.simple_spinner_dropdown_item, found.map { "${it.second} (${it.first})" })
        }
    }

    private fun showRoutes(list: JSONArray) {
        routesBox.removeAllViews()
        if (list.length() == 0) routesBox.addView(text("No routes"))
        for (i in 0 until list.length()) {
            val b = list.getJSONObject(i)
            val row = LinearLayout(this).apply { gravity = android.view.Gravity.CENTER_VERTICAL }
            val label = text("${b.optString("name")} -> ${b.optString("iface")}  ${b.optString("status")}${if (b.optBoolean("running")) " (active)" else ""}")
            row.addView(label, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
            val iface = b.optString("iface")
            val app = b.optString("app")
            row.addView(button("Move") { chooseLane(iface, app) })
            row.addView(button("Remove") {
                core.bridge.call("remove_route", JSONObject().put("iface", iface).put("app", app)) { toast(it); refresh() }
            })
            routesBox.addView(row)
        }
    }

    private fun chooseLane(from: String, app: String) {
        val others = lanes.filter { it.first != from }
        AlertDialog.Builder(this)
            .setTitle("Move to")
            .setItems(others.map { it.second }.toTypedArray()) { _, which ->
                val args = JSONObject().put("iface", from).put("app", app).put("to", others[which].first)
                core.bridge.call("move_app", args) { toast(it); refresh() }
            }
            .show()
    }
}
