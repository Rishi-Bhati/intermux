package io.github.rishibhati.intermux.widget

import io.github.rishibhati.intermux.ui.Tone
import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The snapshot -> widget mapping, against the engine's golden snapshot and variations of it. */
class WidgetModelTest {
    private fun golden(): JSONObject {
        var dir: File? = File(System.getProperty("user.dir")!!).absoluteFile
        while (dir != null) {
            val f = File(dir, "windows/engine/internal/droid/testdata/snapshot.golden.json")
            if (f.isFile) return JSONObject(f.readText())
            dir = dir.parentFile
        }
        error("golden snapshot not found")
    }

    /** The golden snapshot with the VPN up (it is recorded with the VPN down). */
    private fun vpnOn(): JSONObject = golden().also { it.getJSONObject("engine").put("vpn_active", true) }

    @Test
    fun routingHeaderAndLaneOrder() {
        val m = WidgetModel.build(vpnOn())
        assertEquals(Head.ROUTING, m.head)
        assertEquals("Routing 1 app", m.title)
        assertEquals("3 apps · 2 waiting · Default: mist", m.sub)
        assertEquals("2 waiting · 3 networks", m.subShort)
        assertNull(m.action)
        assertEquals(3, m.total)
        assertEquals(1, m.routed)
        // Lanes with apps first, then routable lanes without apps; eth0 has none but is routable.
        assertEquals(listOf("wlan0", "rmnet0", "sim4", "eth0"), m.lanes.map { it.name })
        assertFalse(m.lastKnown)
    }

    @Test
    fun reconnectOnMoveFollowsTheSetting() {
        assertTrue(WidgetModel.build(vpnOn()).reconnectOnMove)
        val off = vpnOn().also { it.getJSONObject("settings").put("reconnect_on_move", false) }
        assertFalse(WidgetModel.build(off).reconnectOnMove)
    }

    @Test
    fun laneWords() {
        val m = WidgetModel.build(vpnOn())
        val wifi = m.lane("wlan0")!!
        assertEquals("mist", wifi.title)
        assertEquals("Wi-Fi", wifi.line)
        assertEquals(Tone.VIOLET, wifi.tone)
        assertEquals("Connected", wifi.badge)
        assertEquals("mist", wifi.identity)
        val sim1 = m.lane("rmnet0")!!
        assertEquals("Missing", sim1.problem)
        assertEquals(Tone.AMBER, sim1.lineTone)
        assertEquals("SIM 1", sim1.short)
        val sim2 = m.lane("sim4")!!
        assertEquals("Not in use", sim2.line)
        assertEquals("sim:4", sim2.identity)
        assertEquals(2, sim2.simSlot)
        assertTrue(sim2.reason!!.contains("not the default data SIM"))
        val eth = m.lane("eth0")!!
        assertEquals("Ethernet", eth.title)
        assertEquals("Plugged in", eth.line)
        assertEquals(Tone.CYAN, eth.tone)
    }

    @Test
    fun appWords() {
        val m = WidgetModel.build(vpnOn())
        assertEquals("Routed", m.app("browser")!!.word)
        assertEquals("Waiting for SIM 2 · Airtel", m.app("video")!!.word)
        assertEquals(Tone.AMBER, m.app("video")!!.tone)
        assertNull(m.app("chat"))
    }

    @Test
    fun vpnOffSaysSoAndOffersTurnOn() {
        val m = WidgetModel.build(golden())
        assertEquals(Head.OFF, m.head)
        assertEquals("VPN is off", m.title)
        assertEquals("3 apps waiting", m.sub)
        assertEquals(HeadAction.TURN_ON, m.action)
        assertTrue(m.vpnBlocked)
        // An app on a working lane waits for the VPN; one on a SIM not in use waits for the SIM.
        assertEquals("Waiting: VPN is off", m.app("browser")!!.word)
        assertEquals("Waiting: VPN is off", m.lane("wlan0")!!.line)
        assertEquals("Waiting for SIM 2 · Airtel", m.app("video")!!.word)
    }

    @Test
    fun lastKnownNeverClaimsTheVpnIsUp() {
        val m = WidgetModel.build(vpnOn(), lastKnown = true)
        assertEquals(Head.OFF, m.head)
        assertTrue(m.lastKnown)
        assertEquals("Last known · 3 apps waiting", m.sub)
        assertEquals("Last known", m.subShort)
        assertEquals(HeadAction.TURN_ON, m.action)
    }

    @Test
    fun consentOtherVpnStarting() {
        val consent = WidgetModel.build(vpnOn(), consentMissing = true)
        assertEquals(Head.CONSENT, consent.head)
        assertEquals(HeadAction.ALLOW, consent.action)

        val other = golden().also { it.getJSONObject("engine").put("other_vpn", true) }
        assertEquals(Head.OTHER_VPN, WidgetModel.build(other).head)
        assertNull(WidgetModel.build(other).action)

        val starting = golden().also { it.getJSONObject("engine").put("vpn_starting", true) }
        val s = WidgetModel.build(starting)
        assertEquals(Head.STARTING, s.head)
        assertEquals("Starting…", s.title)
        assertEquals("Starting…", s.app("browser")!!.word)
    }

    @Test
    fun noRoutesStillListsLanes() {
        val json = vpnOn().put("bindings", JSONArray())
        val m = WidgetModel.build(json)
        assertEquals(Head.NO_ROUTES, m.head)
        assertEquals("No apps routed", m.title)
        assertEquals(HeadAction.ROUTE, m.action)
        // Only routable lanes remain: the missing SIM 1 lane goes once nothing waits for it.
        assertEquals(listOf("eth0", "wlan0", "sim4"), m.lanes.map { it.name })
    }

