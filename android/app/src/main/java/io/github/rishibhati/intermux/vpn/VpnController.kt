package io.github.rishibhati.intermux.vpn

import android.content.Context
import android.content.Intent
import io.github.rishibhati.intermux.AppLog
import io.github.rishibhati.intermux.Core
import org.json.JSONArray
import org.json.JSONObject

/** Starts and stops the VPN service for the engine, the tile, the boot receiver and the notification. */
class VpnController(private val context: Context, private val core: Core) {
    private val applyLock = Any()

    /** Engine callback `ApplyRoutedApps`: runs on the engine's thread and returns when the tun is attached. */
    fun apply(packagesJson: String) {
        val packages = try {
            val array = JSONArray(packagesJson)
            List(array.length()) { array.getString(it) }.distinct()
        } catch (e: Exception) {
            AppLog.e("bad package list from the engine: $packagesJson")
            return
        }
        synchronized(applyLock) {
            if (packages.isEmpty()) {
                // Never establish with an empty allowed list: that would capture every app.
                IntermuxVpnService.instance?.stopRouting(detach = true)
                return
            }
            val service = ensureService() ?: run {
                AppLog.e("the VPN service did not start")
                return
            }
            service.applyBlocking(packages)
        }
    }

    private fun ensureService(): IntermuxVpnService? {
        IntermuxVpnService.instance?.let { return it }
        try {
            context.startForegroundService(Intent(context, IntermuxVpnService::class.java))
        } catch (e: RuntimeException) {
            AppLog.e("cannot start the VPN service: ${e.message}")
            return null
        }
        val end = System.currentTimeMillis() + 5000
        synchronized(IntermuxVpnService.ready) {
            while (IntermuxVpnService.instance == null) {
                val left = end - System.currentTimeMillis()
                if (left <= 0) break
                IntermuxVpnService.ready.wait(left)
            }
        }
        return IntermuxVpnService.instance
    }

    /** Notification Stop and tile Off: the VPN goes down, saved routes stay saved. */
    fun stopFromUser() {
        val service = IntermuxVpnService.instance
        if (service != null) {
            service.stopRouting(detach = true)
        } else {
            Thread({ runCatching { core.engine.detachTun() } }, "intermux-detach").start()
        }
    }

    /** Asks the engine to bring every saved route back (it calls [apply] again). Blocks. */
    fun restoreAll(requireSetting: Boolean = false) {
        if (VpnConsent.missing(context)) return
        core.monitor.awaitAny(15000)
        val snapshot = JSONObject(core.bridge.callBlocking("snapshot"))
        if (!snapshot.optBoolean("ok")) return
        val result = snapshot.optJSONObject("result") ?: return
        if (requireSetting && result.optJSONObject("settings")?.optBoolean("route_on_start") != true) return
        val lanes = LinkedHashSet<String>()
        result.optJSONArray("bindings")?.let { rows ->
            for (i in 0 until rows.length()) {
                val row = rows.optJSONObject(i) ?: continue
                if (row.optBoolean("saved", true)) lanes.add(row.optString("iface"))
            }
        }
        for (lane in lanes) {
            if (lane.isEmpty()) continue
            core.bridge.callBlocking("restore_now", JSONObject().put("iface", lane))
        }
        AppLog.i("restore requested for ${lanes.size} lane(s)")
    }

    fun restoreAsync() {
        Thread({ runCatching { restoreAll() } }, "intermux-restore").start()
    }
}
