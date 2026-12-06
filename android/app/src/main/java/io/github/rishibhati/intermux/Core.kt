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
import io.github.rishibhati.intermux.vpn.Notifications
import io.github.rishibhati.intermux.vpn.VpnController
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
        try {
            engine.init(File(context.filesDir, "engine").apply { mkdirs() }.path, EnginePlatform())
            AppLog.i("engine ${engine.kind} ${engine.version()}")
        } catch (e: Exception) {
            AppLog.e("engine init failed: ${e.message}")
        }
        VpnState.listen { pushPlatformState() }
        pushPlatformState()
        monitor.addListener { json ->
            runCatching { engine.updateNetworks(json) }
            refreshUnderlying()
        }
        monitor.start()
    }

    /** Tells the engine what only Android knows: missing VPN consent and another VPN taking over. */
    fun pushPlatformState() {
        stateWorker.execute {
            val args = org.json.JSONObject()
                .put("needs_setup", io.github.rishibhati.intermux.vpn.VpnConsent.missing(context))
                .put("other_vpn", VpnState.otherVpn)
                .put("sim_details", sims.read().details)
            runCatching { engine.call(org.json.JSONObject().put("op", "platform_state").put("args", args).toString()) }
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
            } catch (e: Exception) {
                AppLog.e("notify failed: $e")
            }
        }

        override fun log(level: Int, msg: String) = AppLog.write(level, "[engine] $msg")
    }

    companion object {
        @SuppressLint("StaticFieldLeak") // holds the application context only
        @Volatile private var instance: Core? = null

        fun get(context: Context): Core =
            instance ?: synchronized(this) { instance ?: Core(context).also { instance = it } }
    }
}
