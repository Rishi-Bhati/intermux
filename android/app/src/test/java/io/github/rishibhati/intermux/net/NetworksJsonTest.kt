package io.github.rishibhati.intermux.net

import org.json.JSONArray
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class NetworksJsonTest {
    private fun wifi(isDefault: Boolean = true, ssid: String? = "mist") = NetInfo(
        handle = 11L, transport = "wifi", iface = "wlan0", ssid = ssid, carrier = null,
        addrs = listOf("192.168.1.5/24", "2001:db8::5/64"), dns = listOf("192.168.1.1"), gateway = "192.168.1.1",
        metered = false, validated = true, isDefault = isDefault,
    )

    private fun cell(isDefault: Boolean = false) = NetInfo(
        handle = 22L, transport = "cellular", iface = "rmnet0", ssid = null, carrier = "Jio",
        addrs = listOf("10.20.30.40/30"), dns = listOf("8.8.8.8"), gateway = null,
        metered = true, validated = true, isDefault = isDefault,
    )

    @Test fun everyContractFieldIsPresentWithItsType() {
        val array = JSONArray(NetworksJson.build(listOf(wifi())))
        val o = array.getJSONObject(0)
        assertEquals("wlan0", o.getString("id"))
        assertEquals(11L, o.getLong("handle"))
        assertEquals("wifi", o.getString("transport"))
        assertEquals("wlan0", o.getString("iface"))
        assertEquals("mist", o.getString("ssid"))
        assertTrue(o.isNull("carrier"))
        assertEquals("mist", o.getString("title"))
        assertEquals("192.168.1.5/24", o.getJSONArray("addrs").getString(0))
        assertEquals("2001:db8::5/64", o.getJSONArray("addrs").getString(1))
        assertEquals("192.168.1.1", o.getJSONArray("dns").getString(0))
        assertEquals("192.168.1.1", o.getString("gateway"))
        assertFalse(o.getBoolean("metered"))
        assertTrue(o.getBoolean("validated"))
        assertTrue(o.getBoolean("default"))
        assertEquals(13, o.length())
    }

    @Test fun cellularCarriesTheCarrierNameAndNullFields() {
        val o = JSONArray(NetworksJson.build(listOf(cell()))).getJSONObject(0)
        assertEquals("cellular", o.getString("transport"))
        assertEquals("Jio", o.getString("carrier"))
        assertEquals("Jio", o.getString("title"))
        assertTrue(o.isNull("ssid"))
        assertTrue(o.isNull("gateway"))
        assertTrue(o.getBoolean("metered"))
        assertFalse(o.getBoolean("default"))
    }

    @Test fun titleFallsBackToTheKindWhenThereIsNoName() {
        assertEquals("Wi-Fi", wifi(ssid = null).title)
        assertEquals("Wi-Fi", wifi(ssid = "  ").title)
        assertEquals("Mobile data", cell().copy(carrier = null).title)
        assertEquals("Ethernet", wifi().copy(transport = "ethernet", ssid = null).title)
        assertEquals("tun9", wifi().copy(transport = "other", ssid = null, iface = "tun9").title)
    }

    @Test fun theDefaultNetworkComesFirstThenWifiBeforeCellular() {
        val list = JSONArray(NetworksJson.build(listOf(cell(isDefault = false), wifi(isDefault = false), cell(isDefault = true).copy(iface = "rmnet1"))))
        assertEquals("rmnet1", list.getJSONObject(0).getString("iface"))
        assertEquals("wlan0", list.getJSONObject(1).getString("iface"))
        assertEquals("rmnet0", list.getJSONObject(2).getString("iface"))
    }

    @Test fun emptyListIsAnEmptyArray() {
        assertEquals("[]", NetworksJson.build(emptyList()))
    }

    @Test fun ssidCleaning() {
        assertEquals("mist", NetworksJson.cleanSsid("\"mist\""))
        assertEquals("mist", NetworksJson.cleanSsid("mist"))
        assertNull(NetworksJson.cleanSsid("<unknown ssid>"))
        assertNull(NetworksJson.cleanSsid("\"\""))
        assertNull(NetworksJson.cleanSsid(null))
    }

    @Test fun cidrDropsTheScope() {
        assertEquals("fe80::1/64", NetworksJson.cidr("fe80::1%wlan0", 64))
        assertEquals("10.0.0.2/32", NetworksJson.cidr("10.0.0.2", 32))
    }
}
