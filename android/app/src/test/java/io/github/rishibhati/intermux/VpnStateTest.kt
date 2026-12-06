package io.github.rishibhati.intermux

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VpnStateTest {
    @After fun reset() = VpnState.set(false, emptyList(), otherVpn = false, reason = VpnReason.NOT_STARTED)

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
}
