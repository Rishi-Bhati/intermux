package io.github.rishibhati.intermux.ui

import org.json.JSONArray
import org.json.JSONObject

/**
 * The snapshot as the screens read it, and the words the desktop window uses for it.
 * Pure Kotlin over org.json, so it runs in JVM tests against the engine's golden snapshot.
 */

/** Colour roles. [Palette] turns them into the light or dark colour. */
enum class Tone { TEXT, MUTED, FAINT, ACCENT, FOCUS, GREEN, RED, AMBER, CYAN, VIOLET, PINK }

/** The symbol in a network's square, drawn by [Glyphs]. */
enum class Glyph { WIFI, UP, BOTH, VPN, HOME }

data class Rates(val down: Double?, val up: Double?)

data class Lane(
    val name: String,
    val kind: String,
    val transport: String,
    val title: String,
    val ssid: String?,
    val state: String,
    val bindable: Boolean,
    val isDefault: Boolean,
    val metered: Boolean,
    val waiting: Boolean,
    val canSetDns: Boolean,
    val canSetLimit: Boolean,
    val canCheckIp: Boolean,
    val dns: List<String>,
    val dnsAuto: Boolean,
    val ipv4: List<String>,
    val limitDown: Double?,
    val limitUp: Double?,
    val rates: Rates?,
    /** Why the lane cannot carry traffic now (the SIM that is not the default data SIM). */
    val reason: String? = null,
) {
    val up: Boolean get() = state == "up"
    /** The other SIM: routes to it are accepted and wait until it carries mobile data. */
    val unavailable: Boolean get() = state == "unavailable"
    val routable: Boolean get() = bindable && (up || unavailable)
    val cellular: Boolean get() = transport == "cellular" || kind == "mobile"
}

data class Undo(val op: String, val args: String) {
    fun argsJson(): JSONObject = try { JSONObject(args) } catch (e: Exception) { JSONObject() }

    companion object {
        fun from(value: Any?): Undo? {
            val o = value as? JSONObject ?: return null
            val op = o.optString("op")
            if (op.isEmpty()) return null
            return Undo(op, (o.optJSONObject("args") ?: JSONObject()).toString())
        }
    }
}

data class Route(
    val iface: String,
    val app: String,
    val name: String,
    val status: String,
    val running: Boolean,
    val restore: Boolean,
    val network: String?,
    val error: String?,
    val active: Boolean,
    val liveMove: Boolean,
    val rates: Rates?,
) {
    val key: String get() = "$iface\u0000$app"
}

data class Removed(val app: String, val name: String, val iface: String, val network: String?, val removedAt: Double)

data class Notice(val id: Long, val text: String, val undo: Undo?)

data class EngineInfo(
    val installed: Boolean,
    val running: Boolean,
    val version: String?,
    val needsSetup: Boolean,
    val vpnActive: Boolean,
    val otherVpn: Boolean,
    /** Why InterMux's VPN is off while routes want it ("no_consent", "start_blocked", …), else null. */
    val vpnReason: String? = null,
    /** The engine's words for that, else null. */
    val vpnMessage: String? = null,
    /** True while the engine is asking Android to bring the VPN up. */
    val vpnStarting: Boolean = false,
) {
    /** The VPN is off although routes want it, and nothing is bringing it up right now. */
    val vpnOff: Boolean get() = vpnMessage != null && !vpnStarting
}

