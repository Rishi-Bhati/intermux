package io.github.rishibhati.intermux.vpn

import android.content.Context
import android.content.Intent
import android.os.Looper
import io.github.rishibhati.intermux.AppLog
import io.github.rishibhati.intermux.Core
import io.github.rishibhati.intermux.VpnReason
import io.github.rishibhati.intermux.VpnState
import org.json.JSONArray
import org.json.JSONObject

/** Starts and stops the VPN service for the engine, the tile, the boot receiver and the notification. */
class VpnController(private val context: Context, private val core: Core) {
    private val prefs = context.getSharedPreferences("vpn", Context.MODE_PRIVATE)

    private val applyLock = Any()
    private val inFlight = java.util.concurrent.atomic.AtomicInteger()
    private val mainHandoff = java.util.concurrent.Executors.newSingleThreadExecutor { r ->
        Thread(r, "intermux-apply").apply { isDaemon = true }
    }

    /** Engine callback `ApplyRoutedApps`: runs on the engine's thread and returns when the tun is attached. */
    fun apply(packagesJson: String) {
        inFlight.incrementAndGet()
        if (Looper.myLooper() == Looper.getMainLooper()) {
            // The service is created on the main thread: waiting for it here would block it for
            // the whole wait and the service would "not start". Hand the work to another thread.
            mainHandoff.execute { try { applyNow(packagesJson) } finally { inFlight.decrementAndGet() } }
            return
        }
        try {
            applyNow(packagesJson)
        } finally {
            inFlight.decrementAndGet()
        }
    }

    private fun applyNow(packagesJson: String) {
        val packages = try {
            val array = JSONArray(packagesJson)
            List(array.length()) { array.getString(it) }.distinct()
        } catch (e: Exception) {
            AppLog.e("bad package list from the engine: $packagesJson")
            return
        }
        synchronized(applyLock) {
            val held = heldOff()
            if (packages.isNotEmpty() && held != null && !VpnState.active) {
                // The user stopped it, or Android revoked it: only the user turns it back on (Turn on,
                // a route op, the tile, a widget). Say it is off for that reason, without a notification.
                AppLog.i("VPN held off ($held); not starting it on the engine's own request")
                if (VpnState.reason != held) VpnState.set(false, emptyList(), reason = held)
                return
            }
            if (packages.isEmpty()) {
                // Never establish with an empty allowed list: that would capture every app.
                IntermuxVpnService.instance?.stopRouting(detach = true)
                return
            }
            if (VpnConsent.missing(context)) {
                AppLog.w("the VPN permission is missing; not starting the VPN")
                reportOff(context, VpnReason.NO_CONSENT)
                return
            }
            val service = ensureService() ?: run {
                // The engine believes its apps were applied; tell it (and the user) they were not.
                // A later retry (service restart, app in front, Turn on) sends them again.
                AppLog.e("the VPN service did not start")
                reportOff(context, VpnReason.START_BLOCKED)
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

    /** True while an apply (VPN start or rebuild) is under way. */
    fun busy(): Boolean = inFlight.get() > 0

    /** Why the VPN is held off (`stopped` or `revoked`), kept across process restarts; null when it may start. */
    fun heldOff(): String? = prefs.getString(HELD_OFF, null)?.takeIf { VpnReason.holdsOff(it) }

    /** Keeps the VPN off until the user turns it on again. */
    fun holdOff(reason: String) {
        if (VpnReason.holdsOff(reason)) prefs.edit().putString(HELD_OFF, reason).apply()
    }

    /** The user asked for routing (or the VPN came up): starts are allowed again. */
    fun allowStart() {
        if (prefs.contains(HELD_OFF)) prefs.edit().remove(HELD_OFF).apply()
    }

    /** The user asked (Turn on in the app, the notification, Always-on): start even after a Stop. */
    fun retryAsync() {
        allowStart()
        retryNow()
    }

    /**
     * An InterMux screen came to the front, or the system restarted the service: retry only after
     * InterMux's own failures, never after the user stopped the VPN or it was revoked.
     */
    fun autoRetryAsync() {
        if (heldOff() != null || !VpnReason.autoRetry(VpnState.reason)) return
        retryNow()
    }

    /** Asks the engine to send its allowed apps again. A no-op while the VPN is up. */
    private fun retryNow() {
        // An apply under way (the engine's own start) is what a retry would only repeat.
        if (VpnState.active || inFlight.get() > 0 || VpnConsent.missing(context)) return
        Thread({ runCatching { core.engine.call(RETRY_REQUEST) } }, "intermux-retry").start()
    }

    /** Notification Stop and tile Off: the VPN goes down, saved routes stay saved. */
    fun stopFromUser() {
        holdOff(VpnReason.STOPPED)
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
        if (!requireSetting) allowStart()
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
        // Routes that were already active (the VPN went away under them) need the apps sent again.
        if (!VpnState.active) core.engine.call(RETRY_REQUEST)
    }

    fun restoreAsync() {
        Thread({ runCatching { restoreAll() } }, "intermux-restore").start()
    }

    companion object {
        private const val RETRY_REQUEST = """{"op":"vpn_retry","args":{}}"""
        private const val HELD_OFF = "held_off"

        /** Before Core exists (boot): the boot path starts the routes as it always did. */
        fun allowStart(context: Context) {
            context.getSharedPreferences("vpn", Context.MODE_PRIVATE).edit().remove(HELD_OFF).apply()
        }

        /**
         * The VPN could not be brought up although routes want it: the engine and the snapshot must
         * not say "routed", and the user gets a notification (after a short wait) to turn it on.
         */
        fun reportOff(context: Context, reason: String) {
            VpnState.set(false, emptyList(), reason = reason)
            Notifications.vpnOffSoon(context, reason)
        }
    }
}
