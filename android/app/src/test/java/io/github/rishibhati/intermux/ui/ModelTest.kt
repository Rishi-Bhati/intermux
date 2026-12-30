package io.github.rishibhati.intermux.ui

import java.io.File
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The snapshot -> screen mapping, against the engine's golden snapshot. */
class ModelTest {
    private fun golden(): JSONObject {
        var dir: File? = File(System.getProperty("user.dir")!!).absoluteFile
        while (dir != null) {
            val f = File(dir, "windows/engine/internal/droid/testdata/snapshot.golden.json")
            if (f.isFile) return JSONObject(f.readText())
            dir = dir.parentFile
        }
        error("golden snapshot not found")
    }

    private val snap by lazy { Snap.parse(golden()) }

    @Test
    fun parsesLanesFromTheGoldenSnapshot() {
        assertEquals(listOf("eth0", "wlan0", "rmnet0", "sim4"), snap.lanes.map { it.name })
        val wifi = snap.lane("wlan0")!!
        assertEquals("mist", wifi.title)
        assertTrue(wifi.isDefault)
        assertTrue(wifi.routable)
        assertEquals(listOf("1.1.1.1", "1.0.0.1"), wifi.dns)
        assertFalse(wifi.dnsAuto)
        val cell = snap.lane("rmnet0")!!
        assertEquals("SIM 1 · Jio", cell.title)
        assertTrue(cell.cellular)
        assertFalse(cell.routable)
        assertTrue(cell.waiting)
        assertEquals(10.0, cell.limitDown!!, 0.0)
        assertNull(cell.rates)
    }

    @Test
    fun cardWords() {
        val wifi = snap.lane("wlan0")!!
        val eth = snap.lane("eth0")!!
        val cell = snap.lane("rmnet0")!!
        assertEquals("Wi-Fi", Words.kind(wifi))
        assertEquals("Mobile", Words.kind(cell))
        assertEquals("mist  /  wlan0", Words.subtitle(wifi))
        assertEquals("eth0", Words.subtitle(eth))
        assertEquals("SIM 1 · Jio  /  rmnet0", Words.subtitle(cell))
        assertEquals("Connected" to Tone.GREEN, Words.laneState(wifi))
        assertEquals("Missing" to Tone.AMBER, Words.laneState(cell))
        assertEquals(Tone.VIOLET, Words.routeTone(wifi))
        assertEquals(Tone.GREEN, Words.routeTone(cell))
        assertEquals(Tone.CYAN, Words.routeTone(eth))
        assertEquals(Glyph.WIFI, Words.glyph(wifi))
        assertEquals(Glyph.UP, Words.glyph(cell))
        assertEquals(Glyph.BOTH, Words.glyph(eth))
        assertEquals("4 interfaces  /  1 routed", Words.count(snap))
        assertEquals("1.1.1.1, 1.0.0.1", Words.dns(wifi))
        assertEquals("Automatic", Words.dns(eth))
        assertEquals("Unlimited", Words.limit(wifi))
        assertEquals("↓ 10 / ↑ 2 Mbit/s", Words.limit(cell))
    }

    @Test
    fun theOtherSimIsRoutableButNotInUse() {
        val sim = snap.lane("sim4")!!
        assertTrue(sim.unavailable)
        assertTrue(sim.routable)
        assertFalse(sim.up)
        assertTrue(sim.cellular)
        assertEquals("SIM 2 · Airtel", sim.title)
        assertEquals("Not in use" to Tone.AMBER, Words.laneState(sim))
        assertTrue(sim.reason!!.startsWith("SIM 2 · Airtel is not the default data SIM."))
        val video = snap.route("sim4\u0000video")!!
        assertEquals("Waiting for SIM 2 · Airtel", Words.status(video, snap.laneTitle("sim4")))
        // A SIM never stands in for the default network.
        assertEquals("eth0", snap.copy(lanes = snap.lanes.map { it.copy(isDefault = false) }).defaultLane("sim4")?.name)
    }