data class Snap(
    val lanes: List<Lane>,
    val routes: List<Route>,
    val removed: List<Removed>,
    val notices: List<Notice>,
    val settingsKnown: Boolean,
    val autoRestore: Boolean,
    val routeOnStart: Boolean,
    val reconnectOnMove: Boolean,
    val canStopApps: Boolean,
    val liveMove: Boolean,
    val platform: String,
    val engine: EngineInfo,
    /** `ok`, `needs_permission` (SIM names need the phone permission), `unsupported`, or null. */
    val simDetails: String? = null,
) {
    fun lane(name: String): Lane? = lanes.firstOrNull { it.name == name }
    fun route(key: String): Route? = routes.firstOrNull { it.key == key }
    fun routesOn(name: String): List<Route> = routes.filter { it.iface == name }
    fun defaultLane(): Lane? = lanes.firstOrNull { it.isDefault && it.up }

    /**
     * The network apps without a route use. While InterMux's VPN is up Android reports the VPN as
     * the default, so the last known default (`remembered`) stands in, then a validated Wi-Fi or
     * Ethernet network, then any connected one.
     */
    fun defaultLane(remembered: String?): Lane? =
        defaultLane()
            ?: lanes.firstOrNull { it.name == remembered && it.up }
            ?: lanes.firstOrNull { it.up && !it.cellular }
            ?: lanes.firstOrNull { it.up }

    /** What a lane is called: its `title`, else the Wi-Fi name, else the interface. */
    fun laneTitle(name: String): String = lane(name)?.title ?: name

    /** Networks an app on `from` can move to now. */
    fun moveTargets(from: String): List<Lane> = lanes.filter { it.name != from && it.routable }

    /** Routes that are in place now (the app is inside the VPN). */
    fun activeRoutes(): List<Route> = routes.filter { it.active || it.status == "routed" || it.status == "waiting" }

    companion object {
        fun parse(json: JSONObject): Snap {
            val settings = json.optJSONObject("settings")
            val engine = json.optJSONObject("engine") ?: JSONObject()
            return Snap(
                lanes = objects(json.optJSONArray("interfaces")).map(::lane),
                routes = objects(json.optJSONArray("bindings")).map(::route),
                removed = objects(json.optJSONArray("recently_removed")).map {
                    Removed(
                        app = it.optString("app"),
                        name = it.optString("name").ifEmpty { it.optString("app") },
                        iface = it.optString("iface"),
                        network = str(it, "network"),
                        removedAt = if (it.isNull("removed_at")) 0.0 else it.optDouble("removed_at", 0.0),
                    )
                },
                notices = objects(json.optJSONArray("notices")).map {
                    Notice(it.optLong("id"), it.optString("text"), Undo.from(it.opt("undo")))
                },
                settingsKnown = settings != null,
                autoRestore = settings?.optBoolean("auto_restore", true) ?: true,
                routeOnStart = settings?.optBoolean("route_on_start", false) ?: false,
                reconnectOnMove = settings?.optBoolean("reconnect_on_move", true) ?: true,
                canStopApps = json.optBoolean("can_stop_apps", false),
                liveMove = json.optBoolean("live_move", true),
                platform = json.optString("platform", "android"),
                simDetails = str(json, "sim_details"),
                engine = EngineInfo(
                    installed = engine.optBoolean("installed", true),
                    running = engine.optBoolean("running", true),
                    version = str(engine, "version"),
                    needsSetup = engine.optBoolean("needs_setup", false),
                    vpnActive = engine.optBoolean("vpn_active", false),
                    otherVpn = engine.optBoolean("other_vpn", false),
                    vpnReason = str(engine, "vpn_reason"),
                    vpnMessage = str(engine, "vpn_message"),
                    vpnStarting = engine.optBoolean("vpn_starting", false),
                ),
            )
        }

        private fun lane(o: JSONObject): Lane {
            val name = o.optString("name")
            val title = listOf(str(o, "title"), str(o, "ssid"), str(o, "carrier"))
                .firstOrNull { !it.isNullOrBlank() } ?: name
            val limit = o.optJSONObject("limit")
            return Lane(
                name = name,
                kind = o.optString("kind"),
                transport = o.optString("transport"),
                title = title,
                ssid = str(o, "ssid"),
                state = o.optString("state", "up"),
                bindable = o.optBoolean("bindable", true),
                isDefault = o.optBoolean("default", false),
                metered = o.optBoolean("metered", false),
                waiting = o.optBoolean("waiting", false),
                canSetDns = o.optBoolean("can_set_dns", o.optBoolean("has_namespace", false)),
                canSetLimit = o.optBoolean("can_set_limit", o.optBoolean("has_namespace", false)),
                canCheckIp = o.optBoolean("can_check_ip", false),
                dns = strings(o.optJSONArray("dns")),
                dnsAuto = o.optBoolean("dns_auto", false),
                ipv4 = strings(o.optJSONArray("ipv4")),
                limitDown = limit?.let { num(it, "down") },
                limitUp = limit?.let { num(it, "up") },
                rates = rates(o.optJSONObject("rates")),
                reason = str(o, "reason"),
            )
        }

        private fun route(o: JSONObject) = Route(
            iface = o.optString("iface"),
            app = o.optString("app"),
            name = o.optString("name").ifEmpty { o.optString("app") },
            status = o.optString("status"),
            running = o.optBoolean("running", false),
            restore = o.optBoolean("restore", true),
            network = str(o, "network"),
            error = str(o, "error"),
            active = o.optBoolean("active", false),
            liveMove = o.optBoolean("live_move", true),
            rates = rates(o.optJSONObject("rates")),
        )

        private fun rates(o: JSONObject?): Rates? = o?.let { Rates(num(it, "down"), num(it, "up")) }

        private fun num(o: JSONObject, key: String): Double? =
            if (!o.has(key) || o.isNull(key)) null else o.optDouble(key).takeIf { !it.isNaN() }

        private fun str(o: JSONObject, key: String): String? =
            if (!o.has(key) || o.isNull(key)) null else o.optString(key).takeIf { it.isNotEmpty() }

        private fun strings(a: JSONArray?): List<String> =
            if (a == null) emptyList() else List(a.length()) { a.optString(it) }.filter { it.isNotEmpty() }

        private fun objects(a: JSONArray?): List<JSONObject> =
            if (a == null) emptyList() else List(a.length()) { a.optJSONObject(it) }.filterNotNull()
    }
}

