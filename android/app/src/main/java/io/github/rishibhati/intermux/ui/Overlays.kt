package io.github.rishibhati.intermux.ui

import android.graphics.drawable.ColorDrawable
import android.text.Editable
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.BaseAdapter
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.PopupWindow
import android.widget.ScrollView
import io.github.rishibhati.intermux.apps.AppEntry
import org.json.JSONObject

/** The desktop dialogs (`dialogs.rs`) and the Add app popup, drawn as overlays in the same style. */
object Overlays {
    /** The dialog card: PANEL, BORDER edge, padding 22, title 24 and its line. */
    private fun card(a: MainActivity, title: String, detail: String?): LinearLayout {
        val ui = a.ui
        return ui.col(gap = 16).apply {
            if (ui.p.material) {
                // The Material dialog or bottom sheet draws the surface.
                setPadding(ui.dp(24), ui.dp(8), ui.dp(24), ui.dp(16))
            } else {
                background = ui.rect(ui.p.panel, 8f, ui.p.border)
                setPadding(ui.dp(22), ui.dp(22), ui.dp(22), ui.dp(16))
                elevation = ui.dpf(12f)
            }
            addView(ui.col(gap = 6).apply {
                addView(ui.copy(title, 24f, 700, Tone.TEXT).apply { isAccessibilityHeading = true })
                if (detail != null) addView(ui.copy(detail, 14f, 450, Tone.MUTED))
            })
            contentDescription = title
        }
    }

    private fun actions(a: MainActivity, vararg buttons: View): View = a.ui.row(gap = 8).apply {
        gravity = Gravity.END or Gravity.CENTER_VERTICAL
        buttons.forEach { addView(it) }
    }

    private fun cancel(a: MainActivity) = a.ui.dialogButton("Cancel") { a.closeOverlay() }

    fun confirm(a: MainActivity, title: String, detail: String, label: String, danger: Boolean, action: () -> Unit) {
        val c = card(a, title, detail)
        c.addView(actions(a, cancel(a), a.ui.dialogButton(label, if (danger) ButtonKind.DANGER else ButtonKind.PRIMARY) {
            a.closeOverlay()
            action()
        }), a.ui.fill())
        a.showOverlay(c)
    }

    /** The first route: one line on why Android asks, then Android's own VPN dialog. */
    fun setup(a: MainActivity, then: () -> Unit) {
        val c = card(a, "Allow InterMux to route apps",
            "InterMux sends the apps you route through the network you pick, using Android's VPN feature. Android asks you once to allow it.")
        c.addView(actions(a, cancel(a), a.ui.dialogButton("Continue", ButtonKind.PRIMARY) {
            a.closeOverlay()
            then()
        }), a.ui.fill())
        a.showOverlay(c)
    }

    /** Before the last route goes while Always-on VPN blocks connections without a VPN. */
    fun lockdownWarning(a: MainActivity, action: () -> Unit) {
        confirm(a, "Remove the last route?",
            "InterMux is your Always-on VPN with \"Block connections without VPN\" on. Without routes the VPN stops, and Android then blocks the internet for every app until a route is added again.",
            "Remove route", danger = true, action = action)
    }

    // ---- Move ----------------------------------------------------------------------------------

    /** "Move application": the other connected networks. Moves on Android never restart the app. */
    fun moveTo(a: MainActivity, r: Route) {
        val s = a.snap ?: return
        val c = card(a, "Move application", "Choose a different interface for ${r.name}. " + Words.moveNote(r.name, s.reconnectOnMove))
        val targets = s.moveTargets(r.iface)
        if (targets.isEmpty()) {
            c.addView(a.ui.copy("Connect to a network before creating a route.", 13f, 450, Tone.MUTED))
        }
        for (lane in targets) {
            c.addView(laneChoice(a, lane) {
                a.closeOverlay()
                a.move(r, lane.name)
            }, a.ui.fill())
        }
        c.addView(actions(a, cancel(a)), a.ui.fill())
        a.showOverlay(c, sheet = true)
    }