    @Test
    fun routeStatusWords() {
        val browser = snap.route("wlan0\u0000browser")!!
        val maps = snap.route("rmnet0\u0000maps")!!
        assertEquals("Routed", Words.status(browser, snap.laneTitle("wlan0")))
        assertEquals(Tone.VIOLET, Words.statusTone(browser, snap.lane("wlan0")))
        assertEquals("Waiting for SIM 1 · Jio", Words.status(maps, snap.laneTitle("rmnet0")))
        assertEquals(Tone.AMBER, Words.statusTone(maps, snap.lane("rmnet0")))
        assertEquals("Routed" to Tone.GREEN, Words.badge(browser))
        assertEquals("Waiting" to Tone.AMBER, Words.badge(maps))
        val failed = browser.copy(status = "failed", error = null)
        assertEquals("Failed: the route could not be applied", Words.status(failed, "mist"))
        assertEquals("Not running", Words.status(browser.copy(status = "not_running"), "mist"))
        // An old peer without status: running decides.
        assertEquals("Routed", Words.status(browser.copy(status = "", running = true), "mist"))
        assertEquals("Waiting for mist", Words.status(maps.copy(network = null), "mist"))
    }

    @Test
    fun topLevelFields() {
        assertTrue(snap.settingsKnown)
        assertTrue(snap.autoRestore)
        assertFalse(snap.routeOnStart)
        assertTrue(snap.reconnectOnMove)
        assertFalse(snap.canStopApps)
        assertTrue(snap.liveMove)
        assertEquals("android", snap.platform)
        assertFalse(snap.engine.needsSetup)
        assertEquals("3.0.0", snap.engine.version)
        assertEquals(1, snap.removed.size)
        assertEquals("Chat", snap.removed[0].name)
        assertEquals(1, snap.notices.size)
        assertNull(snap.notices[0].undo)
        assertEquals("mist", snap.defaultLane()?.title)
        assertEquals(listOf("eth0", "sim4"), snap.moveTargets("wlan0").map { it.name })
        assertEquals(3, snap.activeRoutes().size)
        assertEquals("ok", snap.simDetails)
    }

    @Test
    fun defaultNetworkWhileTheVpnIsTheDefault() {
        val noDefault = snap.copy(lanes = snap.lanes.map { it.copy(isDefault = false) })
        assertEquals("wlan0", noDefault.defaultLane("wlan0")?.name)
        // Without a remembered one: a connected network that is not mobile data.
        assertEquals("eth0", noDefault.defaultLane(null)?.name)
        assertEquals("wlan0", snap.defaultLane("eth0")?.name)
        // Wi-Fi came back while cellular was remembered from when Wi-Fi was away: prefer non-cellular.
        val wifiAndCellUp = noDefault.copy(lanes = noDefault.lanes.map {
            when (it.name) {
                "eth0" -> it.copy(state = "down")
                "rmnet0" -> it.copy(state = "up")
                else -> it
            }
        })
        assertEquals("wlan0", wifiAndCellUp.defaultLane("rmnet0")?.name)
        // When only cellular is up, the remembered cellular lane still stands in.
        val onlyCellUp = wifiAndCellUp.copy(lanes = wifiAndCellUp.lanes.map {
            if (it.name == "wlan0") it.copy(state = "down") else it
        })
        assertEquals("rmnet0", onlyCellUp.defaultLane("rmnet0")?.name)
    }

    @Test
    fun rates() {
        assertEquals("—", Words.rate(null))
        assertEquals("0 B/s", Words.rate(0.0))
        assertEquals("740 kB/s", Words.rate(740_000.0))
        assertEquals("8.4 MB/s", Words.rate(8_400_000.0))
    }

    @Test
    fun removedTimes() {
        assertEquals("removed earlier", Words.removed(0.0, 100.0))
        assertEquals("removed just now", Words.removed(100.0, 130.0))
        assertEquals("removed 5 min ago", Words.removed(100.0, 400.0))
        assertEquals("removed 2 h ago", Words.removed(0.5, 7300.5))
        assertEquals("removed 1 day ago", Words.removed(1.0, 86_401.0))
        assertEquals("removed 3 days ago", Words.removed(1.0, 3 * 86_400.0 + 1))
    }

