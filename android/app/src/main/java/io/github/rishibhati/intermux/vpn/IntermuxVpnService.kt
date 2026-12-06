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
import io.github.rishibhati.intermux.VpnState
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
        startForegroundCompat(lastCount)
        when (intent?.action) {
            ACTION_STOP -> Core.get(this).vpn.stopFromUser()
            // The system starts the service itself for Always-on VPN and after a crash (null or the
            // VpnService action): starting the engine is enough, it brings the saved routes back.
            null, SERVICE_INTERFACE -> Core.get(this)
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

        val start = SystemClock.elapsedRealtime()
        val pfd = builder.establish()
        if (pfd == null) {
            AppLog.e("establish() returned null: the VPN permission is missing or revoked")
            VpnState.set(false, emptyList())
            return
        }
        val established = SystemClock.elapsedRealtime()
        val fd = pfd.detachFd()
        try {
            core.engine.attachTun(fd, config.optInt("mtu", MTU))
        } catch (e: Exception) {
            // The engine closes a descriptor it refuses.
            AppLog.e("engine refused the tun: ${e.message}")
            VpnState.set(false, emptyList())
            return
        }
        AppLog.i(
            "vpn up with $allowed app(s): establish ${established - start} ms, attach ${SystemClock.elapsedRealtime() - established} ms",
        )
        lastCount = allowed
        VpnState.set(true, packages, otherVpn = false)
        getSystemService(NotificationManager::class.java).notify(Notifications.ID_ROUTING, Notifications.routing(this, allowed))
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

    /** Takes the VPN down and ends the service. `detach` also tells the engine its tun is gone. */
    fun stopRouting(detach: Boolean) {
        VpnState.set(false, emptyList())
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
        VpnState.set(false, emptyList(), otherVpn = true)
        Thread({ runCatching { Core.get(this).engine.detachTun() } }, "intermux-detach").start()
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onRevoke()
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        if (VpnState.active) VpnState.set(false, emptyList())
        super.onDestroy()
    }

    companion object {
        const val ACTION_STOP = "io.github.rishibhati.intermux.STOP"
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
