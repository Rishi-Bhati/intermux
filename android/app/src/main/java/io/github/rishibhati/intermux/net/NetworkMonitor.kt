package io.github.rishibhati.intermux.net

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import java.net.Inet4Address
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import android.annotation.TargetApi
import android.telephony.TelephonyManager
import android.net.TelephonyNetworkSpecifier
import android.telephony.SubscriptionManager
import io.github.rishibhati.intermux.AppLog
import io.github.rishibhati.intermux.VpnState
import io.github.rishibhati.intermux.vpn.IntermuxVpnService
import io.github.rishibhati.intermux.vpn.VpnStart

/**
 * Watches every network that has INTERNET and is not a VPN, and pushes the full list (see
 * [NetworksJson]) to a listener on every change. `hold` keeps one network of a kind up while a route
 * uses it. Also keeps `VpnState.otherVpn` current: is a VPN connected that is not InterMux's?
 */
class NetworkMonitor(
    private val context: Context,
    private val sims: SimSource = AndroidSimSource(context),
) {
    private val cm = context.getSystemService(ConnectivityManager::class.java)
    private val main = Handler(Looper.getMainLooper())
    @Suppress("PLATFORM_CLASS_MAPPED_TO_KOTLIN")
    private val lock = java.lang.Object()

    private class State(var lp: LinkProperties? = null, var caps: NetworkCapabilities? = null)

    private val states = LinkedHashMap<Network, State>()
    private var defaultHandle: Long = -1
    private var started = false
    private var listCallback: ConnectivityManager.NetworkCallback? = null
    private var defaultCallback: ConnectivityManager.NetworkCallback? = null
    private val holds = HashMap<String, ConnectivityManager.NetworkCallback>()
    private val listeners = ArrayList<(String) -> Unit>()
    private var vpnCallback: ConnectivityManager.NetworkCallback? = null
    private val lostVpns = HashSet<Long>()
    private var watchUntil = 0L
    private val vpnCheck = Runnable { checkOtherVpn() }
    private var pushPending = false
    private var pushedOnce = false
    private var subsListener: SubscriptionManager.OnSubscriptionsChangedListener? = null

    @Volatile
    private var latestJson = "[]"

    /** Called (on the main thread) with the networks JSON after every change. */
    fun addListener(listener: (String) -> Unit) {
        val current = synchronized(lock) {
            listeners.add(listener)
            if (pushedOnce) latestJson else null
        }
        // Before the first real list there is nothing to say: an empty list would tell the engine
        // that every network is gone, and it would post "gone" and "back" notices at start.
        if (current != null) listener(current)
    }

    fun latest(): String = latestJson

    fun start() {
        synchronized(lock) {
            if (started) return
            started = true
        }
        register()
        // A phone with no network at all never calls back: say so once the callbacks had time to.
        main.postDelayed({ push() }, FIRST_LIST_MS)
    }

    fun stop() {
        synchronized(lock) {
            if (!started) return
            started = false
        }
        unregister()
        synchronized(lock) {
            states.clear()
            holds.values.forEach { runCatching { cm.unregisterNetworkCallback(it) } }
            holds.clear()
        }
    }

    /** Re-register the callbacks, so the Wi-Fi name shows up after location permission changes. */
    fun refresh() {
        if (!started) return
        unregister()
        synchronized(lock) { states.clear() }
        register()
    }

    /** Builds and pushes the list again without touching the callbacks (the SIM permission changed). */
    fun repush() {
        if (!started) return
        registerSubscriptions()
        push()
    }

    private fun register() {
        val request = NetworkRequest.Builder()
            .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
            .build()
        val list = newCallback(object : Handlers {
            override fun available(n: Network) = synchronized(lock) { states.getOrPut(n) { State() }; Unit }
            override fun links(n: Network, lp: LinkProperties) = synchronized(lock) { states.getOrPut(n) { State() }.lp = lp }
            override fun caps(n: Network, c: NetworkCapabilities) = synchronized(lock) { states.getOrPut(n) { State() }.caps = c }
            override fun lost(n: Network) { synchronized(lock) { states.remove(n) } }
        })
        val def = newCallback(object : Handlers {
            override fun available(n: Network) { defaultHandle = n.networkHandle }
            override fun lost(n: Network) { if (defaultHandle == n.networkHandle) defaultHandle = -1 }
        })
        listCallback = list
        defaultCallback = def
        registerSubscriptions()
        try {
            cm.registerNetworkCallback(request, list, main)
            cm.registerDefaultNetworkCallback(def, main)
        } catch (e: SecurityException) {
            AppLog.w("network callbacks refused: ${e.message}")
        }
        registerVpns()
    }

    // ---- another app's VPN ---------------------------------------------------------------

    private fun registerVpns() {
        // Android 12 and later also tell about a VPN that InterMux's own traffic does not use.
        val request = NetworkRequest.Builder().addTransportType(NetworkCapabilities.TRANSPORT_VPN)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_TRUSTED)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_RESTRICTED)
            .apply { if (Build.VERSION.SDK_INT >= 31) setIncludeOtherUidNetworks(true) }
            .build()
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                synchronized(lostVpns) { lostVpns.remove(network.networkHandle) }
                checkOtherVpn()
            }
            override fun onLost(network: Network) {
                // Android may still list it for a moment.
                synchronized(lostVpns) { lostVpns.add(network.networkHandle) }
                checkOtherVpn()
            }
        }
        vpnCallback = callback
        try {
            cm.registerNetworkCallback(request, callback, main)
        } catch (e: RuntimeException) {
            AppLog.w("VPN callback refused: ${e.message}")
        }
        checkOtherVpn()
    }

    /** Looks now, on any thread, and has no side effect on the VPNs. True when another app's VPN is connected. */
    fun checkOtherVpn(): Boolean {
        val other = VpnStart.otherVpn(vpnNetworks(), Process.myUid(), IntermuxVpnService.TUN_V4)
        VpnState.setOther(other)
        // Android 10 and 11 do not call back for a VPN that leaves InterMux out: look again while it matters.
        main.removeCallbacks(vpnCheck)
        if (Build.VERSION.SDK_INT < 31 && !VpnState.active && (other || SystemClock.elapsedRealtime() < watchUntil)) {
            main.postDelayed(vpnCheck, OTHER_VPN_CHECK_MS)
        }
        return other
    }

    /** InterMux's VPN was revoked: the VPN that took over connects in a moment, if there is one. */
    fun watchForOtherVpn() {
        watchUntil = SystemClock.elapsedRealtime() + OTHER_VPN_WATCH_MS
        checkOtherVpn()
    }

    @Suppress("DEPRECATION") // the callbacks alone do not cover every version, see checkOtherVpn
    private fun vpnNetworks(): List<VpnStart.VpnNet> = try {
        val gone = synchronized(lostVpns) { HashSet(lostVpns) }
        cm.allNetworks.filter { it.networkHandle !in gone }.mapNotNull { network ->
            val caps = cm.getNetworkCapabilities(network) ?: return@mapNotNull null
            if (!caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) return@mapNotNull null
            VpnStart.VpnNet(
                owner = if (Build.VERSION.SDK_INT >= 30) caps.ownerUid else null,
                addresses = cm.getLinkProperties(network)?.linkAddresses.orEmpty().mapNotNull { it.address.hostAddress },
            )
        }
    } catch (e: RuntimeException) {
        AppLog.w("cannot list the VPNs: ${e.message}")
        emptyList()
    }

    /** A SIM added, removed or switched changes the lanes; needs the phone permission, so only then. */
    private fun registerSubscriptions() {
        unregisterSubscriptions()
        if (Build.VERSION.SDK_INT < 30 || context.checkSelfPermission(Manifest.permission.READ_PHONE_STATE) != PackageManager.PERMISSION_GRANTED) return
        try {
            val sm = context.getSystemService(SubscriptionManager::class.java) ?: return
            val listener = object : SubscriptionManager.OnSubscriptionsChangedListener() {
                override fun onSubscriptionsChanged() = push()
            }
            sm.addOnSubscriptionsChangedListener(context.mainExecutor, listener)
            subsListener = listener
        } catch (e: RuntimeException) {
            AppLog.w("subscription listener refused: ${e.message}")
        }
    }

    private fun unregisterSubscriptions() {
        val l = subsListener ?: return
        subsListener = null
        runCatching { context.getSystemService(SubscriptionManager::class.java)?.removeOnSubscriptionsChangedListener(l) }
    }

    private fun unregister() {
        unregisterSubscriptions()
        listCallback?.let { runCatching { cm.unregisterNetworkCallback(it) } }
        defaultCallback?.let { runCatching { cm.unregisterNetworkCallback(it) } }
        vpnCallback?.let { runCatching { cm.unregisterNetworkCallback(it) } }
        main.removeCallbacks(vpnCheck)
        listCallback = null
        defaultCallback = null
        vpnCallback = null
    }

    private interface Handlers {
        fun available(n: Network) {}
        fun links(n: Network, lp: LinkProperties) {}
        fun caps(n: Network, c: NetworkCapabilities) {}
        fun lost(n: Network) {}
    }

    private fun newCallback(h: Handlers): ConnectivityManager.NetworkCallback =
        // From Android 12 the callback must ask for location info, or the Wi-Fi name is withheld.
        if (Build.VERSION.SDK_INT >= 31) Callback(h, true) else Callback(h)

    private inner class Callback : ConnectivityManager.NetworkCallback {
        private val h: Handlers

        constructor(h: Handlers) : super() {
            this.h = h
        }

        @TargetApi(31)
        constructor(h: Handlers, @Suppress("UNUSED_PARAMETER") withLocation: Boolean) :
            super(FLAG_INCLUDE_LOCATION_INFO) {
            this.h = h
        }

        override fun onAvailable(network: Network) { h.available(network); push() }
        override fun onLinkPropertiesChanged(network: Network, lp: LinkProperties) { h.links(network, lp); push() }
        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) { h.caps(network, caps); push() }
        override fun onLost(network: Network) { h.lost(network); push() }
    }

    /** Coalesces bursts of callbacks into one push. */
    private fun push() {
        synchronized(lock) {
            if (pushPending) return
            pushPending = true
        }
        main.postDelayed({
            val (json, copies) = synchronized(lock) {
                pushPending = false
                pushedOnce = true
                latestJson = NetworksJson.build(LaneBuilder.build(snapshot(), sims.read()))
                lock.notifyAll()
                latestJson to ArrayList(listeners)
            }
            copies.forEach { runCatching { it(json) } }
        }, 80)
    }

    private fun snapshot(): List<NetInfo> {
        val out = ArrayList<NetInfo>()
        for ((network, st) in states) {
            val lp = st.lp ?: continue
            val caps = st.caps ?: continue
            if (!caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)) continue
            val iface = lp.interfaceName ?: continue
            val transport = transportOf(caps)
            out.add(
                NetInfo(
                    handle = network.networkHandle,
                    transport = transport,
                    iface = iface,
                    ssid = if (transport == "wifi") ssidOf(caps) else null,
                    carrier = if (transport == "cellular") carrierOf(caps) else null,
                    subId = if (transport == "cellular") subIdOf(caps) else null,
                    addrs = lp.linkAddresses.filter { !it.address.isLinkLocalAddress }
                        .map { NetworksJson.cidr(it.address.hostAddress ?: "", it.prefixLength) },
                    dns = lp.dnsServers.mapNotNull { it.hostAddress?.substringBefore('%') },
                    gateway = gatewayOf(lp),
                    metered = !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED),
                    validated = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED),
                    isDefault = network.networkHandle == defaultHandle,
                ),
            )
        }
        return out
    }

    private fun transportOf(caps: NetworkCapabilities): String = when {
        caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
        caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "cellular"
        caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> "ethernet"
        Build.VERSION.SDK_INT >= 31 && caps.hasTransport(NetworkCapabilities.TRANSPORT_USB) -> "usb"
        else -> "other"
    }

    private fun gatewayOf(lp: LinkProperties): String? {
        val gateways = lp.routes.filter { it.isDefaultRoute && it.gateway != null && !it.gateway!!.isAnyLocalAddress }
        val chosen = gateways.firstOrNull { it.gateway is Inet4Address } ?: gateways.firstOrNull()
        return chosen?.gateway?.hostAddress?.substringBefore('%')
    }

    private fun locationGranted(): Boolean =
        context.checkSelfPermission(Manifest.permission.ACCESS_FINE_LOCATION) == PackageManager.PERMISSION_GRANTED

    @Suppress("DEPRECATION")
    private fun ssidOf(caps: NetworkCapabilities): String? {
        if (!locationGranted()) return null
        val info = caps.transportInfo
        if (info is WifiInfo) NetworksJson.cleanSsid(info.ssid)?.let { return it }
        if (Build.VERSION.SDK_INT < 31) {
            val wm = context.applicationContext.getSystemService(WifiManager::class.java)
            return NetworksJson.cleanSsid(wm?.connectionInfo?.ssid)
        }
        return null
    }

    /** The SIM this mobile data network belongs to, when Android says (no permission needed). */
    private fun subIdOf(caps: NetworkCapabilities): Int? {
        if (Build.VERSION.SDK_INT < 30) return null // the default data SIM stands in (see LaneBuilder)
        val spec = caps.networkSpecifier
        return if (spec is TelephonyNetworkSpecifier) spec.subscriptionId.takeIf { it >= 0 } else null
    }

    private fun carrierOf(caps: NetworkCapabilities): String? {
        return try {
            var tm = context.getSystemService(TelephonyManager::class.java) ?: return null
            subIdOf(caps)?.let { tm = tm.createForSubscriptionId(it) }
            tm.networkOperatorName?.takeIf { it.isNotBlank() }
        } catch (e: RuntimeException) {
            null
        }
    }

    /** Networks the VPN rides on; the VPN's own reported networks. */
    fun underlying(): Array<Network> = synchronized(lock) {
        states.filter { (_, s) -> s.lp?.interfaceName != null && s.caps != null }.keys.toTypedArray()
    }

    /** The known networks with these handles (`Network.getNetworkHandle()`), for `setUnderlyingNetworks`. */
    fun byHandles(handles: List<Long>): Array<Network> = synchronized(lock) {
        states.keys.filter { it.networkHandle in handles }.toTypedArray()
    }

    /** Blocks until at least one network is known (or the time runs out). True when one is known. */
    fun awaitAny(timeoutMs: Long): Boolean {
        val end = System.currentTimeMillis() + timeoutMs
        synchronized(lock) {
            while (underlyingLocked().isEmpty()) {
                val left = end - System.currentTimeMillis()
                if (left <= 0) return false
                lock.wait(left)
            }
            return true
        }
    }

    private fun underlyingLocked() = states.filter { (_, s) -> s.lp?.interfaceName != null && s.caps != null }

    /** Keep a network of this kind up while at least one route uses it. */
    fun hold(transport: String, on: Boolean) {
        val type = when (transport) {
            "wifi" -> NetworkCapabilities.TRANSPORT_WIFI
            "cellular" -> NetworkCapabilities.TRANSPORT_CELLULAR
            "ethernet" -> NetworkCapabilities.TRANSPORT_ETHERNET
            else -> return
        }
        synchronized(lock) {
            val existing = holds[transport]
            if (on && existing == null) {
                val request = NetworkRequest.Builder()
                    .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                    .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                    .addTransportType(type)
                    .build()
                val callback = object : ConnectivityManager.NetworkCallback() {}
                try {
                    cm.requestNetwork(request, callback, main)
                    holds[transport] = callback
                    AppLog.i("holding $transport")
                } catch (e: RuntimeException) {
                    AppLog.w("cannot hold $transport: ${e.message}")
                }
            } else if (!on && existing != null) {
                holds.remove(transport)
                runCatching { cm.unregisterNetworkCallback(existing) }
                AppLog.i("released $transport")
            }
        }
    }

    fun isHeld(transport: String): Boolean = synchronized(lock) { holds.containsKey(transport) }

    private companion object {
        /** How long after start a list is pushed even if no callback came (a phone with no network). */
        const val FIRST_LIST_MS = 1500L

        /** Android 10 and 11 only: how often to look while another VPN is on, and how long after a revoke. */
        const val OTHER_VPN_CHECK_MS = 4000L
        const val OTHER_VPN_WATCH_MS = 30_000L
    }
}
