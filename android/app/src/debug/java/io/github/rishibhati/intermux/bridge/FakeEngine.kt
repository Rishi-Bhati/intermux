package io.github.rishibhati.intermux.bridge

import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.system.Os
import android.system.OsConstants
import android.system.StructPollfd
import java.net.InetAddress
import org.json.JSONArray
import org.json.JSONObject

/**
 * An in-memory stand-in for the Go engine. Keeps routes, answers the same ops in the same shapes,
 * and calls ApplyRoutedApps / HoldNetwork the way the real engine does. While a tun is attached it
 * reads packets, drops them, and asks the platform for the owner of every TCP SYN it sees.
 */
class FakeEngine : Engine {
    override val kind = "fake"

    private class Route(
        val iface: String,
        val app: String,
        var uid: Int,
        var name: String,
        var restore: Boolean = true,
        var runningChoice: String = "ask",
        var network: String? = null,
    )

    private val lock = Any()
    private var platform: Platform? = null
    private var networks = JSONArray()
    private val routes = ArrayList<Route>()
    private val removed = ArrayList<JSONObject>()
    private val notices = ArrayList<JSONObject>()
    private var noticeId = 0
    private var autoRestore = true
    private var routeOnStart = false
    private var reconnectOnMove = true
    private val dns = HashMap<String, JSONArray>()
    private val limits = HashMap<String, JSONObject>()
    private val held = HashSet<String>()
    private var applied: List<String> = emptyList()
    private var attached = false
    private val lastSeen = HashMap<Int, Long>() // uid -> elapsedRealtime of the last flow

    private var reader: TunReader? = null

    override fun init(dataDir: String, platform: Platform) {
        this.platform = platform
    }

    override fun version(): String = "fake-1"

    override fun shutdown() {
        synchronized(lock) { reader?.halt(); reader = null }
    }

    override fun updateNetworks(networksJson: String) {
        val resync = synchronized(lock) {
            networks = try { JSONArray(networksJson) } catch (e: Exception) { JSONArray() }
            true
        }
        if (resync) syncHolds()
    }

    // ---- tun --------------------------------------------------------------------------------

    override fun attachTun(fd: Int, mtu: Int) {
        val p = ParcelFileDescriptor.adoptFd(fd)
        synchronized(lock) {
            // The new fd is live; the old reader stops and closes its fd afterwards.
            val old = reader
            reader = TunReader(p).also { it.start() }
            old?.halt()
            attached = true
        }
        platform?.log(4, "fake: tun attached (fd $fd, mtu $mtu)")
    }

    override fun detachTun() {
        synchronized(lock) {
            reader?.halt()
            reader = null
            attached = false
        }
    }

    private inner class TunReader(private val pfd: ParcelFileDescriptor) : Thread("fake-tun") {
        @Volatile private var running = true
        private var logged = 0

        fun halt() {
            running = false
        }

        override fun run() {
            val fd = pfd.fileDescriptor
            val buf = ByteArray(4096)
            val poll = arrayOf(StructPollfd().apply { this.fd = fd; events = OsConstants.POLLIN.toShort() })
            try {
                while (running) {
                    poll[0].revents = 0
                    if (Os.poll(poll, 300) <= 0) continue
                    val n = try { Os.read(fd, buf, 0, buf.size) } catch (e: android.system.ErrnoException) {
                        if (e.errno == OsConstants.EAGAIN) continue else break
                    }
                    if (n <= 0) break
                    inspect(buf, n)
                }
            } catch (e: Exception) {
                platform?.log(5, "fake: tun reader ended: ${e.message}")
            } finally {
                try { pfd.close() } catch (_: Exception) {}
            }
        }

        private fun inspect(b: ByteArray, n: Int) {
            val version = (b[0].toInt() shr 4) and 0xF
            val src: ByteArray
            val dst: ByteArray
            val l4: Int
            val proto: Int
            if (version == 4 && n >= 20) {
                proto = b[9].toInt() and 0xFF
                l4 = (b[0].toInt() and 0xF) * 4
                src = b.copyOfRange(12, 16); dst = b.copyOfRange(16, 20)
            } else if (version == 6 && n >= 40) {
                proto = b[6].toInt() and 0xFF
                l4 = 40
                src = b.copyOfRange(8, 24); dst = b.copyOfRange(24, 40)
            } else return
            if (proto != 6 || n < l4 + 14) return
            val flags = b[l4 + 13].toInt() and 0xFF
            val syn = flags and 0x02 != 0 && flags and 0x10 == 0
            if (!syn) return
            val sport = ((b[l4].toInt() and 0xFF) shl 8) or (b[l4 + 1].toInt() and 0xFF)
            val dport = ((b[l4 + 2].toInt() and 0xFF) shl 8) or (b[l4 + 3].toInt() and 0xFF)
            val s = InetAddress.getByAddress(src).hostAddress ?: return
            val d = InetAddress.getByAddress(dst).hostAddress ?: return
            val t0 = SystemClock.elapsedRealtimeNanos()
            val uid = platform?.ownerUid(6, s, sport, d, dport) ?: -1
            val us = (SystemClock.elapsedRealtimeNanos() - t0) / 1000
            if (uid >= 0) synchronized(lock) { lastSeen[uid] = SystemClock.elapsedRealtime() }
            if (logged < 40) {
                logged++
                platform?.log(4, "fake: SYN $s:$sport -> $d:$dport owner uid=$uid (${us} us)")
            }
        }
    }

