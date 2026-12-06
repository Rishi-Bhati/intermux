package io.github.rishibhati.intermux.net

import org.json.JSONArray
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LaneBuilderTest {
    private fun wifi() = NetInfo(
        handle = 11L, transport = "wifi", iface = "wlan0", ssid = "mist", carrier = null,
        addrs = listOf("192.168.1.5/24"), dns = listOf("192.168.1.1"), gateway = "192.168.1.1",
        metered = false, validated = true, isDefault = true,
    )

    private fun cell(carrier: String? = "Jio", subId: Int? = null, iface: String = "rmnet0") = NetInfo(
        handle = 22L, transport = "cellular", iface = iface, ssid = null, carrier = carrier,
        addrs = listOf("10.20.30.40/30"), dns = listOf("8.8.8.8"), gateway = null,
        metered = true, validated = true, isDefault = false, subId = subId,
    )

    private fun eth(iface: String, handle: Long = 30L) = NetInfo(
        handle = handle, transport = "ethernet", iface = iface, ssid = null, carrier = null,
        addrs = listOf("10.0.0.9/24"), dns = listOf("10.0.0.1"), gateway = "10.0.0.1",
        metered = false, validated = true, isDefault = false,
    )

    private val jio = SimInfo(subId = 3, slotIndex = 0, carrier = "Jio")
    private val airtel = SimInfo(subId = 4, slotIndex = 1, carrier = "Airtel")

    @Test fun twoSimsGiveTheLiveOneASimTitleAndTheOtherAnUnavailableLane() {
        val out = LaneBuilder.build(listOf(wifi(), cell(subId = 3)), SimState("ok", listOf(jio, airtel), defaultSubId = 3))
        val live = out.first { it.iface == "rmnet0" }
        assertEquals("SIM 1 · Jio", live.title)
        assertEquals(3, live.subId)
        assertEquals(1, live.simSlot)
        assertFalse(live.unavailable)
        val other = out.first { it.iface == "sim4" }
        assertEquals("SIM 2 · Airtel", other.title)
        assertEquals(4, other.subId)
        assertEquals(2, other.simSlot)
        assertEquals("unavailable", other.state)
        assertEquals(0L, other.handle)
        assertEquals("Airtel", other.carrier)
        assertEquals(
            "SIM 2 · Airtel is not the default data SIM. Apps routed here wait until you set it for mobile data in Android settings. " +
                "This phone uses mobile data from one SIM at a time.",
            other.reason,
        )
    }

    @Test fun aPhoneWithTwoActiveDataModemsLeavesOutTheOneSimSentence() {
        val out = LaneBuilder.build(listOf(cell(subId = 3)), SimState("ok", listOf(jio, airtel), 3, oneDataModem = false))
        assertEquals(
            "SIM 2 · Airtel is not the default data SIM. Apps routed here wait until you set it for mobile data in Android settings.",
            out.first { it.unavailable }.reason,
        )
    }

    @Test fun oneSimIsJustTheCarrierWithNoSecondLane() {
        val out = LaneBuilder.build(listOf(cell(subId = 3)), SimState("ok", listOf(jio), 3))
        assertEquals(1, out.size)
        assertEquals("Jio", out[0].title)
        assertEquals(3, out[0].subId)
        // Unknown carrier on a single SIM: the plain word.
        val bare = LaneBuilder.build(listOf(cell(carrier = null, subId = 3)), SimState("ok", listOf(SimInfo(3, 0, null)), 3))
        assertEquals("Mobile data", bare[0].title)
    }

    @Test fun withoutThePermissionThereIsOneMobileDataLaneAndNoSecondSim() {
        val out = LaneBuilder.build(listOf(wifi(), cell(carrier = null)), SimState("needs_permission", defaultSubId = 3))
        assertEquals(2, out.size)
        val c = out.first { it.transport == "cellular" }
        assertEquals("Mobile data", c.title)
        assertEquals(3, c.subId) // the default data SIM is public, the slot is not
        assertNull(c.simSlot)
        assertTrue(out.none { it.unavailable })
        // The network's own subscription wins over the default.
        assertEquals(9, LaneBuilder.build(listOf(cell(subId = 9)), SimState("needs_permission", defaultSubId = 3))[0].subId)
    }

    @Test fun noTelephonyAndNoDefaultDataSimAddNothing() {
        assertEquals(listOf(wifi()), LaneBuilder.build(listOf(wifi()), SimState("unsupported")))
        val out = LaneBuilder.build(listOf(cell()), SimState("ok", listOf(jio, airtel), defaultSubId = -1))
        assertEquals(1, out.size)
        assertNull(out[0].subId)
        // Two mobile networks and no subscription on them: do not guess.
        val two = LaneBuilder.build(listOf(cell(iface = "rmnet0"), cell(iface = "rmnet1")), SimState("needs_permission", defaultSubId = 3))
        assertTrue(two.all { it.subId == null })
    }

    @Test fun bothSimsOnTheSameCarrierStayApartBySlotAndSub() {
        val a = SimInfo(3, 0, "Jio")
        val b = SimInfo(4, 1, "Jio")
        val out = LaneBuilder.build(listOf(cell(subId = 4)), SimState("ok", listOf(a, b), 4))
        assertEquals("SIM 2 · Jio", out.first { it.iface == "rmnet0" }.title)
        val other = out.first { it.unavailable }
        assertEquals("SIM 1 · Jio", other.title)
        assertEquals("sim3", other.iface)
        assertEquals(3, other.subId)
    }

    @Test fun theSimThatIsUpHasNoPlaceholderAndTheDefaultSimWithoutDataHasNone() {
        // SIM 2 is the default but has no network right now (data off): no placeholder for it.
        val out = LaneBuilder.build(listOf(wifi()), SimState("ok", listOf(jio, airtel), defaultSubId = 4))
        assertEquals(listOf("sim3"), out.filter { it.unavailable }.map { it.iface })
    }

    @Test fun severalEthernetNetworksAreNumberedOneIsNot() {
        val one = LaneBuilder.build(listOf(eth("eth0")), SimState("unsupported"))
        assertEquals("Ethernet", one[0].title)
        val two = LaneBuilder.build(listOf(eth("eth1", 31L), eth("eth0")), SimState("unsupported"))
        assertEquals("Ethernet 1", two.first { it.iface == "eth0" }.title)
        assertEquals("Ethernet 2", two.first { it.iface == "eth1" }.title)
        val usb = eth("usb0").copy(transport = "usb")
        assertEquals("USB", LaneBuilder.build(listOf(usb), SimState("unsupported"))[0].title)
        assertEquals("USB 2", LaneBuilder.build(listOf(usb, usb.copy(iface = "usb1")), SimState("unsupported")).first { it.iface == "usb1" }.title)
    }

    @Test fun theJsonCarriesTheSimFieldsOnlyWhereThereAreAny() {
        val out = LaneBuilder.build(listOf(wifi(), cell(subId = 3), eth("eth0")), SimState("ok", listOf(jio, airtel), 3))
        val array = JSONArray(NetworksJson.build(out))
        val byIface = (0 until array.length()).associate { array.getJSONObject(it).getString("iface") to array.getJSONObject(it) }
        val wlan = byIface.getValue("wlan0")
        assertFalse(wlan.has("sub_id") || wlan.has("sim_slot") || wlan.has("state") || wlan.has("reason"))
        assertEquals(13, wlan.length())
        val live = byIface.getValue("rmnet0")
        assertEquals(3, live.getInt("sub_id"))
        assertEquals(1, live.getInt("sim_slot"))
        assertFalse(live.has("state"))
        val ph = byIface.getValue("sim4")
        assertEquals("unavailable", ph.getString("state"))
        assertEquals(0L, ph.getLong("handle"))
        assertEquals("SIM 2 · Airtel", ph.getString("title"))
        assertTrue(ph.getString("reason").contains("not the default data SIM"))
        assertEquals("Ethernet", byIface.getValue("eth0").getString("title"))
        // The SIM without a network sorts after the live mobile lane.
        assertEquals("sim4", array.getJSONObject(array.length() - 1).getString("iface"))
    }
}
