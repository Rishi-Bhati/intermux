package io.github.rishibhati.intermux.widget

import android.app.Activity
import android.content.Intent
import android.content.pm.ShortcutManager
import android.os.Bundle
import android.widget.Toast
import io.github.rishibhati.intermux.Core
import io.github.rishibhati.intermux.ui.MainActivity
import io.github.rishibhati.intermux.vpn.VpnConsent
import org.json.JSONObject

/**
 * Runs a shortcut without showing anything: open an app through a lane, Turn on, Turn off. It is an
 * activity, so Android lets it start the VPN. It stays (invisible) until the op is done.
 */
class ShortcutActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        when (intent?.action) {
            Shortcuts.ACTION_TURN_OFF -> {
                Core.get(this).vpn.stopFromUser()
                finish()
            }
            Shortcuts.ACTION_TURN_ON -> turnOn()
            Shortcuts.ACTION_OPEN_THROUGH -> openThrough()
            else -> finish()
        }
    }

    private fun openMain(lane: String? = null, app: String? = null, action: String? = null) {
        val i = Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        lane?.let { i.putExtra(Links.EXTRA_LANE, it) }
        app?.let { i.putExtra(Links.EXTRA_APP, it) }
        action?.let { i.putExtra(Links.EXTRA_ACTION, it) }
        startActivity(i)
    }

    private fun turnOn() {
        if (VpnConsent.missing(this)) {
            openMain(action = Links.DO_CONSENT)
            finish()
            return
        }
        val core = Core.get(this)
        Thread({
            runCatching { core.vpn.restoreAll() }
            runOnUiThread { finish() }
        }, "intermux-shortcut").start()
    }

    private fun openThrough() {
        val pkg = intent.getStringExtra(Links.EXTRA_APP).orEmpty()
        val name = intent.getStringExtra(Links.EXTRA_NAME).orEmpty().ifEmpty { pkg }
        val hint = intent.getStringExtra(Links.EXTRA_LANE).orEmpty()
        val identity = intent.getStringExtra(Links.EXTRA_LANE_ID).orEmpty()
        val sm = getSystemService(ShortcutManager::class.java)
        val id = Shortcuts.id(pkg, identity)
        runCatching { sm?.reportShortcutUsed(id) }
        if (pkg.isEmpty() || !WidgetStore.installed(this, pkg)) {
            runCatching { sm?.disableShortcuts(listOf(id), "App removed") }
            openMain()
            finish()
            return
        }
        if (VpnConsent.missing(this)) {
            openMain(action = Links.DO_CONSENT)
            finish()
            return
        }
        val core = Core.get(this)
        Thread({
            val snap = WidgetOps.snapshot(core)
            val model = snap?.let { WidgetModel.build(it) }
            // Today's lane for the saved identity (a SIM's lane name can change), else the old name.
            val lane = model?.lanes?.firstOrNull { it.identity == identity } ?: model?.lanes?.firstOrNull { it.name == hint }
            if (model == null || lane == null || lane.problem != null) {
                // Never open the app on the wrong network: show the lane and why instead.
                runOnUiThread {
                    openMain(lane = lane?.name ?: hint)
                    finish()
                }
                return@Thread
            }
            val error = if (model.app(pkg)?.lane == lane.name) {
                val reply = runCatching {
                    JSONObject(core.bridge.callBlocking("start_app", JSONObject().put("iface", lane.name).put("app", pkg)))
                }.getOrNull()
                val err = reply?.let { WidgetOps.error(it) } ?: if (reply == null) "InterMux is not answering." else null
                // The bridge opens the app when the engine says so; otherwise bring it to the front here.
                if (err == null && reply?.optJSONObject("result")?.optBoolean("launch") != true) core.catalog.launch(pkg)
                err
            } else {
                WidgetOps.switchNow(core, pkg, name, lane.name).also { if (it == null) core.catalog.launch(pkg) }
            }
            runOnUiThread {
                if (error != null) {
                    Toast.makeText(this, "$name: $error", Toast.LENGTH_LONG).show()
                    openMain(lane = lane.name, app = pkg)
                }
                finish()
            }
        }, "intermux-shortcut").start()
    }
}