    // ---- ops ----------------------------------------------------------------------------------

    override fun call(requestJson: String): String {
        val request = try { JSONObject(requestJson) } catch (e: Exception) {
            return Reply.error("invalid_request", "The request is not valid JSON.")
        }
        val op = request.optString("op")
        val args = request.optJSONObject("args") ?: JSONObject()
        val reply = try {
            synchronized(lock) { dispatch(op, args) }
        } catch (e: ApiError) {
            Reply.error(e.code, e.message ?: "")
        }
        syncPlatform()
        return reply
    }

    private class ApiError(val code: String, message: String) : Exception(message)

    private fun dispatch(op: String, args: JSONObject): String = when (op) {
        "snapshot" -> Reply.ok(snapshot())
        "version" -> Reply.ok(JSONObject().put("version", version()))
        "platform_state" -> Reply.ok(JSONObject())
        "vpn_config" -> vpnConfig()
        "batch" -> batch(args)
        "move_app" -> move(args)
        "remove_route" -> removeRoute(args)
        "restore_route" -> restoreRoute(args)
        "forget_route" -> {
            val r = find(args.optString("iface"), args.optString("app"))
            if (r != null) routes.remove(r)
            removed.removeAll { it.optString("iface") == args.optString("iface") && it.optString("app") == args.optString("app") }
            Reply.ok(JSONObject())
        }
        "start_app" -> {
            if (find(args.optString("iface"), args.optString("app")) == null) throw ApiError("not_saved", "This route is not saved.")
            Reply.ok(JSONObject().put("launch", true))
        }
        "set_settings" -> {
            if (args.has("auto_restore")) autoRestore = args.optBoolean("auto_restore")
            if (args.has("route_on_start")) routeOnStart = args.optBoolean("route_on_start")
            if (args.has("reconnect_on_move")) reconnectOnMove = args.optBoolean("reconnect_on_move")
            Reply.ok(JSONObject().put("settings", settings()))
        }
        "set_route_options" -> {
            val r = find(args.optString("iface"), args.optString("app")) ?: throw ApiError("not_saved", "This route is not saved.")
            if (args.has("restore")) r.restore = args.optBoolean("restore")
            if (args.has("running_choice")) r.runningChoice = args.optString("running_choice")
            if (args.has("network")) r.network = if (args.isNull("network")) null else args.optString("network")
            Reply.ok(JSONObject())
        }
        "restore_now" -> restoreNow(args.optString("iface"))
        "verify" -> {
            val iface = args.optString("iface")
            if (lane(iface) == null) throw ApiError("network_missing", "That network is not connected.")
            Reply.ok(JSONObject().put("ip", "192.0.2.${(iface.hashCode() and 0x7F) + 1}").put("iface", iface))
        }
        "set_dns" -> {
            val iface = args.optString("iface")
            if (args.isNull("dns") || !args.has("dns")) dns.remove(iface) else dns[iface] = args.optJSONArray("dns") ?: JSONArray()
            Reply.ok(JSONObject())
        }
        "set_limit" -> {
            val iface = args.optString("iface")
            if (args.isNull("down") && args.isNull("up")) limits.remove(iface)
            else limits[iface] = JSONObject().put("down", args.opt("down") ?: JSONObject.NULL).put("up", args.opt("up") ?: JSONObject.NULL)
            Reply.ok(JSONObject())
        }
        "remove_namespace" -> {
            routes.removeAll { it.iface == args.optString("iface") }
            Reply.ok(JSONObject())
        }
        "reconnect", "teardown_idle" -> Reply.ok(JSONObject())
        "reset" -> {
            routes.clear(); removed.clear(); dns.clear(); limits.clear()
            Reply.ok(JSONObject())
        }
        "stop_app", "kill_app", "restart_app" ->
            throw ApiError("not_supported", "Android does not let InterMux close other apps.")
        else -> throw ApiError("invalid_request", "unknown operation")
    }

