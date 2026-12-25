package io.github.rishibhati.intermux

/** Why the VPN is not up (sent to the engine as `vpn_reason`; the names match the engine's). */
object VpnReason {
    const val NOT_STARTED = "not_started"
    const val START_BLOCKED = "start_blocked"
    const val REVOKED = "revoked"
    const val NO_CONSENT = "no_consent"
    const val STOPPED = "stopped"
    const val FAILED = "failed"
    const val OTHER_VPN = "other_vpn"

    /**
     * InterMux's own failures (never started, Android refused a start from the background, the start
     * failed), and a start left out because another VPN was connected: retried automatically when an
     * InterMux screen comes to the front (which again leaves a connected VPN alone).
     */
    fun autoRetry(reason: String): Boolean =
        reason == NOT_STARTED || reason == START_BLOCKED || reason == FAILED || reason == OTHER_VPN

    /**
     * The user stopped the VPN (Stop, the tile, Turn off), or it was revoked (Android's VPN settings,
     * another VPN): it stays off until the user turns it on. Never restarted automatically.
     */
    fun holdsOff(reason: String): Boolean = reason == STOPPED || reason == REVOKED
}

/** Process-wide VPN facts the snapshot and the tile report. */
object VpnState {
    @Volatile var active = false
    @Volatile private var otherConnected = false

    /** Another app's VPN is connected (see `NetworkMonitor`). Android runs one VPN at a time, so never while ours is up. */
    val otherVpn: Boolean get() = !active && otherConnected

    @Volatile var routedApps: List<String> = emptyList()

    /** Empty while the VPN is up; else one of [VpnReason]. A new process starts as `not_started`. */
    @Volatile var reason: String = VpnReason.NOT_STARTED

    private val listeners = ArrayList<() -> Unit>()

    fun listen(l: () -> Unit) = synchronized(listeners) { listeners.add(l); Unit }
    fun unlisten(l: () -> Unit) = synchronized(listeners) { listeners.remove(l); Unit }

    fun set(
        active: Boolean,
        apps: List<String> = routedApps,
        reason: String = if (active) "" else VpnReason.STOPPED,
    ) {
        this.active = active
        this.routedApps = apps
        this.reason = if (active) "" else reason
        changed()
    }

    /** What the network monitor sees: a connected VPN that is not InterMux's, or none. */
    fun setOther(connected: Boolean) {
        val before = otherVpn
        otherConnected = connected
        if (otherVpn != before) changed()
    }

    private fun changed() {
        val copy = synchronized(listeners) { ArrayList(listeners) }
        copy.forEach { runCatching { it() } }
    }
}
