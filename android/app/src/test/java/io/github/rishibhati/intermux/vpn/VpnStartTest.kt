package io.github.rishibhati.intermux.vpn

import android.app.AppOpsManager
import io.github.rishibhati.intermux.vpn.VpnStart.Verdict
import io.github.rishibhati.intermux.vpn.VpnStart.VpnNet
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VpnStartTest {
    private fun decide(active: Boolean = false, held: Boolean = false, asked: Boolean = false, consentMissing: Boolean = false, otherVpn: Boolean = false) =
        VpnStart.decide(active, held, asked, consentMissing, otherVpn)

    @Test fun aStartNobodyAskedForLeavesAnotherVpnAlone() {
        assertEquals(Verdict.OTHER_VPN, decide(otherVpn = true))
        assertEquals(Verdict.START, decide(otherVpn = false))
    }

    @Test fun theUserMayTakeOverFromAnotherVpn() {
        assertEquals(Verdict.START, decide(asked = true, otherVpn = true))
        assertEquals(Verdict.START, decide(asked = true))
    }

    @Test fun aStopOrARevokeHoldsAndIsSaidFirst() {
        assertEquals(Verdict.HELD, decide(held = true))
        assertEquals(Verdict.HELD, decide(held = true, otherVpn = true))
    }

    @Test fun nothingStartsWithoutThePermission() {
        assertEquals(Verdict.NO_CONSENT, decide(consentMissing = true))
        assertEquals(Verdict.NO_CONSENT, decide(consentMissing = true, asked = true, otherVpn = true))
    }

    @Test fun aRunningVpnIsAlwaysRebuilt() {
        assertEquals(Verdict.START, decide(active = true, held = true, consentMissing = true, otherVpn = true))
    }

    @Test fun thePermissionIsTheAppOpAndElseWhatInterMuxKnows() {
        assertFalse(VpnStart.consentMissing(AppOpsManager.MODE_ALLOWED, known = false))
        assertTrue(VpnStart.consentMissing(AppOpsManager.MODE_IGNORED, known = true))
        assertTrue(VpnStart.consentMissing(AppOpsManager.MODE_ERRORED, known = true))
        for (unclear in listOf(null, AppOpsManager.MODE_DEFAULT)) {
            assertFalse(VpnStart.consentMissing(unclear, known = true))
            assertTrue(VpnStart.consentMissing(unclear, known = false))
        }
    }

    @Test fun onlyAForeignVpnIsAnotherVpn() {
        val own = "10.111.0.2"
        fun other(vararg nets: VpnNet) = VpnStart.otherVpn(nets.toList(), 10123, own)
        assertFalse(other())
        // Android 11 and later say whose it is, and only to its owner.
        assertFalse(other(VpnNet(10123, listOf(own))))
        assertTrue(other(VpnNet(-1, listOf("10.8.0.2"))))
        assertTrue(other(VpnNet(-1, listOf(own))))
        // A takeover: both exist for a moment.
        assertTrue(other(VpnNet(10123, listOf(own)), VpnNet(-1, listOf("10.8.0.2"))))
        // Android 10 does not say: InterMux's own address tells.
        assertFalse(other(VpnNet(null, listOf(own, "fd00:696d::2"))))
        assertTrue(other(VpnNet(null, listOf("10.8.0.2"))))
    }
}