    private fun find(iface: String, app: String) = routes.firstOrNull { it.iface == iface && it.app == app }

    private fun lane(iface: String): JSONObject? {
        for (i in 0 until networks.length()) {
            val n = networks.optJSONObject(i) ?: continue
            if (n.optString("iface") == iface) return n
        }
        return null
    }

    private fun addRoute(item: JSONObject): Route {
        val iface = item.optString("iface")
        val app = item.optString("app")
        if (app.isEmpty()) throw ApiError("invalid_request", "No app was given.")
        val net = lane(iface) ?: throw ApiError("network_missing", "That network is not connected.")
        val existing = routes.firstOrNull { it.app == app }
        val route = existing ?: Route(iface, app, item.optInt("uid", -1), item.optString("name").ifEmpty { app })
        if (existing != null) routes.remove(existing)
        val moved = Route(
            iface, app, item.optInt("uid", route.uid), route.name,
            item.optBoolean("restore", route.restore), route.runningChoice,
            net.optString("ssid").takeIf { it.isNotEmpty() && it != "null" },
        )
        routes.add(moved)
        removed.removeAll { it.optString("iface") == iface && it.optString("app") == app }
        return moved
    }

    private fun batch(args: JSONObject): String {
        val out = JSONArray()
        val ops = args.optJSONArray("ops") ?: JSONArray()
        for (i in 0 until ops.length()) {
            val item = ops.optJSONObject(i) ?: JSONObject()
            try {
                addRoute(item)
                val adopt = item.optString("op") == "adopt" || item.optString("running_policy") == "adopt"
                out.put(JSONObject().put("ok", true).put("data", JSONObject().put("id", item.optString("app")).put("launch", !adopt)))
            } catch (e: ApiError) {
                out.put(JSONObject().put("ok", false).put("error", JSONObject().put("code", e.code).put("message", e.message)))
            }
        }
        return Reply.ok(out)
    }

    private fun move(args: JSONObject): String {
        val app = args.optString("app")
        val to = args.optString("to")
        val route = find(args.optString("iface"), app) ?: routes.firstOrNull { it.app == app }
            ?: throw ApiError("not_found", "No routed app matches this request.")
        lane(to) ?: throw ApiError("network_missing", "That network is not connected.")
        addRoute(JSONObject().put("iface", to).put("app", app).put("uid", route.uid).put("restore", args.optBoolean("restore", route.restore)))
        return Reply.ok(JSONObject())
    }

    private fun removeRoute(args: JSONObject): String {
        val iface = args.optString("iface")
        val app = args.optString("app")
        val r = find(iface, app) ?: throw ApiError("not_found", "No routed app matches this request.")
        routes.remove(r)
        removed.add(
            JSONObject().put("app", r.app).put("name", r.name).put("iface", r.iface)
                .put("network", r.network ?: JSONObject.NULL).put("removed_at", System.currentTimeMillis() / 1000),
        )
        val undo = JSONObject().put("op", "restore_route").put("args", JSONObject().put("iface", iface).put("app", app))
        return Reply.ok(JSONObject().put("undo", undo))
    }

    private fun restoreRoute(args: JSONObject): String {
        val iface = args.optString("iface")
        val app = args.optString("app")
        val old = removed.firstOrNull { it.optString("iface") == iface && it.optString("app") == app }
        addRoute(JSONObject().put("iface", iface).put("app", app).put("uid", args.optInt("uid", -1)).put("name", old?.optString("name") ?: app))
        return Reply.ok(JSONObject().put("launch", false))
    }

    private fun vpnConfig(): String {
        val handles = JSONArray()
        for (i in 0 until networks.length()) networks.optJSONObject(i)?.let { handles.put(it.optLong("handle")) }
        return Reply.ok(JSONObject().put("underlying", handles).put("ready", handles.length() > 0))
    }

    /** Re-applies saved routes of a lane; also brings the VPN back when it was stopped. */
    private fun restoreNow(iface: String): String {
        val names = JSONArray()
        for (r in routes) if (r.iface == iface) names.put(r.name)
        applied = emptyList() // force ApplyRoutedApps again
        return Reply.ok(JSONObject().put("restored", names))
    }

    // ---- snapshot ------------------------------------------------------------------------------

    private fun settings() = JSONObject().put("auto_restore", autoRestore).put("route_on_start", routeOnStart)
        .put("reconnect_on_move", reconnectOnMove)

