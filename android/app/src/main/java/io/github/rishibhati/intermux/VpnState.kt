package io.github.rishibhati.intermux

/** Process-wide VPN facts the snapshot and the tile report. */
object VpnState {
    @Volatile var active = false
    @Volatile var otherVpn = false
    @Volatile var routedApps: List<String> = emptyList()

    private val listeners = ArrayList<() -> Unit>()

    fun listen(l: () -> Unit) = synchronized(listeners) { listeners.add(l); Unit }
    fun unlisten(l: () -> Unit) = synchronized(listeners) { listeners.remove(l); Unit }

    fun set(active: Boolean, apps: List<String> = routedApps, otherVpn: Boolean = this.otherVpn) {
        this.active = active
        this.routedApps = apps
        this.otherVpn = otherVpn
        val copy = synchronized(listeners) { ArrayList(listeners) }
        copy.forEach { runCatching { it() } }
    }
}
