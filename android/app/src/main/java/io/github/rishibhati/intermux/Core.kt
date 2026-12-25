package io.github.rishibhati.intermux

import android.annotation.SuppressLint
import android.content.Context
import android.net.ConnectivityManager
import android.net.InetAddresses
import io.github.rishibhati.intermux.apps.AppCatalog
import io.github.rishibhati.intermux.bridge.AndroidHost
import io.github.rishibhati.intermux.bridge.Bridge
import io.github.rishibhati.intermux.bridge.Engine
import io.github.rishibhati.intermux.bridge.EngineFactory
import io.github.rishibhati.intermux.bridge.Platform
import io.github.rishibhati.intermux.bridge.Reports
import io.github.rishibhati.intermux.net.AndroidSimSource
import io.github.rishibhati.intermux.net.NetworkMonitor
import io.github.rishibhati.intermux.news.Newsletter
import io.github.rishibhati.intermux.vpn.Notifications
import io.github.rishibhati.intermux.vpn.VpnController
import io.github.rishibhati.intermux.widget.WidgetRates
import io.github.rishibhati.intermux.widget.WidgetUpdater
import java.io.File
import java.net.InetSocketAddress

/** Process-wide wiring: one engine, one network monitor, one app catalog, one bridge. */
class Core private constructor(app: Context) {
    val context: Context = app.applicationContext
    val engine: Engine
    val monitor: NetworkMonitor
    val sims: AndroidSimSource
    val catalog: AppCatalog
    val reports: Reports
    val vpn: VpnController
    val host: AndroidHost
    val bridge: Bridge
    val widgets: WidgetUpdater
    val updates by lazy { io.github.rishibhati.intermux.update.Updates(context) }
    /** Made when the window opens: widgets and the VPN never need it. */
    val news: Newsletter by lazy { Newsletter(context) }
    private val netWorker = java.util.concurrent.Executors.newSingleThreadExecutor { r ->
        Thread(r, "intermux-nets").apply { isDaemon = true }
    }
    private val stateWorker = java.util.concurrent.Executors.newSingleThreadExecutor { r ->
        Thread(r, "intermux-state").apply { isDaemon = true }
    }

    init {
        AppLog.init(File(context.filesDir, "logs"))
        AppLog.i("start ${BuildInfo.describe(context)}")
        engine = EngineFactory.create(context)
        sims = AndroidSimSource(context)
        monitor = NetworkMonitor(context, sims)
        catalog = AppCatalog(context)
        reports = Reports(context)
        vpn = VpnController(context, this)
        host = AndroidHost(context, catalog, reports, this)
        bridge = Bridge(engine, host)
        widgets = WidgetUpdater(context, bridge)
        // Every route op (from the app, a widget or a shortcut) refreshes the widgets.
        bridge.afterChange = { widgets.poke() }
        // Routing an app, moving it or starting it is the user asking for the VPN.
        bridge.beforeRouting = { vpn.allowStart() }
        try {
            engine.init(File(context.filesDir, "engine").apply { mkdirs() }.path, EnginePlatform())
            AppLog.i("engine ${engine.kind} ${engine.version()}")
        } catch (e: Exception) {
            AppLog.e("engine init failed: ${e.message}")
        }
        // A Stop or a revoke from before this process holds the VPN off until the user turns it on.
        vpn.heldOff()?.let { if (!VpnState.active) VpnState.reason = it }
        VpnState.listen {
            if (VpnState.active) {
                Notifications.cancelVpnOff(context)
                vpn.allowStart()
            }
            pushPlatformState()
            widgets.poke()
            WidgetRates.sync(context)
        }
        pushPlatformState()
        watchForeground()
        // Off the main thread: an engine call can end in a platform callback that waits for the main
        // thread (the VPN service is created there).
        monitor.addListener { json ->
            netWorker.execute {
                runCatching { engine.updateNetworks(json) }
                refreshUnderlying()
                widgets.poke()
            }
        }
        monitor.start()
        widgets.poke()
    }