    private fun snapshot(): JSONObject {
        val interfaces = JSONArray()
        val seen = HashSet<String>()
        val now = SystemClock.elapsedRealtime()
        for (i in 0 until networks.length()) {
            val n = networks.optJSONObject(i) ?: continue
            val iface = n.optString("iface")
            seen.add(iface)
            val v4 = JSONArray()
            val addrs = n.optJSONArray("addrs") ?: JSONArray()
            for (j in 0 until addrs.length()) if (!addrs.getString(j).contains(':')) v4.put(addrs.getString(j))
            val live = routes.any { it.iface == iface } && attached
            interfaces.put(
                JSONObject()
                    .put("name", iface).put("kind", n.optString("transport")).put("state", "up").put("bindable", true)
                    .put("ipv4", v4).put("gateway", n.opt("gateway") ?: JSONObject.NULL)
                    .put("dns", dns[iface] ?: n.optJSONArray("dns") ?: JSONArray())
                    .put("limit", limits[iface] ?: JSONObject.NULL)
                    .put("rates", JSONObject.NULL).put("namespace_rates", JSONObject.NULL)
                    .put("has_namespace", true)
                    .put("ssid", n.opt("ssid") ?: JSONObject.NULL)
                    .put("title", n.optString("title", iface))
                    .put("waiting", false).put("can_set_dns", true).put("can_set_limit", true).put("can_check_ip", live)
                    .put("handle", n.optLong("handle")).put("carrier", n.opt("carrier") ?: JSONObject.NULL)
                    .put("metered", n.optBoolean("metered")).put("default", n.optBoolean("default")),
            )
        }
        // A saved route whose network is gone keeps its lane, marked missing and waiting.
        for (r in routes.distinctBy { it.iface }) {
            if (r.iface in seen) continue
            interfaces.put(
                JSONObject().put("name", r.iface).put("kind", "other").put("state", "missing").put("bindable", false)
                    .put("ipv4", JSONArray()).put("gateway", JSONObject.NULL).put("dns", JSONArray())
                    .put("limit", JSONObject.NULL).put("rates", JSONObject.NULL).put("namespace_rates", JSONObject.NULL)
                    .put("has_namespace", true).put("ssid", r.network ?: JSONObject.NULL).put("title", r.network ?: r.iface)
                    .put("waiting", r.restore).put("can_set_dns", false).put("can_set_limit", false).put("can_check_ip", false),
            )
        }
        val bindings = JSONArray()
        for (r in routes) {
            val laneUp = r.iface in seen
            val status = when {
                !laneUp -> "waiting"
                attached -> "routed"
                else -> "not_running"
            }
            bindings.put(
                JSONObject()
                    .put("iface", r.iface).put("app", r.app).put("name", r.name).put("kind", "bound").put("id", JSONObject.NULL)
                    .put("running", now - (lastSeen[r.uid] ?: -100000L) < 30000)
                    .put("pids", JSONArray()).put("log_path", JSONObject.NULL)
                    .put("status", status).put("restore", r.restore).put("network", r.network ?: JSONObject.NULL)
                    .put("running_choice", r.runningChoice).put("error", JSONObject.NULL).put("saved", true)
                    .put("uid", r.uid),
            )
        }
        return JSONObject()
            .put("interfaces", interfaces).put("bindings", bindings).put("settings", settings())
            .put("recently_removed", JSONArray(removed)).put("notices", JSONArray(notices))
            .put("daemon_connected", true).put("passwordless", false).put("vpn_available", false)
            .put("dependencies", JSONArray()).put("platform", "android")
            .put("can_stop_apps", false).put("live_move", true)
            .put("engine", JSONObject().put("needs_setup", false).put("vpn_active", attached).put("other_vpn", false))
    }

    // ---- platform calls -----------------------------------------------------------------------

    /** Tells the platform what changed: the allowed-app list and which networks to hold. */
    private fun syncPlatform() {
        val packages = synchronized(lock) { routes.map { it.app }.distinct().sorted() }
        if (packages != applied) {
            applied = packages
            platform?.applyRoutedApps(JSONArray(packages).toString())
        }
        syncHolds()
    }

    private fun syncHolds() {
        val needed = HashSet<String>()
        synchronized(lock) {
            for (r in routes) {
                val n = lane(r.iface) ?: continue
                needed.add(n.optString("transport"))
            }
        }
        for (t in needed) if (held.add(t)) platform?.holdNetwork(t, true)
        for (t in held.toList()) if (t !in needed) { held.remove(t); platform?.holdNetwork(t, false) }
    }
}