/** The words and colours of the desktop window (`rust/intermux-ui/src/ui`), for one snapshot. */
object Words {
    fun kind(lane: Lane): String = when (lane.kind) {
        "ethernet" -> "Ethernet"
        "wifi" -> "Wi-Fi"
        "usb" -> "USB tether"
        "vpn" -> "VPN tunnel"
        "mobile" -> "Mobile"
        "bluetooth" -> "Bluetooth"
        "virtual" -> "Virtual"
        else -> "Interface"
    }

    /** The card's second line: the network's name and, when that is not the interface, the interface. */
    fun subtitle(lane: Lane): String = if (lane.title == lane.name) lane.name else "${lane.title}  /  ${lane.name}"

    fun routeTone(lane: Lane?): Tone = when (lane?.kind) {
        "wifi" -> Tone.VIOLET
        "usb", "mobile" -> Tone.GREEN
        "vpn" -> Tone.PINK
        else -> Tone.CYAN
    }

    fun glyph(lane: Lane): Glyph = when (lane.kind) {
        "wifi" -> Glyph.WIFI
        "usb", "mobile" -> Glyph.UP
        "vpn" -> Glyph.VPN
        else -> Glyph.BOTH
    }

    fun laneState(lane: Lane): Pair<String, Tone> = when {
        lane.state == "missing" -> "Missing" to Tone.AMBER
        lane.state == "down" -> "Disconnected" to Tone.AMBER
        lane.unavailable -> "Not in use" to Tone.AMBER
        !lane.bindable -> "No usable route" to Tone.AMBER
        else -> "Connected" to Tone.GREEN
    }

    /** The route's status word on its card: "Routed", "Not running", "Waiting for mist", … */
    fun status(route: Route, laneTitle: String): String = when (routeStatus(route)) {
        "routed" -> "Routed"
        "waiting" -> "Waiting for ${route.network?.takeIf { it.isNotEmpty() && !it.startsWith("sim:") } ?: laneTitle}"
        "starting" -> "Starting…"
        "failed" -> "Failed: ${route.error?.takeIf { it.isNotEmpty() } ?: "the route could not be applied"}"
        else -> "Not running"
    }

    fun statusTone(route: Route, lane: Lane?): Tone = when (routeStatus(route)) {
        "routed" -> routeTone(lane)
        "waiting", "failed" -> Tone.AMBER
        else -> Tone.FAINT
    }

    /** The badge at the top of an app's Details. */
    fun badge(route: Route): Pair<String, Tone> = when (routeStatus(route)) {
        "routed" -> "Routed" to Tone.GREEN
        "waiting" -> "Waiting" to Tone.AMBER
        "starting" -> "Starting" to Tone.FAINT
        "failed" -> "Failed" to Tone.AMBER
        else -> "Not running" to Tone.FAINT
    }

    /** The status field, or for an old peer that sends none, whether the app runs. */
    fun routeStatus(route: Route): String = when (route.status) {
        "routed", "waiting", "starting", "failed", "not_running" -> route.status
        "" -> if (route.running) "routed" else "not_running"
        else -> "not_running"
    }