    @Test
    fun ethernetUnpluggedSaysUnplugged() {
        val json = vpnOn()
        val eth = json.getJSONArray("interfaces").getJSONObject(0)
        eth.put("state", "missing")
        json.getJSONArray("bindings").put(JSONObject().put("app", "game").put("name", "Game").put("iface", "eth0").put("status", "waiting").put("active", true))
        val m = WidgetModel.build(json)
        assertEquals("Unplugged", m.lane("eth0")!!.line)
        assertEquals("Waiting for Ethernet", m.app("game")!!.word)
    }

    @Test
    fun simsNeedTwoSimLanes() {
        val m = WidgetModel.build(vpnOn())
        assertEquals(SimMode.ONE_SIM, m.sims.mode) // only sim4 has a slot in the golden snapshot
        val json = vpnOn()
        json.getJSONArray("interfaces").getJSONObject(2).put("sim_slot", 1).put("sub_id", 3)
        val two = WidgetModel.build(json)
        assertEquals(SimMode.CHIPS, two.sims.mode)
        assertEquals(listOf(1, 2), two.sims.chips.map { it.slot })
        assertFalse(two.sims.chips[0].data) // SIM 1 is missing in this snapshot
        assertEquals(listOf("video"), two.sims.chips[1].waiting.map { it.pkg })
        assertEquals(1, two.sims.waiting)
        val perm = vpnOn().put("sim_details", "needs_permission")
        assertEquals(SimMode.NEEDS_PERMISSION, WidgetModel.build(perm).sims.mode)
    }

    @Test
    fun ratesOnlyWhenTurnedOn() {
        val json = vpnOn()
        json.getJSONArray("interfaces").getJSONObject(1).put("rates", JSONObject().put("down", 1500.0).put("up", 20.0))
        val off = WidgetModel.build(json)
        assertNull(off.lane("wlan0")!!.down)
        assertNull(off.totalRates())
        val on = WidgetModel.build(json, ratesOn = true)
        assertEquals(1500.0, on.lane("wlan0")!!.down!!, 0.0)
        assertEquals(1500.0, on.totalRates()!!.first, 0.0)
        // Rates never show while the VPN is off.
        assertNull(WidgetModel.build(golden(), ratesOn = true).lane("wlan0")!!.down)
    }

    @Test
    fun modelEqualityIgnoresRatesWhenOff() {
        val a = vpnOn()
        val b = vpnOn()
        b.getJSONArray("interfaces").getJSONObject(1).put("rates", JSONObject().put("down", 9999.0).put("up", 1.0))
        assertEquals(WidgetModel.build(a), WidgetModel.build(b))
        assertNotEquals(WidgetModel.build(a, ratesOn = true), WidgetModel.build(b, ratesOn = true))
    }

    @Test
    fun switchButtonsKeepSnapshotOrder() {
        val m = WidgetModel.build(vpnOn())
        // Browser is on wlan0; routable lanes are eth0, wlan0 and sim4 (rmnet0 is missing).
        val wide = SwitchModel.view(m, "browser", "Browser", emptyList(), 4)
        assertEquals(listOf("eth0", "wlan0", "sim4"), wide.buttons.map { it.name })
        assertEquals("wlan0", wide.current!!.lane)
        // Two buttons: the lane now, then the lane used before.
        val two = SwitchModel.view(m, "browser", "Browser", listOf("sim4"), 2)
        assertEquals(listOf("wlan0", "sim4"), two.buttons.map { it.name })
        // An app without a route: Recently removed brings its old lane first.
        val chat = SwitchModel.view(m, "chat", "Chat", emptyList(), 1)
        assertNull(chat.current)
        assertEquals(listOf("eth0"), chat.buttons.map { it.name })
        // A missing lane stays while the app is on it.
        val maps = SwitchModel.view(m, "maps", "Maps", emptyList(), 4)
        assertEquals(listOf("eth0", "wlan0", "rmnet0", "sim4"), maps.buttons.map { it.name })
        assertEquals("Missing", SwitchModel.buttonWord(m, m.lane("rmnet0")!!, true))
        assertNull(SwitchModel.buttonWord(m, m.lane("wlan0")!!, true))
        assertEquals("VPN is off", SwitchModel.buttonWord(WidgetModel.build(golden()), m.lane("wlan0")!!, true))
    }

    @Test
    fun switchOps() {
        val m = WidgetModel.build(vpnOn())
        val move = SwitchModel.op(m, "browser", "Browser", "eth0")!!
        assertEquals("move_app", move.first)
        assertEquals("wlan0", move.second.getString("iface"))
        assertEquals("eth0", move.second.getString("to"))
        assertEquals("adopt", move.second.getString("running_policy"))
        assertNull(SwitchModel.op(m, "browser", "Browser", "wlan0"))
        val remove = SwitchModel.op(m, "browser", "Browser", "")!!
        assertEquals("remove_route", remove.first)
        val add = SwitchModel.op(m, "chat", "Chat", "eth0")!!
        assertEquals("batch", add.first)
        val item = add.second.getJSONArray("ops").getJSONObject(0)
        // "adopt" registers the route without starting the app.
        assertEquals("adopt", item.getString("op"))
        assertEquals("Chat", item.getString("name"))
        assertNull(SwitchModel.op(m, "chat", "Chat", ""))
    }
}
