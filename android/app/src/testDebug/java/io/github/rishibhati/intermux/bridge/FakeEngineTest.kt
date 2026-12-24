package io.github.rishibhati.intermux.bridge

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** The fake engine's snapshot must have the fields in docs/ux-v3-spec.md section 3.1 plus the Android flags. */
class FakeEngineTest {
    private class Recorder : Platform {
        val applied = ArrayList<List<String>>()
        val holds = ArrayList<Pair<String, Boolean>>()
        override fun ownerUid(proto: Int, srcIp: String, srcPort: Int, dstIp: String, dstPort: Int) = -1
        override fun applyRoutedApps(packagesJson: String) {
            val a = JSONArray(packagesJson)
            applied.add(List(a.length()) { a.getString(it) })
        }
        override fun holdNetwork(transport: String, hold: Boolean) { holds.add(transport to hold) }
        override fun notify(json: String) {}
        override fun log(level: Int, msg: String) {}
    }

    private val platform = Recorder()
    private val engine = FakeEngine()

    private val networks = """[
      {"id":"wlan0","handle":11,"transport":"wifi","iface":"wlan0","ssid":"mist","carrier":null,"title":"mist",
       "addrs":["192.168.1.5/24","2001:db8::5/64"],"dns":["192.168.1.1"],"gateway":"192.168.1.1","metered":false,"validated":true,"default":true},
      {"id":"rmnet0","handle":22,"transport":"cellular","iface":"rmnet0","ssid":null,"carrier":"Jio","title":"Jio",
       "addrs":["10.20.30.40/30"],"dns":["8.8.8.8"],"gateway":null,"metered":true,"validated":true,"default":false}]"""

    @Before fun setUp() {
        engine.init("/tmp", platform)
        engine.updateNetworks(networks)
    }

    private fun call(op: String, args: JSONObject = JSONObject()) =
        JSONObject(engine.call(JSONObject().put("op", op).put("args", args).toString()))

    private fun route(iface: String, app: String) =
        call("batch", JSONObject().put("ops", JSONArray().put(JSONObject().put("iface", iface).put("app", app).put("uid", 10100).put("name", app.substringAfterLast('.')))))

    private fun snapshot() = call("snapshot").getJSONObject("result")

    @Test fun snapshotHasTheSharedAndAndroidFields() {
        route("wlan0", "org.mozilla.firefox")
        val s = snapshot()
        for (k in listOf("interfaces", "bindings", "settings", "recently_removed", "notices", "daemon_connected", "passwordless", "vpn_available", "dependencies", "platform", "engine", "can_stop_apps", "live_move")) {
            assertTrue("missing $k", s.has(k))
        }
        assertEquals("android", s.getString("platform"))
        assertFalse(s.getBoolean("can_stop_apps"))
        assertTrue(s.getBoolean("live_move"))
        assertFalse(s.getBoolean("vpn_available"))
        val settings = s.getJSONObject("settings")
        assertTrue(settings.has("auto_restore") && settings.has("route_on_start") && settings.getBoolean("reconnect_on_move"))
        val lane = s.getJSONArray("interfaces").getJSONObject(0)
        for (k in listOf("name", "kind", "state", "bindable", "ipv4", "gateway", "dns", "limit", "rates", "namespace_rates", "has_namespace", "ssid", "title", "waiting", "can_set_dns", "can_set_limit", "can_check_ip")) {
            assertTrue("lane missing $k", lane.has(k))
        }
        assertEquals("wlan0", lane.getString("name"))
        assertEquals("mist", lane.getString("title"))
        assertEquals("up", lane.getString("state"))
        assertEquals(1, lane.getJSONArray("ipv4").length())
        val b = s.getJSONArray("bindings").getJSONObject(0)
        for (k in listOf("iface", "app", "name", "kind", "id", "running", "pids", "log_path", "status", "restore", "network", "running_choice", "error", "saved")) {
            assertTrue("binding missing $k", b.has(k))
        }
        assertEquals("org.mozilla.firefox", b.getString("app"))
        assertEquals("mist", b.getString("network"))
        assertTrue(b.getBoolean("saved"))
    }