    fun rate(value: Double?): String = when {
        value == null -> "—"
        value >= 1_000_000.0 -> String.format(java.util.Locale.ROOT, "%.1f MB/s", value / 1_000_000.0)
        value >= 1_000.0 -> String.format(java.util.Locale.ROOT, "%.0f kB/s", value / 1_000.0)
        else -> String.format(java.util.Locale.ROOT, "%.0f B/s", value)
    }

    fun ago(then: Double, now: Double): String {
        val secs = (now - then).coerceAtLeast(0.0).toLong()
        return when {
            secs < 60 -> "just now"
            secs < 3600 -> "${secs / 60} min ago"
            secs < 86_400 -> "${secs / 3600} h ago"
            else -> "${secs / 86_400} days ago"
        }
    }

    /** "removed 5 min ago"; a missing time reads "removed earlier". */
    fun removed(then: Double, now: Double): String {
        if (then.isNaN() || then <= 0.0) return "removed earlier"
        val text = ago(then, now)
        return if (text == "1 days ago") "removed 1 day ago" else "removed $text"
    }

    fun dns(lane: Lane): String = if (lane.dnsAuto || lane.dns.isEmpty()) "Automatic" else lane.dns.joinToString(", ")

    fun limit(lane: Lane): String {
        if (lane.limitDown == null && lane.limitUp == null) return "Unlimited"
        fun v(x: Double?) = x?.let { if (it == Math.floor(it)) it.toLong().toString() else it.toString() } ?: "—"
        return "↓ ${v(lane.limitDown)} / ↑ ${v(lane.limitUp)} Mbit/s"
    }

    /** The VPN's state in Settings (the VPN control and About): the word, its tone, and the control's button (null = none). */
    data class VpnControl(val word: String, val tone: Tone, val button: String?)

    /** A null snapshot has not arrived yet. */
    fun vpnControl(s: Snap?): VpnControl = when {
        s == null -> VpnControl("Checking…", Tone.FAINT, null)
        s.engine.vpnActive -> VpnControl("On", Tone.GREEN, "Turn off")
        s.engine.vpnStarting -> VpnControl("Starting…", Tone.FAINT, null)
        s.activeRoutes().isEmpty() -> VpnControl("Off (no routes)", Tone.FAINT, null)
        s.engine.otherVpn -> VpnControl("Another VPN is on", Tone.AMBER, "Turn on")
        else -> VpnControl("Off", Tone.AMBER, "Turn on")
    }

    /** The line under the control; nothing before the first snapshot. */
    fun vpnHint(s: Snap?): String? {
        if (s == null) return null
        val control = vpnControl(s)
        return when (control.button) {
            "Turn off" -> "Routed apps go back to the default network. Your routes stay saved."
            "Turn on" -> "Your routes are saved and come back when it is on."
            else -> if (control.word.startsWith("Off")) "It starts by itself when you route an app." else "Android is starting it."
        }
    }

    /** "2 interfaces  /  1 routed" above the cards. */
    fun count(snap: Snap): String {
        val routed = snap.routes.count { routeStatus(it) == "routed" }
        val lanes = snap.lanes.size
        return "$lanes ${if (lanes == 1) "interface" else "interfaces"}  /  $routed routed"
    }

    /** What a move does to the app's open connections ("Reconnect open connections when moving an app"). */
    fun moveNote(name: String, reconnect: Boolean): String =
        if (reconnect) "$name reconnects on the new network."
        else "$name keeps its open connections on the old network until they close."

    /** The status line while an op runs, as on the desktop. */
    fun busy(op: String, app: String, lane: String, to: String): String = when (op) {
        "batch" -> "Routing apps…"
        "remove_route" -> "Removing the route for $app…"
        "restore_route" -> "Routing $app through $lane again…"
        "forget_route" -> "Forgetting the route for $app…"
        "start_app" -> "Starting $app through $lane…"
        "move_app" -> "Moving $app to $to…"
        "set_dns" -> "Changing DNS for $lane…"
        "set_limit" -> "Changing the speed limit for $lane…"
        "remove_namespace" -> "Removing all routes on $lane…"
        "restore_now" -> "Restoring routes on $lane…"
        "set_settings" -> "Saving settings…"
        "set_route_options" -> "Saving the options for $app…"
        "verify" -> "Checking the public IP of $lane…"
        "reconnect" -> "Re-applying saved routes…"
        "reset" -> "Resetting InterMux…"
        "save_report" -> "Collecting diagnostics…"
        "setup_engine" -> "Setting up InterMux…"
        else -> "Working…"
    }

