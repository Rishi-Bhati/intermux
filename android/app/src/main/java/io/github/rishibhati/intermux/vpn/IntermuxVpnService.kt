package io.github.rishibhati.intermux.vpn

import android.app.NotificationManager
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.os.Build
import android.os.SystemClock
import io.github.rishibhati.intermux.AppLog
import io.github.rishibhati.intermux.Core
import io.github.rishibhati.intermux.VpnReason
import io.github.rishibhati.intermux.VpnState
import io.github.rishibhati.intermux.widget.WidgetOps
import io.github.rishibhati.intermux.widget.WidgetRates
import org.json.JSONObject

/**
 * The VPN. Its allowed-app list is exactly the routed apps, so every other app never enters it.
 * The tun's file descriptor goes to the engine, which owns and closes it.
 */
class IntermuxVpnService : VpnService() {
    @Volatile private var lastCount = 0
    @Volatile private var lastUnderlying: List<Long> = emptyList()

    override fun onCreate() {
        super.onCreate()
        instance = this
        Notifications.ensureChannels(this)
        synchronized(ready) { ready.notifyAll() }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        try {
            startForegroundCompat(lastCount)
        } catch (e: RuntimeException) {
            // Android 12+ refuses a foreground service started from the background. Say so: the
            // routes must not look active, and the notification offers a Turn on that is allowed.
            AppLog.e("the VPN service may not run in the foreground now: ${e.message}")
            VpnState.set(false, emptyList(), reason = VpnReason.START_BLOCKED)
            Notifications.vpnOffSoon(this, VpnReason.START_BLOCKED)
            stopSelf()
            return START_NOT_STICKY
        }
        when (intent?.action) {
            ACTION_STOP -> Core.get(this).vpn.stopFromUser()
            // The system starts the service itself after the process died (null), for Always-on
            // VPN (the VpnService action) and when the user taps Turn on. The engine may have asked
            // for the VPN before this service existed and given up: ask it to send the apps again.
            // The system restarted the service after the process died: only InterMux's own failures
            // are retried. Always-on VPN and Turn on are the user's request: start even after a Stop.
            null -> if (!Core.get(this).vpn.autoRetryAsync() && intent == null) stopIfDown()
            SERVICE_INTERFACE, ACTION_TURN_ON -> Core.get(this).vpn.retryAsync()
            // A home-screen widget tap: Turn on, or a one-tap move (the notification's start path).
            ACTION_WIDGET_OP -> WidgetOps.runInService(this, intent)
        }
        return START_STICKY
    }

