package io.github.rishibhati.intermux

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VpnStateTest {
    @After fun reset() {
        VpnState.set(false, emptyList(), reason = VpnReason.NOT_STARTED)
        VpnState.setOther(false)
    }

    @Test fun aNewProcessStartsOffForAReason() {
        reset()
        assertFalse(VpnState.active)
        assertEquals(VpnReason.NOT_STARTED, VpnState.reason)
    }

    @Test fun upHasNoReasonAndDownKeepsTheOneGiven() {
        VpnState.set(true, listOf("org.app"))
        assertTrue(VpnState.active)
        assertEquals("", VpnState.reason)
        VpnState.set(false, emptyList(), reason = VpnReason.START_BLOCKED)
        assertEquals(VpnReason.START_BLOCKED, VpnState.reason)
        VpnState.set(true, listOf("org.app"))
        assertEquals("", VpnState.reason)
    }

    @Test fun downWithoutAReasonMeansTheUserStoppedIt() {
        VpnState.set(true, listOf("org.app"))
        VpnState.set(false, emptyList())
        assertEquals(VpnReason.STOPPED, VpnState.reason)
    }

    @Test fun listenersHearEveryChange() {
        var n = 0
        val l = { n++; Unit }
        VpnState.listen(l)
        VpnState.set(true, listOf("org.app"))
        VpnState.set(false, emptyList(), reason = VpnReason.REVOKED)
        VpnState.unlisten(l)
        VpnState.set(true, listOf("org.app"))
        assertEquals(2, n)
    }

    /** It was a guess: any revoke counted as another VPN, also Disconnect in Android's settings. */
    @Test fun aRevokeAloneDoesNotMeanAnotherVpn() {
        VpnState.set(true, listOf("org.app"))
        VpnState.set(false, emptyList(), reason = VpnReason.REVOKED)
        assertFalse(VpnState.otherVpn)
        VpnState.setOther(true)
        assertTrue(VpnState.otherVpn)
        VpnState.setOther(false)
        assertFalse(VpnState.otherVpn)
        assertEquals(VpnReason.REVOKED, VpnState.reason)
    }

    @Test fun anotherVpnIsHeardOnceAndNotWhileOursIsUp() {
        var n = 0
        val l = { n++; Unit }
        VpnState.listen(l)
        VpnState.setOther(true)
        VpnState.setOther(true)
        assertEquals(1, n)
        VpnState.set(true, listOf("org.app"))
        assertFalse(VpnState.otherVpn)
        VpnState.setOther(false)   // the one InterMux took over from
        assertEquals(2, n)
        VpnState.unlisten(l)
    }

    @Test fun onlyInterMuxsOwnFailuresAreRetriedAutomatically() {
        assertTrue(VpnReason.autoRetry(VpnReason.NOT_STARTED))
        assertTrue(VpnReason.autoRetry(VpnReason.START_BLOCKED))
        assertTrue(VpnReason.autoRetry(VpnReason.FAILED))
        // Left out for another VPN: tried again later, and VpnStart still leaves a connected VPN alone.
        assertTrue(VpnReason.autoRetry(VpnReason.OTHER_VPN))
        // The user stopped it, or Android/the user revoked it: never restarted by itself.
        assertFalse(VpnReason.autoRetry(VpnReason.STOPPED))
        assertFalse(VpnReason.autoRetry(VpnReason.REVOKED))
        // No consent: a retry cannot work; the app asks for consent instead.
        assertFalse(VpnReason.autoRetry(VpnReason.NO_CONSENT))
        // While up there is no reason, and nothing to retry.
        assertFalse(VpnReason.autoRetry(""))
    }

    @Test fun aStopOrARevokeHoldsTheVpnOff() {
        assertTrue(VpnReason.holdsOff(VpnReason.STOPPED))
        assertTrue(VpnReason.holdsOff(VpnReason.REVOKED))
        assertFalse(VpnReason.holdsOff(VpnReason.START_BLOCKED))
        assertFalse(VpnReason.holdsOff(VpnReason.FAILED))
        assertFalse(VpnReason.holdsOff(VpnReason.NOT_STARTED))
        assertFalse(VpnReason.holdsOff(VpnReason.NO_CONSENT))
        // No reason is ever both.
        for (r in listOf(VpnReason.NOT_STARTED, VpnReason.START_BLOCKED, VpnReason.REVOKED, VpnReason.NO_CONSENT, VpnReason.STOPPED, VpnReason.FAILED, VpnReason.OTHER_VPN)) {
            assertFalse(r, VpnReason.autoRetry(r) && VpnReason.holdsOff(r))
        }
    }
}