    /** A network to pick: colour dot, kind, interface (the composer's network list). */
    private fun laneChoice(a: MainActivity, lane: Lane, pick: () -> Unit): View {
        val ui = a.ui
        return ui.row(gap = 10).apply {
            minimumHeight = ui.dp(52)
            setPadding(ui.dp(12), 0, ui.dp(12), 0)
            if (ui.p.material) {
                background = ui.pressedBg(ui.rect(ui.p.panel, 16f), ui.p.hover)
                addView(ui.mark(Words.glyph(lane), Words.routeTone(lane), false))
            } else {
                background = ui.pressedBg(ui.rect(ui.p.panel, 5f, ui.p.line), ui.p.hover)
                addView(View(a).apply { background = ui.rect(ui.p[Words.routeTone(lane)], 2f) }, ui.size(10, 10))
            }
            addView(ui.copy(Words.kind(lane), 15f, 650, Tone.TEXT))
            addView(ui.mono(Words.subtitle(lane), 11f, Tone.MUTED).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END }, ui.weighted())
            if (lane.unavailable) addView(ui.copy("Not in use", 11f, 600, Tone.AMBER))
            else if (lane.cellular) addView(ui.copy("Mobile data", 11f, 600, Tone.FAINT))
            contentDescription = "${Words.kind(lane)} ${lane.title}"
            setOnClickListener { pick() }
        }
    }

    /** "Route <app> through…" after picking an app from "+ Route an app". */
    private fun chooseLane(a: MainActivity, app: AppEntry) {
        val s = a.snap ?: return
        val c = card(a, "Route ${app.label} through…", "Choose the connection it should use.")
        val lanes = s.lanes.filter { it.routable }
        if (lanes.isEmpty()) c.addView(a.ui.copy("Connect to a network before creating a route.", 13f, 450, Tone.MUTED))
        for (lane in lanes) {
            c.addView(laneChoice(a, lane) {
                a.closeOverlay()
                a.route(app.packageName, app.label, lane.name)
            }, a.ui.fill())
        }
        c.addView(actions(a, cancel(a)), a.ui.fill())
        a.showOverlay(c, sheet = true)
    }

    // ---- Add app -------------------------------------------------------------------------------

    /** The Add app popup: search, recent apps first, then every app with a launcher entry. */
    fun addApp(a: MainActivity, iface: String?) {
        val ui = a.ui
        val title = iface?.let { a.laneTitle(it) }
        val c = card(a, "Add app", if (title != null) "Choose an app to route through $title." else "Choose an application and the connection it should use.")
        val (box, search) = ui.field("Search installed apps", "Search by name or package…", "")
        c.addView(box, ui.fill())
        val adapter = AppAdapter(a, iface)
        val list = ListView(a).apply {
            this.adapter = adapter
            divider = null
            selector = ColorDrawable(0)
            isVerticalScrollBarEnabled = true
            // Inside a bottom sheet (Material You) the list scrolls before the sheet drags.
            isNestedScrollingEnabled = true
            setOnItemClickListener { _, _, pos, _ ->
                val app = adapter.getItem(pos)
                a.closeOverlay()
                if (iface != null) a.route(app.packageName, app.label, iface) else chooseLane(a, app)
            }
        }
        val height = (a.resources.displayMetrics.heightPixels * 0.45f).toInt().coerceIn(ui.dp(180), ui.dp(420))
        c.addView(list, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, height))
        c.addView(actions(a, cancel(a)), ui.fill())
        search.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
            override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
            override fun afterTextChanged(s: Editable?) = adapter.filter(s?.toString().orEmpty())
        })
        a.showOverlay(c, top = true, sheet = true)
        Thread {
            val apps = a.core.catalog.list()
            a.runOnUiThread { adapter.load(apps) }
        }.start()
    }

    private class AppAdapter(private val a: MainActivity, private val iface: String?) : BaseAdapter() {
        private var all: List<AppEntry> = emptyList()
        private var shown: List<AppEntry> = emptyList()
        private var query = ""
        private val recent = a.recent()
        private val routedHere = iface?.let { name -> a.snap?.routesOn(name)?.map { it.app }?.toSet() }.orEmpty()

        fun load(apps: List<AppEntry>) {
            val order = recent.withIndex().associate { it.value to it.index }
            all = apps.sortedWith(compareBy({ order[it.packageName] ?: Int.MAX_VALUE }, { it.label.lowercase() }))
            filter(query)
        }

        fun filter(q: String) {
            query = q.trim().lowercase()
            shown = if (query.isEmpty()) all else all.filter { it.label.lowercase().contains(query) || it.packageName.lowercase().contains(query) }
            notifyDataSetChanged()
        }

        override fun getCount() = shown.size
        override fun getItem(position: Int) = shown[position]
        override fun getItemId(position: Int) = position.toLong()

        override fun getView(position: Int, convertView: View?, parent: ViewGroup?): View {
            val ui = a.ui
            val app = shown[position]
            val tag = when {
                app.packageName in routedHere -> "Routed"
                app.packageName in recent -> "Recent"
                else -> null
            }
            return ui.row(gap = 10).apply {
                minimumHeight = ui.dp(56)
                setPadding(ui.dp(10), ui.dp(6), ui.dp(10), ui.dp(6))
                background = if (ui.p.material) ui.pressedBg(ui.rect(0, 16f), ui.p.hover) else ui.pressedBg(ui.rect(ui.p.panel, 5f), ui.p.hover)
                addView(ui.appIcon(a.icon(app.packageName, ui.dp(27)), Tone.FOCUS, 33))
                addView(ui.col(gap = 2).apply {
                    addView(ui.copy(app.label, 14f, 630, Tone.TEXT).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END })
                    addView(ui.mono(app.packageName, 11f, Tone.MUTED).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END })
                }, ui.weighted())
                if (tag != null) addView(ui.copy(tag, 12f, 500, Tone.FAINT))
                contentDescription = app.label + (tag?.let { ", $it" } ?: "")
                layoutParams = android.widget.AbsListView.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
            }
        }
    }

    // ---- DNS and speed limit -------------------------------------------------------------------

    fun dns(a: MainActivity, lane: Lane) {
        val ui = a.ui
        val c = card(a, "DNS servers", "These settings apply to apps routed through ${lane.title}.")
        val current = if (lane.dnsAuto) "" else lane.dns.joinToString(", ")
        val (box, edit) = ui.field("IPv4 nameservers", "Automatic", current)
        c.addView(box, ui.fill())
        c.addView(ui.picks().apply {
            addView(ui.pick("Automatic") { edit.setText("") })
            for ((label, servers) in DnsPresets.list) addView(ui.pick(label) { edit.setText(servers.joinToString(", ")) })
            a.prefs.getString("last_dns", null)?.takeIf { it.isNotEmpty() && DnsPresets.list.none { p -> p.second.joinToString(", ") == it } }?.let { last ->
                addView(ui.pick(last) { edit.setText(last) })
            }
        }, ui.fill())
        val error = ui.copy("", 13f, 550, Tone.AMBER).apply { visibility = View.GONE }
        c.addView(error)
        c.addView(actions(a, cancel(a), ui.dialogButton("Save changes", ButtonKind.PRIMARY) {
            DnsPresets.parse(edit.text.toString()).fold(
                onSuccess = { servers ->
                    a.closeOverlay()
                    val value: Any = servers?.let { org.json.JSONArray(it) } ?: "auto"
                    if (servers != null) a.prefs.edit().putString("last_dns", servers.joinToString(", ")).apply()
                    a.run("set_dns", JSONObject().put("iface", lane.name).put("dns", value))
                },
                onFailure = { e -> error.text = e.message; error.visibility = View.VISIBLE },
            )
        }), ui.fill())
        a.showOverlay(scrollable(a, c), top = true)
    }

    fun limit(a: MainActivity, lane: Lane) {
        val ui = a.ui
        val c = card(a, "Speed limit", "These settings apply to apps routed through ${lane.title}.")
        fun v(x: Double?) = x?.let { if (it == Math.floor(it)) it.toLong().toString() else it.toString() } ?: ""
        val (downBox, down) = ui.field("Download limit", "Mbit/s", v(lane.limitDown), numeric = true)
        val (upBox, up) = ui.field("Upload limit", "Mbit/s", v(lane.limitUp), numeric = true)
        c.addView(ui.row(gap = 10).apply {
            addView(downBox, ui.weighted())
            addView(upBox, ui.weighted())
        }, ui.fill())
        c.addView(ui.copy("Leave a field empty for no limit.", 12f, 450, Tone.FAINT))
        val error = ui.copy("", 13f, 550, Tone.AMBER).apply { visibility = View.GONE }
        c.addView(error)
        c.addView(actions(a, cancel(a), ui.dialogButton("Save changes", ButtonKind.PRIMARY) {
            val d = parseLimit(down.text.toString())
            val u = parseLimit(up.text.toString())
            val bad = d.exceptionOrNull() ?: u.exceptionOrNull()
            if (bad != null) {
                error.text = bad.message
                error.visibility = View.VISIBLE
                return@dialogButton
            }
            a.closeOverlay()
            a.run("set_limit", JSONObject().put("iface", lane.name)
                .put("down", d.getOrNull() ?: JSONObject.NULL).put("up", u.getOrNull() ?: JSONObject.NULL))
        }), ui.fill())
        a.showOverlay(scrollable(a, c), top = true)
    }

    private fun scrollable(a: MainActivity, card: View): View = ScrollView(a).apply {
        addView(card)
        isFillViewport = false
    }

    // ---- row menu ------------------------------------------------------------------------------

    /** The ⋯ menu on an app row: every row action, also for TalkBack users who cannot drag. */
    fun rowMenu(a: MainActivity, anchor: View, r: Route) {
        val ui = a.ui
        val s = a.snap ?: return
        val idle = a.busy == null
        val status = Words.routeStatus(r)
        if (ui.p.material) {
            materialMenu(a, anchor, r, idle, status, s)
            return
        }
        val menu = ui.col().apply { setPadding(0, ui.dp(4), 0, ui.dp(4)) }
        // The menu scrolls when the screen has no room for all of it.
        val scroll = ScrollView(a).apply {
            background = ui.rect(ui.p.panel, 6f, ui.p.border)
            ui.clipRounded(this, 6f)
            elevation = ui.dpf(10f)
            addView(menu)
        }
        val popup = PopupWindow(scroll, ui.dp(220), ViewGroup.LayoutParams.WRAP_CONTENT, true).apply {
            setBackgroundDrawable(ColorDrawable(0))
            elevation = ui.dpf(10f)
        }
        fun item(label: String, enabled: Boolean, danger: Boolean = false, act: () -> Unit) {
            menu.addView(ui.copy(label, 14f, 600, if (!enabled) ui.p.faint else if (danger) ui.p[Tone.RED] else ui.p.text).apply {
                gravity = Gravity.CENTER_VERTICAL
                minHeight = ui.dp(48)
                setPadding(ui.dp(14), 0, ui.dp(14), 0)
                background = ui.pressedBg(ui.rect(0, 0f), ui.p.hover)
                isEnabled = enabled
                ui.asButton(this)
                setOnClickListener {
                    popup.dismiss()
                    act()
                }
            }, ui.fill())
        }
        item("Details", true) { a.select(Selection.App(r.key)) }
        item("Start", idle && status != "starting" && status != "waiting") { a.startApp(r) }
        item("Move to…", idle && s.moveTargets(r.iface).isNotEmpty()) { moveTo(a, r) }
        item("Remove route", idle) { a.removeRoute(r) }
        item("Forget", idle) { a.run("forget_route", JSONObject().put("iface", r.iface).put("app", r.app), r.name) }
        a.showMenu(popup, anchor)
    }

    /** Material You: the same row actions in a Material popup menu. */
    private fun materialMenu(a: MainActivity, anchor: View, r: Route, idle: Boolean, status: String, s: Snap) {
        val menu = androidx.appcompat.widget.PopupMenu(a.ui.context, anchor, Gravity.END)
        val actions = ArrayList<() -> Unit>()
        fun item(label: String, enabled: Boolean, act: () -> Unit) {
            menu.menu.add(0, actions.size, actions.size, label).isEnabled = enabled
            actions.add(act)
        }
        item("Details", true) { a.select(Selection.App(r.key)) }
        item("Start", idle && status != "starting" && status != "waiting") { a.startApp(r) }
        item("Move to…", idle && s.moveTargets(r.iface).isNotEmpty()) { moveTo(a, r) }
        item("Remove route", idle) { a.removeRoute(r) }
        item("Forget", idle) { a.run("forget_route", JSONObject().put("iface", r.iface).put("app", r.app), r.name) }
        menu.setOnMenuItemClickListener { actions[it.itemId](); true }
        menu.show()
    }
}
