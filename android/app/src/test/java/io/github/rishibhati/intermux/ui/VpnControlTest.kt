package io.github.rishibhati.intermux.ui

import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

/** The VPN's state in Settings: what the VPN control and About say, and which button the control offers. */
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

    /** About said "Off (no routes)" for every VPN that is off. */
    @Test
    fun offWithRoutesNeverSaysNoRoutes() {
        val off = control { it.getJSONObject("engine").put("vpn_active", false).put("vpn_reason", "no_consent") }
        assertEquals("Off", off.word)
    }

    @Test
    fun beforeTheFirstSnapshotItIsBeingChecked() {
        assertEquals(Words.VpnControl("Checking…", Tone.FAINT, null), Words.vpnControl(null))
        // It said "Android is starting it." next to "Checking…".
        assertEquals(null, Words.vpnHint(null))
    }

    @Test
    fun startingHasNoButton() {
        assertEquals(Words.VpnControl("Starting…", Tone.FAINT, null), control { it.getJSONObject("engine").put("vpn_starting", true) })
    }

    @Test
    fun theHintFitsTheState() {
        fun hint(edit: (JSONObject) -> Unit): String? = Words.vpnHint(Snap.parse(golden().also(edit)))
        assertEquals("Android is starting it.", hint { it.getJSONObject("engine").put("vpn_starting", true) })
        assertEquals("It starts by itself when you route an app.", hint { it.put("bindings", JSONArray()) })
        assertEquals("Your routes are saved and come back when it is on.", hint { it.getJSONObject("engine").put("other_vpn", true) })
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
