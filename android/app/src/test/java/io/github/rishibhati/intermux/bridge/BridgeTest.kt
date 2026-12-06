package io.github.rishibhati.intermux.bridge

import java.util.concurrent.Executor
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Which ops stay in Kotlin, which go to the engine, and what Kotlin adds around them. */
class BridgeTest {
    private class RecordingEngine(var reply: (String, JSONObject) -> String = { _, _ -> Reply.ok(JSONObject()) }) : Engine {
        val calls = ArrayList<Pair<String, JSONObject>>()
        override val kind = "test"
        override fun init(dataDir: String, platform: Platform) {}
        override fun attachTun(fd: Int, mtu: Int) {}
        override fun detachTun() {}
        override fun updateNetworks(networksJson: String) {}
        override fun version() = "t"
        override fun shutdown() {}
        override fun call(requestJson: String): String {
            val r = JSONObject(requestJson)
            calls.add(r.getString("op") to r.getJSONObject("args"))
            return reply(r.getString("op"), r.getJSONObject("args"))
        }
    }

    private class TestHost : Host {
        var setupNeeded = false
        var vpnOn = false
        var other = false
        val launched = ArrayList<String>()
        var reportPath: String? = null
        var shareOk = true
        var logOk = true
        override fun apps() = JSONArray().put(JSONObject().put("name", "Firefox").put("path", "org.mozilla.firefox"))
        override fun resolveApp(pkg: String) = if (pkg == "org.mozilla.firefox") JSONObject().put("name", "Firefox").put("path", pkg) else null
        override fun uid(pkg: String) = if (pkg.startsWith("org.") || pkg.startsWith("com.")) 10123 else -1
        override fun launch(pkg: String): Boolean { launched.add(pkg); return true }
        override fun needsSetup() = setupNeeded
        override fun requestSetup(done: (Boolean) -> Unit): Boolean { done(true); return true }
        override fun saveReport(snapshotJson: String): String = "/tmp/intermux-report-1.zip".also { reportPath = it }
        override fun shareReport(path: String?) = shareOk
        override fun shareLog() = logOk
        var sim = "needs_permission"
        var simAnswer: Boolean? = true
        override fun simDetails() = sim
        override fun requestSimDetails(done: (Boolean) -> Unit): Boolean {
            val a = simAnswer ?: return false
            if (a) sim = "ok"
            done(a)
            return true
        }
        override fun vpnActive() = vpnOn
        override fun otherVpn() = other
    }

    private val engine = RecordingEngine()
    private val host = TestHost()
    private val direct = Executor { it.run() }
    private val bridge = Bridge(engine, host, direct) { it.run() }

    private fun call(op: String, args: JSONObject = JSONObject()): JSONObject {
        var out: String? = null
        bridge.call(op, args) { out = it }
        return JSONObject(out!!)
    }

    @Test fun kotlinOpsNeverReachTheEngine() {
        for (op in listOf("apps", "resolve_app", "running_apps", "passwordless", "vpn_list", "vpn_connect", "vpn_disconnect", "vpn_import", "open_report", "open_report_folder", "open_log", "setup_engine", "request_sim_details")) {
            call(op, JSONObject().put("path", "org.mozilla.firefox"))
        }
        assertTrue("engine got ${engine.calls}", engine.calls.isEmpty())
    }

    @Test fun saveReportReadsASnapshotAndNothingElse() {
        val r = call("save_report")
        assertTrue(r.getBoolean("ok"))
        assertEquals("/tmp/intermux-report-1.zip", r.getJSONObject("result").getString("path"))
        assertEquals(listOf("snapshot"), engine.calls.map { it.first })
    }

    @Test fun theDeclaredKotlinAndForwardedSetsDoNotOverlap() {
        assertTrue(Bridge.KOTLIN_OPS.intersect(Bridge.FORWARDED_OPS).isEmpty())
    }

    @Test fun forwardedOpsReachTheEngineByName() {
        val plain = Bridge.FORWARDED_OPS - setOf("snapshot", "batch", "start_app", "restore_route", "restore_now")
        for (op in plain) {
            engine.calls.clear()
            call(op, JSONObject().put("iface", "wlan0").put("app", "org.mozilla.firefox"))
            assertEquals(op, 1, engine.calls.size)
            assertEquals(op, engine.calls[0].first)
        }
    }

    @Test fun unknownOpsForwardToo() {
        call("release_adoption", JSONObject())
        assertEquals("release_adoption", engine.calls.single().first)
    }

    @Test fun routeOpsCarryTheUid() {
        call("move_app", JSONObject().put("iface", "wlan0").put("app", "org.mozilla.firefox").put("to", "rmnet0"))
        assertEquals(10123, engine.calls.single().second.getInt("uid"))
    }