    @Test fun routingAnAppAppliesExactlyThatAppAndHoldsItsNetwork() {
        route("rmnet0", "org.mozilla.firefox")
        assertEquals(listOf(listOf("org.mozilla.firefox")), platform.applied)
        assertTrue(platform.holds.contains("cellular" to true))
        route("rmnet0", "org.chromium.chrome")
        assertEquals(listOf("org.chromium.chrome", "org.mozilla.firefox"), platform.applied.last())
    }

    @Test fun removingTheLastRouteAppliesAnEmptyListAndReleasesTheNetwork() {
        route("rmnet0", "org.mozilla.firefox")
        val reply = call("remove_route", JSONObject().put("iface", "rmnet0").put("app", "org.mozilla.firefox"))
        assertEquals("restore_route", reply.getJSONObject("result").getJSONObject("undo").getString("op"))
        assertEquals(emptyList<String>(), platform.applied.last())
        assertTrue(platform.holds.contains("cellular" to false))
        assertEquals(1, snapshot().getJSONArray("recently_removed").length())
    }

    @Test fun movingChangesLaneAndHolds() {
        route("wlan0", "org.mozilla.firefox")
        call("move_app", JSONObject().put("iface", "wlan0").put("app", "org.mozilla.firefox").put("to", "rmnet0"))
        val b = snapshot().getJSONArray("bindings")
        assertEquals(1, b.length())
        assertEquals("rmnet0", b.getJSONObject(0).getString("iface"))
        assertTrue(platform.holds.contains("cellular" to true))
        assertTrue(platform.holds.contains("wifi" to false))
    }

    @Test fun unknownNetworkIsNetworkMissing() {
        val r = route("nope0", "org.mozilla.firefox")
        assertEquals("network_missing", r.getJSONArray("result").getJSONObject(0).getJSONObject("error").getString("code"))
        assertTrue(platform.applied.isEmpty())
    }

    @Test fun stopKillRestartAreNotSupported() {
        for (op in listOf("stop_app", "kill_app", "restart_app")) assertEquals("not_supported", call(op).getString("code"))
    }

    @Test fun restoreRouteBringsARemovedRouteBack() {
        route("wlan0", "org.mozilla.firefox")
        call("remove_route", JSONObject().put("iface", "wlan0").put("app", "org.mozilla.firefox"))
        call("restore_route", JSONObject().put("iface", "wlan0").put("app", "org.mozilla.firefox"))
        assertEquals(1, snapshot().getJSONArray("bindings").length())
        assertEquals(0, snapshot().getJSONArray("recently_removed").length())
        assertEquals(listOf("org.mozilla.firefox"), platform.applied.last())
    }

    @Test fun aLostNetworkKeepsItsLaneAsMissingAndWaiting() {
        route("rmnet0", "org.mozilla.firefox")
        engine.updateNetworks(JSONArray(networks).let { JSONArray().put(it.get(0)) }.toString())
        val lanes = snapshot().getJSONArray("interfaces")
        assertEquals(2, lanes.length())
        val gone = lanes.getJSONObject(1)
        assertEquals("missing", gone.getString("state"))
        assertTrue(gone.getBoolean("waiting"))
        assertEquals("waiting", snapshot().getJSONArray("bindings").getJSONObject(0).getString("status"))
    }

    @Test fun settingsRoundTrip() {
        val r = call("set_settings", JSONObject().put("route_on_start", true))
        assertTrue(r.getJSONObject("result").getJSONObject("settings").getBoolean("route_on_start"))
        call("set_settings", JSONObject().put("reconnect_on_move", false))
        val saved = snapshot().getJSONObject("settings")
        assertFalse(saved.getBoolean("reconnect_on_move"))
        assertTrue(saved.getBoolean("route_on_start"))
    }
}
