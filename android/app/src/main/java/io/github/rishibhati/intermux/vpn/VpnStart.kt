package io.github.rishibhati.intermux.vpn

import android.app.AppOpsManager

/**
 * May InterMux take Android's one VPN now? Only the user may take it from another VPN app: Turn on, a
 * route or a move, the tile, a widget, a shortcut, Always-on. A start nobody asked for (after a reboot, a
 * restart of the process, a retry, a network coming back) leaves a connected VPN alone.
 */
object VpnStart {
    enum class Verdict { START, HELD, NO_CONSENT, OTHER_VPN }

    /**
     * @param active InterMux's VPN is up: a new list of apps only rebuilds it.
     * @param held the user stopped it, or Android revoked it (see [VpnController.heldOff]).
     * @param asked the user asked for this start.
     */
    fun decide(active: Boolean, held: Boolean, asked: Boolean, consentMissing: Boolean, otherVpn: Boolean): Verdict = when {
        active -> Verdict.START
        held -> Verdict.HELD
        consentMissing -> Verdict.NO_CONSENT
        otherVpn && !asked -> Verdict.OTHER_VPN
        else -> Verdict.START
    }

    /**
     * The VPN permission from its app-op, which has no side effect (`VpnService.prepare()` has one). Android
     * sets it to allowed for the consent dialog and for Always-on, and to ignored when the user forgets the
     * VPN. [mode] is null when Android does not say; then [known], what InterMux saw last, stands in.
     */
    fun consentMissing(mode: Int?, known: Boolean): Boolean = when (mode) {
        AppOpsManager.MODE_ALLOWED -> false
        AppOpsManager.MODE_IGNORED, AppOpsManager.MODE_ERRORED -> true
        else -> !known
    }

    /**
     * One connected VPN network. [owner] is the uid of its app, which Android tells only that app (-1 for
     * everybody else); null before Android 11, which does not tell at all.
     */
    data class VpnNet(val owner: Int?, val addresses: List<String>)

    /** True when one of the connected VPNs is not InterMux's. */
    fun otherVpn(nets: List<VpnNet>, ownUid: Int, ownAddress: String): Boolean =
        nets.any { if (it.owner != null) it.owner != ownUid else ownAddress !in it.addresses }
}
