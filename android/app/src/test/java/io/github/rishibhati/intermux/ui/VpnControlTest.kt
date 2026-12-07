package io.github.rishibhati.intermux.ui

import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

/** Settings' in-app VPN control: what it says and which button it offers. */
class VpnControlTest {
    private fun golden(): JSONObject {
        var dir: File? = File(System.getProperty("user.dir")!!).absoluteFile
        while (dir != null) {
            val f = File(dir, "windows/engine/internal/droid/testdata/snapshot.golden.json")
            if (f.isFile) return JSONObject(f.readText())
            dir = dir.parentFile
        }
        error("golden snapshot not found")
    }

    private fun control(edit: (JSONObject) -> Unit = {}): Words.VpnControl {
        val json = golden()
        edit(json)
        return Words.vpnControl(Snap.parse(json))
    }

    @Test
    fun onOffersTurnOff() {
        assertEquals(Words.VpnControl("On", Tone.GREEN, "Turn off"), control { it.getJSONObject("engine").put("vpn_active", true) })
    }

    @Test
    fun offWithRoutesOffersTurnOn() {
        assertEquals(Words.VpnControl("Off", Tone.AMBER, "Turn on"), control {
            it.getJSONObject("engine").put("vpn_active", false).put("vpn_reason", "stopped")
        })
    }

    @Test
    fun startingHasNoButton() {
        assertEquals(Words.VpnControl("Starting…", Tone.FAINT, null), control { it.getJSONObject("engine").put("vpn_starting", true) })
    }

    @Test
    fun noRoutesHasNothingToTurnOn() {
        assertEquals(Words.VpnControl("Off (no routes)", Tone.FAINT, null), control { it.put("bindings", JSONArray()) })
    }

    @Test
    fun anotherVpnCanBeReplacedOnRequest() {
        assertEquals(Words.VpnControl("Another VPN is on", Tone.AMBER, "Turn on"), control { it.getJSONObject("engine").put("other_vpn", true) })
    }
}
