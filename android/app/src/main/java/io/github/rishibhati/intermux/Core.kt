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
    val catalog: AppCatalog
    val reports: Reports
    val vpn: VpnController
    val host: AndroidHost
    val bridge: Bridge

    init {
        AppLog.init(File(context.filesDir, "logs"))
        AppLog.i("start ${BuildInfo.describe(context)}")
        engine = EngineFactory.create(context)
        monitor = NetworkMonitor(context)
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
        monitor.addListener { json -> runCatching { engine.updateNetworks(json) } }
        monitor.start()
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

        override fun applyRoutedApps(packagesJson: String) = vpn.apply(packagesJson)

        override fun holdNetwork(transport: String, hold: Boolean) = monitor.hold(transport, hold)

        override fun notify(json: String) = Notifications.notice(context, json)

        override fun log(level: Int, msg: String) = AppLog.write(level, "[engine] $msg")
    }

    companion object {
        @SuppressLint("StaticFieldLeak") // holds the application context only
        @Volatile private var instance: Core? = null

        fun get(context: Context): Core =
            instance ?: synchronized(this) { instance ?: Core(context).also { instance = it } }
    }
}