    private fun startForegroundCompat(count: Int) {
        val notification = Notifications.routing(this, count)
        if (Build.VERSION.SDK_INT >= 34) {
            // The manifest declares specialUse; systemExempted would need an exact-alarm permission.
            startForeground(Notifications.ID_ROUTING, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(Notifications.ID_ROUTING, notification)
        }
    }

    /**
     * (Re)builds the tun with exactly these allowed apps and hands it to the engine. The new interface
     * is established first, then given to the engine, which closes the old one: no gap in coverage.
     * The descriptor belongs to the engine from then on (never closed here). Blocks the caller until
     * the engine has the new fd. The addresses, DNS servers and underlying networks come from the
     * engine's `vpn_config`.
     */
    @Synchronized
    fun applyBlocking(packages: List<String>) {
        val core = Core.get(this)
        val config = awaitConfig(core)
        val builder = Builder()
            .setSession("InterMux")
            .addRoute("0.0.0.0", 0)
            .addRoute("::", 0)
            .addDnsServer(config.optString("dns_v4", DNS_V4))
            .addDnsServer(config.optString("dns_v6", DNS_V6))
            .setMtu(config.optInt("mtu", MTU))
            .setMetered(config.optBoolean("metered", false))
            .setBlocking(false)
        addPrefix(builder, config.optString("tun_v4"), TUN_V4, 32)
        addPrefix(builder, config.optString("tun_v6"), TUN_V6, 128)
        var allowed = 0
        for (pkg in packages) {
            try {
                builder.addAllowedApplication(pkg)
                allowed++
            } catch (e: PackageManager.NameNotFoundException) {
                AppLog.w("routed app is not installed: $pkg")
            }
        }
        if (allowed == 0) {
            // An empty allowed list would capture every app.
            AppLog.w("no routable app left; stopping the VPN")
            stopRouting(detach = true)
            return
        }
        val handles = config.optJSONArray("underlying")
        val networks = core.monitor.byHandles(List(handles?.length() ?: 0) { handles!!.optLong(it) })
        if (networks.isNotEmpty()) builder.setUnderlyingNetworks(networks)
        lastUnderlying = networks.map { it.networkHandle }.sorted()
        Notifications.openAppIntent(this)?.let { builder.setConfigureIntent(it) }

        val rebuild = VpnState.active
        if (!rebuild) {
            // The wait for the networks can be long: look again before another VPN would be ended.
            if (!core.vpn.asked() && core.monitor.checkOtherVpn()) {
                VpnController.leaveOtherVpn(this)
                stopIfDown()
                return
            }
            if (!VpnConsent.takeVpn(this)) {
                AppLog.e("Android does not let InterMux start its VPN: no permission, or another app is Always-on")
                VpnController.reportOff(this, if (VpnConsent.missing(this)) VpnReason.NO_CONSENT else VpnReason.OTHER_VPN)
                stopIfDown()
                return
            }
        }
        val start = SystemClock.elapsedRealtime()
        val pfd = builder.establish()
        if (pfd == null) {
            AppLog.e("establish() returned null: the VPN permission is missing or revoked")
            val reason = when {
                VpnConsent.missing(this) -> VpnReason.NO_CONSENT
                // Another VPN took over a moment ago and onRevoke is on its way: do not take it back.
                rebuild -> VpnReason.REVOKED
                else -> VpnReason.FAILED
            }
            core.vpn.holdOff(reason)
            VpnController.reportOff(this, reason)
            return
        }
        val established = SystemClock.elapsedRealtime()
        val fd = pfd.detachFd()
        try {
            core.engine.attachTun(fd, config.optInt("mtu", MTU))
        } catch (e: Exception) {
            // The engine closes a descriptor it refuses.
            AppLog.e("engine refused the tun: ${e.message}")
            VpnController.reportOff(this, VpnReason.FAILED)
            return
        }
        AppLog.i(
            "vpn up with $allowed app(s): establish ${established - start} ms, attach ${SystemClock.elapsedRealtime() - established} ms",
        )
        lastCount = allowed
        VpnState.set(true, packages)
        getSystemService(NotificationManager::class.java).notify(Notifications.ID_ROUTING, Notifications.routing(this, allowed))
    }

    /** Posts the routing notification again (notification permission was just granted). */
    fun refreshNotification() {
        if (!VpnState.active) return
        runCatching { getSystemService(NotificationManager::class.java).notify(Notifications.ID_ROUTING, Notifications.routing(this, lastCount)) }
    }

    /** The engine sends tun addresses as prefixes ("10.111.0.2/32"); the constants are the fallback. */
    private fun addPrefix(builder: Builder, value: String, fallback: String, defaultLen: Int) {
        val text = value.ifEmpty { fallback }
        val slash = text.indexOf('/')
        val address = if (slash >= 0) text.substring(0, slash) else text
        val length = if (slash >= 0) text.substring(slash + 1).toIntOrNull() ?: defaultLen else defaultLen
        builder.addAddress(address, length)
    }

    /** `vpn_config` from the engine, waiting until it says `ready` (a route network is known). */
    private fun awaitConfig(core: Core): JSONObject {
        val end = SystemClock.elapsedRealtime() + NETWORK_WAIT_MS
        while (true) {
            val reply = try {
                JSONObject(core.engine.call("""{"op":"vpn_config","args":{}}"""))
            } catch (e: Exception) {
                JSONObject()
            }
            val config = reply.optJSONObject("result") ?: JSONObject()
            if (config.optBoolean("ready") || SystemClock.elapsedRealtime() >= end) {
                if (!config.optBoolean("ready")) AppLog.w("no route network known yet; building the VPN anyway")
                return config
            }
            Thread.sleep(250)
        }
    }

    /** Points the VPN at the networks the routes use now, without rebuilding the interface. */
    fun updateUnderlying(handles: List<Long>) {
        val networks = Core.get(this).monitor.byHandles(handles)
        if (networks.isEmpty()) return
        val key = networks.map { it.networkHandle }.sorted()
        if (key == lastUnderlying) return
        lastUnderlying = key
        setUnderlyingNetworks(networks)
        AppLog.i("underlying networks now $key")
    }

    /**
     * After a widget op: if no VPN came up (the op removed the last route, or the routes all wait),
     * the service has nothing to do and ends without touching the VPN state. Blocks while an apply
     * the op started is still running; call off the main thread.
     */
    fun stopIfIdle() {
        val end = SystemClock.elapsedRealtime() + 8000
        while (Core.peek()?.vpn?.busy() == true && SystemClock.elapsedRealtime() < end) Thread.sleep(100)
        stopIfDown()
    }

    /** Ends the service when it has no VPN to run, without touching the VPN state. */
    private fun stopIfDown() {
        android.os.Handler(mainLooper).post {
            if (!VpnState.active && instance === this) {
                stopForeground(STOP_FOREGROUND_REMOVE)
                stopSelf()
            }
        }
    }

    /** Takes the VPN down and ends the service. `detach` also tells the engine its tun is gone. */
    fun stopRouting(detach: Boolean) {
        VpnState.set(false, emptyList(), reason = VpnReason.STOPPED)
        Notifications.cancelVpnOff(this)
        lastCount = 0
        if (detach) {
            // Off the caller's thread: the engine may be inside a call that is waiting for us.
            Thread({ runCatching { Core.get(this).engine.detachTun() } }, "intermux-detach").start()
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onRevoke() {
        // Another VPN took over, or the user switched InterMux off in Settings.
        AppLog.w("VPN revoked")
        val hadRoutes = VpnState.routedApps.isNotEmpty()
        Core.peek()?.vpn?.holdOff(VpnReason.REVOKED)
        VpnState.set(false, emptyList(), reason = VpnReason.REVOKED)
        // Which of the two it was shows when the other VPN connects.
        Core.peek()?.monitor?.watchForOtherVpn()
        if (hadRoutes) Notifications.vpnOffSoon(this, VpnReason.REVOKED)
        Thread({ runCatching { Core.get(this).engine.detachTun() } }, "intermux-detach").start()
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onRevoke()
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        // Destroyed while up without a Stop or a revoke: InterMux's own failure, so it may be retried.
        if (VpnState.active) VpnState.set(false, emptyList(), reason = VpnReason.FAILED)
        WidgetRates.sync(this)
        super.onDestroy()
    }

    companion object {
        const val ACTION_STOP = "io.github.rishibhati.intermux.STOP"
        const val ACTION_TURN_ON = "io.github.rishibhati.intermux.TURN_ON"
        const val ACTION_WIDGET_OP = "io.github.rishibhati.intermux.WIDGET_OP"
        const val TUN_V4 = "10.111.0.2"
        const val TUN_V6 = "fd00:696d::2"
        const val DNS_V4 = "10.111.0.1"
        const val DNS_V6 = "fd00:696d::1"
        const val MTU = 1500
        private const val NETWORK_WAIT_MS = 8000L

        @Volatile var instance: IntermuxVpnService? = null
        val ready = Object()
    }
}