    @Test
    fun noticesShowOnce() {
        val n = { id: Long -> Notice(id, "n$id", null) }
        val t = NoticeTracker(0, started = false)
        // The first window ever treats what is there as history.
        assertEquals(emptyList<Notice>(), t.take(listOf(n(4), n(5))))
        assertEquals(listOf(n(6)), t.take(listOf(n(4), n(5), n(6))))
        assertEquals(emptyList<Notice>(), t.take(listOf(n(5), n(6))))
        // The engine restarted its counter.
        assertEquals(listOf(n(1), n(2)), t.take(listOf(n(1), n(2))))
        assertEquals(2L, t.last)
    }

    @Test
    fun outdatedBackNoticeClearsWhenNoNetworkIsUp() {
        val offline = snap.copy(lanes = snap.lanes.map { it.copy(state = "down", isDefault = false) })
        val back = "Wi-Fi is back. Browser is routed through it again."
        val gone = "Wi-Fi is gone. Browser paused until it returns."
        assertFalse(Words.noticeOutdated(back, snap))
        assertTrue(Words.noticeOutdated(back, offline))
        assertFalse(Words.noticeOutdated(gone, offline))
    }

    @Test
    fun undoIsKeptVerbatim() {
        val s = Snap.parse(JSONObject("""{"notices":[{"id":3,"text":"x","undo":{"op":"restore_route","args":{"iface":"wlan0","app":"a"}}}]}"""))
        val u = s.notices[0].undo!!
        assertEquals("restore_route", u.op)
        assertEquals("wlan0", u.argsJson().getString("iface"))
        assertEquals("a", u.argsJson().getString("app"))
    }

    @Test
    fun moveNoteFollowsTheReconnectSetting() {
        val off = Snap.parse(JSONObject("""{"settings":{"reconnect_on_move":false}}"""))
        assertFalse(off.reconnectOnMove)
        assertEquals("Maps keeps its open connections on the old network until they close.", Words.moveNote("Maps", off.reconnectOnMove))
        assertEquals("Maps reconnects on the new network.", Words.moveNote("Maps", snap.reconnectOnMove))
    }

    @Test
    fun emptySnapshotHasDefaults() {
        val s = Snap.parse(JSONObject("{}"))
        assertTrue(s.lanes.isEmpty())
        assertFalse(s.settingsKnown)
        assertTrue(s.reconnectOnMove)
        assertNull(s.defaultLane())
    }

    @Test
    fun dnsAndLimitFields() {
        assertEquals(null, DnsPresets.parse("  ").getOrThrow())
        assertEquals(listOf("1.1.1.1", "9.9.9.9"), DnsPresets.parse("1.1.1.1, 9.9.9.9").getOrThrow())
        assertTrue(DnsPresets.parse("1.1.1").isFailure)
        assertTrue(DnsPresets.parse("300.1.1.1").isFailure)
        assertEquals(null, parseLimit("").getOrThrow())
        assertEquals(2.5, parseLimit("2,5").getOrThrow()!!, 0.0)
        assertTrue(parseLimit("-1").isFailure)
        assertTrue(parseLimit("fast").isFailure)
    }

    @Test
    fun busyAndDoneLines() {
        assertEquals("Moving Maps to mist…", Words.busy("move_app", "Maps", "Jio", "mist"))
        assertEquals("Removing the route for Maps…", Words.busy("remove_route", "Maps", "Jio", ""))
        assertEquals("Restored Maps through Jio", Words.done("restore_now", "", "Jio", JSONObject("""{"restored":["Maps"]}""")))
        assertEquals("Nothing waiting on Jio could be restored yet", Words.done("restore_now", "", "Jio", JSONObject("""{"restored":[]}""")))
    }
}