    @Test fun stopKillRestartAnswerNotSupportedFromTheEngine() {
        engine.reply = { _, _ -> Reply.error("not_supported", "no") }
        for (op in listOf("stop_app", "kill_app", "restart_app")) {
            val r = call(op, JSONObject().put("app", "org.mozilla.firefox").put("iface", "wlan0"))
            assertEquals("not_supported", r.getString("code"))
        }
        assertEquals(3, engine.calls.size)
    }

    @Test fun batchForwardsThenLaunchesOnlyWhatWasRouted() {
        engine.reply = { _, _ ->
            Reply.ok(
                JSONArray()
                    .put(JSONObject().put("ok", true).put("data", JSONObject().put("launch", true)))
                    .put(JSONObject().put("ok", false).put("error", JSONObject().put("code", "network_missing")))
                    .put(JSONObject().put("ok", true).put("data", JSONObject().put("launch", false))),
            )
        }
        val ops = JSONArray()
            .put(JSONObject().put("iface", "wlan0").put("app", "com.a"))
            .put(JSONObject().put("iface", "wlan0").put("app", "com.b"))
            .put(JSONObject().put("iface", "wlan0").put("app", "com.c").put("running_policy", "adopt"))
        call("batch", JSONObject().put("ops", ops))
        assertEquals(listOf("com.a"), host.launched)
        val sent = engine.calls.single().second.getJSONArray("ops")
        assertEquals(10123, sent.getJSONObject(0).getInt("uid"))
    }

    @Test fun startAppAndRestoreRouteLaunchOnlyWhenTheReplySaysSo() {
        engine.reply = { _, _ -> Reply.ok(JSONObject().put("launch", true)) }
        call("start_app", JSONObject().put("iface", "wlan0").put("app", "com.a"))
        call("restore_route", JSONObject().put("iface", "wlan0").put("app", "com.b"))
        assertEquals(listOf("com.a", "com.b"), host.launched)
        host.launched.clear()
        engine.reply = { _, _ -> Reply.ok(JSONObject().put("launch", false)) }
        call("restore_route", JSONObject().put("iface", "wlan0").put("app", "com.b"))
        assertTrue(host.launched.isEmpty())
        engine.reply = { _, _ -> Reply.error("network_missing", "gone") }
        call("start_app", JSONObject().put("iface", "wlan0").put("app", "com.a"))
        assertTrue(host.launched.isEmpty())
    }

    @Test fun withoutVpnConsentRouteAddingOpsAskForSetup() {
        host.setupNeeded = true
        for (op in listOf("batch", "start_app", "restore_route", "restore_now")) {
            val r = call(op, JSONObject().put("app", "com.a").put("iface", "wlan0").put("ops", JSONArray()))
            assertFalse(op, r.getBoolean("ok"))
            assertEquals(op, "engine_unavailable", r.getString("code"))
        }
        assertTrue(engine.calls.isEmpty())
        // moving or removing never needs consent
        assertTrue(call("remove_route", JSONObject().put("app", "com.a")).getBoolean("ok"))
    }

    @Test fun snapshotGetsTheAndroidEngineFlags() {
        engine.reply = { _, _ -> Reply.ok(JSONObject().put("interfaces", JSONArray()).put("bindings", JSONArray())) }
        host.vpnOn = true
        host.other = true
        host.setupNeeded = true
        val snap = call("snapshot").getJSONObject("result")
        val e = snap.getJSONObject("engine")
        assertTrue(e.getBoolean("needs_setup"))
        assertTrue(e.getBoolean("vpn_active"))
        assertTrue(e.getBoolean("other_vpn"))
        assertEquals("android", snap.getString("platform"))
        assertFalse(snap.getBoolean("can_stop_apps"))
        assertTrue(snap.getBoolean("live_move"))
        assertFalse(snap.getBoolean("vpn_available"))
    }

    @Test fun snapshotKeepsWhatTheEngineAlreadySays() {
        engine.reply = { _, _ -> Reply.ok(JSONObject().put("platform", "android").put("live_move", false)) }
        assertFalse(call("snapshot").getJSONObject("result").getBoolean("live_move"))
    }

    @Test fun engineErrorsPassThrough() {
        engine.reply = { _, _ -> Reply.error("busy", "later") }
        val r = call("snapshot")
        assertEquals("busy", r.getString("code"))
    }

    @Test fun resolveAppAndApps() {
        assertEquals("Firefox", call("resolve_app", JSONObject().put("path", "org.mozilla.firefox")).getJSONObject("result").getString("name"))
        assertEquals("not_found", call("resolve_app", JSONObject().put("path", "x.y")).getString("code"))
        assertEquals(1, call("apps").getJSONArray("result").length())
        assertEquals(0, call("running_apps").getJSONArray("result").length())
        assertFalse(call("passwordless").getBoolean("result"))
        assertEquals("unsupported", call("vpn_connect").getString("code"))
    }