    /** The result line after an op that offers no Undo, as on the desktop. */
    fun done(op: String, app: String, lane: String, result: JSONObject?): String = when (op) {
        "restore_route" -> "$app is routed through $lane again"
        "forget_route" -> "Forgot the route for $app"
        "start_app" -> "$app started through $lane"
        "remove_namespace" -> "Removed all routes on $lane"
        "restore_now" -> {
            val names = result?.optJSONArray("restored")?.let { a -> List(a.length()) { a.optString(it) } }.orEmpty()
            if (names.isEmpty()) "Nothing waiting on $lane could be restored yet"
            else "Restored ${names.joinToString(", ")} through $lane"
        }
        "set_dns" -> "DNS updated for $lane"
        "set_limit" -> "Speed limit updated for $lane"
        "reconnect" -> "Saved routes re-applied"
        "reset" -> "Reset finished"
        "setup_engine" -> "InterMux is set up"
        else -> "Done"
    }
}

/** Where a menu opens next to its button, in window pixels. */
data class MenuPlace(val y: Int, val height: Int) {
    companion object {
        /** Under the button when all of it fits there, else above, else the larger side, cut to fit (it scrolls). */
        fun of(anchorTop: Int, anchorBottom: Int, height: Int, top: Int, bottom: Int): MenuPlace {
            val below = bottom - anchorBottom
            val above = anchorTop - top
            return when {
                height <= below -> MenuPlace(anchorBottom, height)
                height <= above -> MenuPlace(anchorTop - height, height)
                below >= above -> MenuPlace(anchorBottom, below)
                else -> MenuPlace(top, above)
            }
        }
    }
}

/**
 * Shows each snapshot notice once (desktop rule): the first window ever treats notices already
 * there as history, and a counter that went backwards means the engine restarted it.
 */
class NoticeTracker(var last: Long, var started: Boolean) {
    /** The notices not shown yet, oldest first. Updates [last]. */
    fun take(notices: List<Notice>): List<Notice> {
        val newest = notices.maxOfOrNull { it.id } ?: return emptyList()
        if (!started) {
            started = true
            last = newest
            return emptyList()
        }
        if (newest < last) last = 0
        val fresh = notices.filter { it.id > last }.sortedBy { it.id }
        last = maxOf(last, newest)
        return fresh
    }
}

/** DNS presets of the desktop dialog, as addresses (the engine takes "auto" or a list). */
object DnsPresets {
    val list: List<Pair<String, List<String>>> = listOf(
        "Cloudflare" to listOf("1.1.1.1", "1.0.0.1"),
        "Google" to listOf("8.8.8.8", "8.8.4.4"),
        "Quad9" to listOf("9.9.9.9", "149.112.112.112"),
    )

    /** Parses the DNS field: empty = automatic, else IPv4 addresses split by commas or spaces. */
    fun parse(text: String): Result<List<String>?> {
        val parts = text.split(',', ' ', '\n', '\t').map { it.trim() }.filter { it.isNotEmpty() }
        if (parts.isEmpty()) return Result.success(null)
        val bad = parts.firstOrNull { !ipv4(it) }
        return if (bad != null) Result.failure(IllegalArgumentException("$bad is not an IPv4 address."))
        else Result.success(parts)
    }

    private fun ipv4(s: String): Boolean {
        val p = s.split('.')
        return p.size == 4 && p.all { it.isNotEmpty() && it.length <= 3 && it.all(Char::isDigit) && it.toInt() <= 255 }
    }
}

/** Parses a speed-limit field: empty = no limit, else a positive number of Mbit/s. */
fun parseLimit(text: String): Result<Double?> {
    val t = text.trim()
    if (t.isEmpty()) return Result.success(null)
    val v = t.replace(',', '.').toDoubleOrNull()
    return if (v == null || v <= 0 || v.isNaN() || v.isInfinite()) {
        Result.failure(IllegalArgumentException("Enter a speed in Mbit/s, or leave it empty for no limit."))
    } else {
        Result.success(v)
    }
}
