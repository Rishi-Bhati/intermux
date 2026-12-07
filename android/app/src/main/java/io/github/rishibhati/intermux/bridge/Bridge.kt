package io.github.rishibhati.intermux.bridge

import android.os.Handler
import android.os.Looper
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

/**
 * The UI's single entry point. Same op names and replies as the desktop bridge (`docs/ux-v3-spec.md`).
 * Ops that need the Android SDK are answered here; everything else goes to [Engine.call].
 *
 * Ops run one at a time on a background thread and the callback runs on the main thread.
 */
class Bridge(
    private val engine: Engine,
    private val host: Host,
    private val worker: Executor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "intermux-bridge").apply { isDaemon = true }
    },
    private val deliver: (Runnable) -> Unit = Handler(Looper.getMainLooper())::post,
) {
    /** Called before an op that routes an app (the user wants the VPN, even after a Stop). */
    @Volatile var beforeRouting: (() -> Unit)? = null

    /** Called after every op that can change routes (the widgets refresh). */
    @Volatile var afterChange: (() -> Unit)? = null

    /** `{"op":..,"args":{..}}` in, the reply envelope out (on the main thread). */
    fun call(requestJson: String, done: (String) -> Unit) {
        val request = try {
            JSONObject(requestJson)
        } catch (e: JSONException) {
            deliver(Runnable { done(Reply.error("invalid_request", "The request is not valid JSON.")) })
            return
        }
        call(request.optString("op"), request.optJSONObject("args") ?: JSONObject(), done)
    }

    fun call(op: String, args: JSONObject, done: (String) -> Unit) {
        if (op == "setup_engine") {
            // Needs an activity and returns when the dialog closes, so it must not hold the worker.
            deliver(Runnable { setup(done) })
            return
        }
        if (op == "request_sim_details") {
            deliver(Runnable { requestSimDetails(done) })
            return
        }
        worker.execute {
            val reply = try {
                handle(op, args)
            } catch (e: Exception) {
                Reply.error("internal", "Operation failed: ${e.message}")
            }
            deliver(Runnable { done(reply) })
        }
    }

    /** Runs an op on the calling thread (boot receiver, tile). Never `setup_engine`. */
    fun callBlocking(op: String, args: JSONObject = JSONObject()): String = synchronized(this) {
        try {
            handle(op, args)
        } catch (e: Exception) {
            Reply.error("internal", "Operation failed: ${e.message}")
        }
    }

    private fun handle(op: String, args: JSONObject): String = synchronized(this) {
        if (op in ROUTING_OPS) beforeRouting?.let { runCatching { it() } }
        val reply = route(op, args)
        if (op in CHANGE_OPS) afterChange?.let { runCatching { it() } }
        reply
    }

    private fun route(op: String, args: JSONObject): String {
        return when (op) {
            "apps" -> Reply.ok(host.apps())
            "resolve_app" -> resolveApp(args)
            "running_apps" -> Reply.ok(JSONArray())
            "passwordless" -> Reply.ok(false)
            "vpn_list" -> Reply.ok(JSONArray())
            "vpn_connect", "vpn_disconnect", "vpn_import" ->
                Reply.error("unsupported", "VPN control is not available on Android yet.")
            "save_report" -> saveReport()
            "open_report" -> openReport(null)
            "open_report_folder" -> openReport(args.optString("path").ifEmpty { null })
            "open_log" -> openLog()
            "snapshot" -> snapshot()
            "batch" -> batch(args)
            "start_app", "restore_route" -> startLike(op, args)
            "restore_now" -> forwardChecked(op, args)
            else -> forward(op, withUid(args))
        }
    }

    // ---- answered here -------------------------------------------------------------------

    private fun resolveApp(args: JSONObject): String {
        val pkg = args.optString("path").ifEmpty { args.optString("package").ifEmpty { args.optString("app") } }
        val app = host.resolveApp(pkg) ?: return Reply.error("not_found", "This app is not installed or has no launcher entry.")
        return Reply.ok(app)
    }

    private fun setup(done: (String) -> Unit) {
        if (!host.needsSetup()) {
            done(Reply.ok(JSONObject().put("installed", true)))
            return
        }
        val shown = host.requestSetup { granted ->
            done(
                if (granted) Reply.ok(JSONObject().put("installed", true))
                else Reply.error("cancelled", "Setup was cancelled."),
            )
        }
        if (!shown) done(Reply.error("setup_failed", "Open InterMux to allow the VPN permission."))
    }

    /** Asks for the phone permission once the UI wants the SIM lanes; never at start. */
    private fun requestSimDetails(done: (String) -> Unit) {
        if (host.simDetails() == "ok") {
            done(Reply.ok(JSONObject().put("sim_details", "ok")))
            return
        }
        if (host.simDetails() == "unsupported") {
            done(Reply.error("unsupported", "This device has no SIM support."))
            return
        }
        val shown = host.requestSimDetails { granted ->
            done(
                if (granted) Reply.ok(JSONObject().put("sim_details", host.simDetails()))
                else Reply.error("denied", "Without the phone permission InterMux shows one Mobile data lane."),
            )
        }
        if (!shown) done(Reply.error("setup_failed", "Open InterMux to allow the phone permission."))
    }

    private fun saveReport(): String {
        val snapshot = engine.call(request("snapshot", JSONObject()))
        return try {
            Reply.ok(JSONObject().put("path", host.saveReport(snapshot)))
        } catch (e: Exception) {
            Reply.error("report_failed", "Could not save the report: ${e.message}")
        }
    }

    private fun openReport(path: String?): String =
        if (host.shareReport(path)) Reply.ok()
        else Reply.error("not_found", "No report has been saved yet.")

    private fun openLog(): String =
        if (host.shareLog()) Reply.ok() else Reply.error("not_found", "No log file has been written yet.")

    // ---- forwarded, with Android additions -----------------------------------------------

    /** The engine's snapshot plus what only Kotlin knows (VPN consent, VPN state). */
    private fun snapshot(): String {
        val reply = forward("snapshot", JSONObject())
        val parsed = parse(reply) ?: return reply
        if (!parsed.optBoolean("ok")) return reply
        val snap = parsed.optJSONObject("result") ?: return reply
        val state = snap.optJSONObject("engine") ?: JSONObject().also { snap.put("engine", it) }
        state.put("needs_setup", host.needsSetup())
        state.put("vpn_active", host.vpnActive())
        state.put("other_vpn", host.otherVpn())
        if (!host.vpnActive()) routesOff(snap, state)
        snap.put("sim_details", host.simDetails())
        defaults(snap)
        return parsed.toString()
    }

    /**
     * The VPN is not up, so no route is carrying its app's traffic: a route is never "routed" then.
     * The engine already says so itself; this is the guarantee when its picture is a moment behind.
     */
    private fun routesOff(snap: JSONObject, engineState: JSONObject) {
        val rows = snap.optJSONArray("bindings") ?: return
        val message = engineState.optString("vpn_message").ifEmpty { VPN_OFF_MESSAGE }
        val starting = engineState.optBoolean("vpn_starting")
        for (i in 0 until rows.length()) {
            val row = rows.optJSONObject(i) ?: continue
            if (row.optString("status") != "routed") continue
            row.put("status", "waiting").put("running", false)
            if (!starting && row.isNull("error")) row.put("error", message)
        }
    }

    private fun defaults(snap: JSONObject) {
        if (!snap.has("platform")) snap.put("platform", "android")
        if (!snap.has("can_stop_apps")) snap.put("can_stop_apps", false)
        if (!snap.has("live_move")) snap.put("live_move", true)
        if (!snap.has("vpn_available")) snap.put("vpn_available", false)
        if (!snap.has("passwordless")) snap.put("passwordless", false)
    }

    private fun setupNeeded(): String? =
        if (host.needsSetup()) Reply.error(Reply.ENGINE_MISSING, "InterMux needs your permission to route apps. Allow it once.") else null

    private fun forwardChecked(op: String, args: JSONObject): String =
        setupNeeded() ?: forward(op, withUid(args))

    /** `batch`: register the routes, then launch each app whose result says `"launch": true`. */
    private fun batch(args: JSONObject): String {
        setupNeeded()?.let { return it }
        val ops = args.optJSONArray("ops") ?: JSONArray()
        for (i in 0 until ops.length()) ops.optJSONObject(i)?.let { withUid(it) }
        val reply = forward("batch", args)
        val results = parse(reply)?.takeIf { it.optBoolean("ok") }?.optJSONArray("result") ?: return reply
        for (i in 0 until ops.length()) {
            val item = ops.optJSONObject(i) ?: continue
            val row = results.optJSONObject(i) ?: continue
            if (row.optBoolean("ok") && row.optJSONObject("data")?.optBoolean("launch") == true) {
                host.launch(item.optString("app"))
            }
        }
        return reply
    }

    /** `start_app` and `restore_route`: register the route, then start the app when the reply says to. */
    private fun startLike(op: String, args: JSONObject): String {
        setupNeeded()?.let { return it }
        val reply = forward(op, withUid(args))
        val parsed = parse(reply)
        if (parsed?.optBoolean("ok") == true && parsed.optJSONObject("result")?.optBoolean("launch") == true) {
            host.launch(args.optString("app"))
        }
        return reply
    }

    /** Route ops carry the app's UID next to its package name. */
    private fun withUid(args: JSONObject): JSONObject {
        val app = args.optString("app")
        if (app.isNotEmpty() && !args.has("uid")) {
            val uid = host.uid(app)
            if (uid >= 0) args.put("uid", uid)
        }
        return args
    }

    private fun forward(op: String, args: JSONObject): String = engine.call(request(op, args))

    private fun request(op: String, args: JSONObject) = JSONObject().put("op", op).put("args", args).toString()

    private fun parse(reply: String): JSONObject? = try {
        JSONObject(reply)
    } catch (e: JSONException) {
        null
    }

    companion object {
        /** What a route says while the VPN is down (the engine uses the same words). */
        const val VPN_OFF_MESSAGE = "InterMux's VPN is off. Open InterMux to turn it back on."

        /** Ops that put an app inside the VPN. */
        val ROUTING_OPS: Set<String> = setOf("batch", "move_app", "restore_route", "start_app", "restore_now", "reconnect")

        /** Ops after which the routes may differ. */
        val CHANGE_OPS: Set<String> = setOf(
            "batch", "move_app", "remove_route", "restore_route", "forget_route", "start_app", "restore_now",
            "reset", "set_route_options", "remove_namespace", "reconnect", "set_settings",
        )

        /** Ops answered in Kotlin. Everything else is forwarded to the engine. */
        val KOTLIN_OPS: Set<String> = setOf(
            "apps", "resolve_app", "running_apps", "passwordless",
            "vpn_list", "vpn_connect", "vpn_disconnect", "vpn_import",
            "save_report", "open_report", "open_report_folder", "open_log",
            "setup_engine", "request_sim_details",
        )

        /** Ops the contract names as forwarded (the engine may add more; unknown ops forward too). */
        val FORWARDED_OPS: Set<String> = setOf(
            "snapshot", "batch", "move_app", "remove_route", "restore_route", "forget_route", "start_app",
            "set_settings", "set_route_options", "restore_now", "verify", "set_dns", "set_limit",
            "remove_namespace", "reconnect", "teardown_idle", "reset", "stop_app", "kill_app", "restart_app",
        )
    }
}