    /**
     * Android lets an app start its foreground service while one of its activities is in front. If
     * the VPN is down although routes want it (a start from the background was refused), the first
     * activity that comes to the front asks the engine to send its allowed apps again.
     */
    private fun watchForeground() {
        val app = context as? android.app.Application ?: return
        app.registerActivityLifecycleCallbacks(object : android.app.Application.ActivityLifecycleCallbacks {
            override fun onActivityStarted(activity: android.app.Activity) = vpn.autoRetryAsync()
            override fun onActivityCreated(activity: android.app.Activity, savedInstanceState: android.os.Bundle?) {}
            override fun onActivityResumed(activity: android.app.Activity) {}
            override fun onActivityPaused(activity: android.app.Activity) {}
            override fun onActivityStopped(activity: android.app.Activity) {}
            override fun onActivitySaveInstanceState(activity: android.app.Activity, outState: android.os.Bundle) {}
            override fun onActivityDestroyed(activity: android.app.Activity) {}
        })
    }

    /** Tells the engine what only Android knows: missing VPN consent, another VPN, whether the VPN is up. */
    fun pushPlatformState() {
        stateWorker.execute {
            val args = org.json.JSONObject()
                .put("needs_setup", io.github.rishibhati.intermux.vpn.VpnConsent.missing(context))
                .put("other_vpn", VpnState.otherVpn)
                .put("vpn_active", VpnState.active)
                .put("vpn_reason", VpnState.reason)
                .put("sim_details", sims.read().details)
            runCatching { engine.call(org.json.JSONObject().put("op", "platform_state").put("args", args).toString()) }
            widgets.poke()
        }
    }

    /** The phone permission was granted or refused: rebuild the lanes and tell the engine. */
    fun onSimPermissionChanged() {
        monitor.repush()
        pushPlatformState()
    }

    /**
     * A move between networks changes which networks the VPN rides on, but not the allowed apps, so the
     * engine does not rebuild the VPN. Keep `setUnderlyingNetworks` in step with `vpn_config`.
     */
    fun refreshUnderlying() {
        stateWorker.execute {
            val service = io.github.rishibhati.intermux.vpn.IntermuxVpnService.instance ?: return@execute
            if (!VpnState.active) return@execute
            runCatching {
                val reply = org.json.JSONObject(engine.call("""{"op":"vpn_config","args":{}}"""))
                val handles = reply.optJSONObject("result")?.optJSONArray("underlying") ?: return@runCatching
                service.updateUnderlying(List(handles.length()) { handles.optLong(it) })
            }
        }
    }

    private inner class EnginePlatform : Platform {
        private val cm = context.getSystemService(ConnectivityManager::class.java)

        override fun ownerUid(proto: Int, srcIp: String, srcPort: Int, dstIp: String, dstPort: Int): Int = try {
            cm.getConnectionOwnerUid(
                proto,
                InetSocketAddress(InetAddresses.parseNumericAddress(srcIp), srcPort),
                InetSocketAddress(InetAddresses.parseNumericAddress(dstIp), dstPort),
            )
        } catch (e: Exception) {
            -1
        }

        // An exception thrown into Go aborts the process, so nothing may escape from these callbacks.
        override fun applyRoutedApps(packagesJson: String) {
            try {
                vpn.apply(packagesJson)
            } catch (e: Exception) {
                AppLog.e("applyRoutedApps failed: $e")
            }
        }

        override fun holdNetwork(transport: String, hold: Boolean) {
            try {
                monitor.hold(transport, hold)
                refreshUnderlying()
            } catch (e: Exception) {
                AppLog.e("holdNetwork failed: $e")
            }
        }

        override fun notify(json: String) {
            try {
                Notifications.notice(context, json)
                // Engine-side route changes (a network lost or back, a SIM switch) come with a notice.
                widgets.poke()
            } catch (e: Exception) {
                AppLog.e("notify failed: $e")
            }
        }

        override fun log(level: Int, msg: String) = AppLog.write(level, "[engine] $msg")
    }

    companion object {
        @SuppressLint("StaticFieldLeak") // holds the application context only
        @Volatile private var instance: Core? = null

        /** The running Core, or null: never starts the engine (widgets use this). */
        fun peek(): Core? = instance

        fun get(context: Context): Core =
            instance ?: synchronized(this) { instance ?: Core(context).also { instance = it } }
    }
}