    @Test fun setupEngineAnswersInstalledOrCancelled() {
        assertTrue(call("setup_engine").getJSONObject("result").getBoolean("installed"))
        host.setupNeeded = true
        assertTrue(call("setup_engine").getJSONObject("result").getBoolean("installed"))
    }

    @Test fun badJsonIsAnInvalidRequest() {
        var out: String? = null
        bridge.call("not json") { out = it }
        assertEquals("invalid_request", JSONObject(out!!).getString("code"))
    }

    @Test fun reportsShareOrReportMissing() {
        assertTrue(call("open_report").getBoolean("ok"))
        host.shareOk = false
        assertEquals("not_found", call("open_report").getString("code"))
        host.logOk = false
        assertEquals("not_found", call("open_log").getString("code"))
    }

    @Test fun requestSimDetailsAsksOnlyWhenCalledAndNeverReachesTheEngine() {
        val ok = call("request_sim_details")
        assertTrue(ok.getBoolean("ok"))
        assertEquals("ok", ok.getJSONObject("result").getString("sim_details"))
        // Already allowed: answers at once.
        assertTrue(call("request_sim_details").getBoolean("ok"))
        assertTrue(engine.calls.isEmpty())

        host.sim = "needs_permission"
        host.simAnswer = false
        val denied = call("request_sim_details")
        assertFalse(denied.getBoolean("ok"))
        assertEquals("denied", denied.getString("code"))

        host.simAnswer = null
        assertEquals("setup_failed", call("request_sim_details").getString("code"))

        host.sim = "unsupported"
        assertEquals("unsupported", call("request_sim_details").getString("code"))
    }

    @Test fun snapshotCarriesSimDetailsFromKotlin() {
        engine.reply = { _, _ -> Reply.ok(JSONObject().put("interfaces", JSONArray())) }
        host.sim = "needs_permission"
        assertEquals("needs_permission", call("snapshot").getJSONObject("result").getString("sim_details"))
        host.sim = "ok"
        assertEquals("ok", call("snapshot").getJSONObject("result").getString("sim_details"))
    }

    private fun bindings(vararg status: String): JSONArray = JSONArray().also { rows ->
        status.forEachIndexed { i, st ->
            rows.put(
                JSONObject().put("app", "org.app$i").put("iface", "wlan0").put("status", st)
                    .put("running", st == "routed").put("error", JSONObject.NULL),
            )
        }
    }

    private fun rows(snapshot: JSONObject): List<JSONObject> {
        val rows = snapshot.getJSONObject("result").getJSONArray("bindings")
        return List(rows.length()) { rows.getJSONObject(it) }
    }

    @Test fun noRouteIsRoutedWhileTheVpnIsDown() {
        // The engine's picture is a moment behind: it still says routed.
        engine.reply = { _, _ -> Reply.ok(JSONObject().put("bindings", bindings("routed", "routed", "waiting", "not_running"))) }
        host.vpnOn = false
        val out = rows(call("snapshot"))
        assertEquals(listOf("waiting", "waiting", "waiting", "not_running"), out.map { it.getString("status") })
        assertFalse(out.any { it.getBoolean("running") })
        assertEquals(Bridge.VPN_OFF_MESSAGE, out[0].getString("error"))
        assertEquals("InterMux's VPN is off. Open InterMux to turn it back on.", out[1].getString("error"))
        // A route that waits for another reason keeps its own state and gets no VPN message.
        assertTrue(out[2].isNull("error"))
    }

    @Test fun routesAreRoutedAgainWhenTheVpnComesBack() {
        engine.reply = { _, _ -> Reply.ok(JSONObject().put("bindings", bindings("routed"))) }
        host.vpnOn = false
        assertEquals("waiting", rows(call("snapshot"))[0].getString("status"))
        host.vpnOn = true
        val back = rows(call("snapshot"))[0]
        assertEquals("routed", back.getString("status"))
        assertTrue(back.getBoolean("running"))
        assertTrue(back.isNull("error"))
    }

    @Test fun theEnginesOwnVpnOffMessageIsKept() {
        engine.reply = { _, _ ->
            Reply.ok(
                JSONObject().put("bindings", bindings("routed"))
                    .put("engine", JSONObject().put("vpn_message", "Another VPN took over.")),
            )
        }
        assertEquals("Another VPN took over.", rows(call("snapshot"))[0].getString("error"))
    }

    @Test fun aVpnThatIsStartingShowsWaitingWithoutAnError() {
        engine.reply = { _, _ ->
            Reply.ok(JSONObject().put("bindings", bindings("routed")).put("engine", JSONObject().put("vpn_starting", true)))
        }
        val row = rows(call("snapshot"))[0]
        assertEquals("waiting", row.getString("status"))
        assertTrue(row.isNull("error"))
    }
}
