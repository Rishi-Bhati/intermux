package io.github.rishibhati.intermux.widget

import android.content.Intent
import io.github.rishibhati.intermux.AppLog
import io.github.rishibhati.intermux.Core
import io.github.rishibhati.intermux.vpn.IntermuxVpnService
import io.github.rishibhati.intermux.vpn.Notifications
import org.json.JSONObject

/** Route ops started from widgets, shortcuts and the Move to… sheet. All calls block: never the main thread. */
object WidgetOps {
    fun snapshot(core: Core): JSONObject? = runCatching {
        JSONObject(core.bridge.callBlocking("snapshot")).takeIf { it.optBoolean("ok") }?.optJSONObject("result")
    }.getOrNull()

    /** Moves [pkg] to lane [to] ("" = the default network) from a fresh snapshot. Null when done, else why not. */
    fun switchNow(core: Core, pkg: String, name: String, to: String): String? {
        val snap = snapshot(core) ?: return "InterMux is not answering."
        val model = WidgetModel.build(snap)
        val (op, args) = SwitchModel.op(model, pkg, name, to) ?: return null
        val reply = runCatching { JSONObject(core.bridge.callBlocking(op, args)) }.getOrNull() ?: return "The move failed."
        error(reply)?.let { return it }
        WidgetPrefs.noteLane(core.context, pkg, to)
        return null
    }

    /** The error words of a reply, including a failed `batch` item; null when it worked. */
    fun error(reply: JSONObject): String? {
        if (!reply.optBoolean("ok")) return message(reply)
        val item = reply.optJSONArray("result")?.optJSONObject(0) ?: return null
        return if (item.has("ok") && !item.optBoolean("ok")) message(item) else null
    }

    private fun message(o: JSONObject): String {
        val e = o.opt("error")
        val text = when (e) {
            is JSONObject -> e.optString("message").ifEmpty { e.optString("code") }
            is String -> e
            else -> o.optString("message")
        }
        return text.ifEmpty { "The move failed." }
    }

    /** `ACTION_WIDGET_OP` in the VPN service: Turn on, or a one-tap move. The service stops after if no VPN is needed. */
    fun runInService(service: IntermuxVpnService, intent: Intent) {
        val op = intent.getStringExtra(Links.EXTRA_OP).orEmpty()
        val app = intent.getStringExtra(Links.EXTRA_APP).orEmpty()
        val name = intent.getStringExtra(Links.EXTRA_NAME).orEmpty().ifEmpty { app }
        val to = intent.getStringExtra(Links.EXTRA_TO).orEmpty()
        Thread({
            val core = Core.get(service)
            try {
                when (op) {
                    Links.OP_TURN_ON -> core.vpn.restoreAll()
                    Links.OP_SWITCH -> switchNow(core, app, name, to)?.let { why ->
                        Notifications.notice(service, JSONObject().put("text", "$name was not moved: $why").toString())
                    }
                }
            } catch (e: Exception) {
                AppLog.w("widget op $op failed: ${e.message}")
            }
            service.stopIfIdle()
        }, "intermux-widget-op").start()
    }
}
