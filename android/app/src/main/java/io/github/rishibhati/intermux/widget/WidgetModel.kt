package io.github.rishibhati.intermux.widget

import io.github.rishibhati.intermux.ui.Glyph
import io.github.rishibhati.intermux.ui.Lane
import io.github.rishibhati.intermux.ui.Route
import io.github.rishibhati.intermux.ui.Snap
import io.github.rishibhati.intermux.ui.Tone
import io.github.rishibhati.intermux.ui.Words
import org.json.JSONObject

/**
 * What the home-screen widgets show, built from one snapshot. Pure Kotlin over org.json (JVM tests
 * run it against the engine's golden snapshot), with the same words as the app (`ui/Model.kt`).
 *
 * Traffic rates are only part of the model when the user turned live rates on, so a model that
 * differs only in rates never causes a widget update otherwise.
 */

/** The board's header line. */
enum class Head { ROUTING, OFF, STARTING, CONSENT, OTHER_VPN, NO_ROUTES }

/** The button next to the header, if any. */
enum class HeadAction { TURN_ON, ALLOW, ROUTE }

/** One routed app on a lane. */
data class WApp(
    val pkg: String,
    val name: String,
    val lane: String,
    /** `routed`, `waiting`, `starting`, `failed`, `not_running`, or `vpn_off`. */
    val status: String,
    val word: String,
    val tone: Tone,
)

/** One network as the widgets show it. */
data class WLane(
    val name: String,
    /** Position in the snapshot: buttons keep this order, so they never jump after a move. */
    val index: Int,
    val title: String,
    /** "SIM 1" for "SIM 1 · Jio": the strip and the App switch buttons. */
    val short: String,
    val glyph: Glyph,
    val tone: Tone,
    /** The board row's second line ("Wi-Fi", "Not in use", "Waiting: VPN is off"). */
    val line: String,
    val lineTone: Tone,
    /** "Missing", "Unplugged", "Not in use", "Disconnected", "No usable route", or null. */
    val problem: String?,
    val reason: String?,
    val routable: Boolean,
    /** The lane across restarts: `sim:<subId>`, the Wi-Fi name, or the interface. */
    val identity: String,
    /** 1 or 2 for a SIM lane, else 0. */
    val simSlot: Int,
    val cellular: Boolean,
    val down: Double?,
    val up: Double?,
    val apps: List<WApp>,
) {
    /** The list size's badge: the problem, else "Connected". */
    val badge: String get() = problem ?: "Connected"
    val badgeTone: Tone get() = if (problem != null) Tone.AMBER else Tone.GREEN
}

enum class SimMode { NEEDS_PERMISSION, ONE_SIM, CHIPS }

data class WSim(val lane: String, val slot: Int, val title: String, val data: Boolean, val waiting: List<WApp>)

data class WSims(val mode: SimMode, val chips: List<WSim>) {
    val waiting: Int get() = chips.sumOf { it.waiting.size }
}

/** A route the user removed lately: the App switch offers its lane again. */
data class WRemoved(val app: String, val iface: String)

data class WidgetModel(
    val head: Head,
    val title: String,
    /** The 4x2 and larger header line: "8 apps · 2 waiting · Default: mist". */
    val sub: String,
    /** The 2x1 header line: "3 networks". */
    val subShort: String,
    val action: HeadAction?,
    val total: Int,
    val routed: Int,
    val waiting: Int,
    val defaultTitle: String?,
    val defaultLane: String?,
    val lanes: List<WLane>,
    val sims: WSims,
    val removed: List<WRemoved>,
    /** Rendered from the saved copy while InterMux's process was not running. */
    val lastKnown: Boolean,
    val ratesOn: Boolean,
    /** The setting "Reconnect open connections when moving an app". */
    val reconnectOnMove: Boolean = true,
) {
    fun lane(name: String): WLane? = lanes.firstOrNull { it.name == name }

    /** The app's route, on whichever lane it is. */
    fun app(pkg: String): WApp? = lanes.firstNotNullOfOrNull { l -> l.apps.firstOrNull { it.pkg == pkg } }

    /** Down and up over all lanes (the 2x1 line with live rates). */
    fun totalRates(): Pair<Double, Double>? {
        if (!ratesOn || lanes.none { it.down != null || it.up != null }) return null
        return lanes.sumOf { it.down ?: 0.0 } to lanes.sumOf { it.up ?: 0.0 }
    }

    /** True while the VPN is not carrying routes although routes want it. */
    val vpnBlocked: Boolean get() = head == Head.OFF || head == Head.CONSENT || head == Head.OTHER_VPN

    companion object {
        /**
         * @param lastKnown the snapshot is the saved copy and InterMux's process was not running:
         *   the VPN cannot be up then (it lives in that process).
         * @param consentMissing the live VPN consent state when known (it survives the process).
         * @param rememberedDefault the last network Android called the default before the VPN.
         */
        fun build(
            json: JSONObject,
            lastKnown: Boolean = false,
            consentMissing: Boolean? = null,
            ratesOn: Boolean = false,
            rememberedDefault: String? = null,
        ): WidgetModel {
            val snap = Snap.parse(json)
            val raw = HashMap<String, JSONObject>()
            json.optJSONArray("interfaces")?.let { a ->
                for (i in 0 until a.length()) a.optJSONObject(i)?.let { raw[it.optString("name")] = it }
            }
            val active = snap.activeRoutes()
            val consent = consentMissing ?: snap.engine.needsSetup
            val vpnOn = !lastKnown && snap.engine.vpnActive
            val starting = !lastKnown && snap.engine.vpnStarting
            val head = when {
                active.isEmpty() -> Head.NO_ROUTES
                consent -> Head.CONSENT
                !vpnOn && !lastKnown && snap.engine.otherVpn -> Head.OTHER_VPN
                starting && !vpnOn -> Head.STARTING
                !vpnOn -> Head.OFF
                else -> Head.ROUTING
            }
            val blocked = head == Head.OFF || head == Head.CONSENT || head == Head.OTHER_VPN
            val showRates = ratesOn && head == Head.ROUTING

            fun app(r: Route, lane: Lane?): WApp {
                val status = Words.routeStatus(r)
                val title = lane?.let(::laneTitle) ?: r.iface
                val laneOk = lane != null && problem(lane) == null
                return when {
                    blocked && laneOk && (status == "routed" || status == "waiting") ->
                        WApp(r.app, r.name, r.iface, "vpn_off", "Waiting: VPN is off", Tone.AMBER)
                    head == Head.STARTING && (status == "routed" || status == "waiting") && laneOk ->
                        WApp(r.app, r.name, r.iface, "starting", "Starting…", Tone.FAINT)
                    else -> WApp(r.app, r.name, r.iface, status, Words.status(r, title), Words.statusTone(r, lane))
                }
            }

            val wlanes = snap.lanes.mapIndexed { index, l ->
                val apps = snap.routesOn(l.name).map { app(it, l) }
                val problem = problem(l)
                val extra = raw[l.name]
                val subId = extra?.takeIf { it.has("sub_id") && !it.isNull("sub_id") }?.optInt("sub_id")
                val waitingVpn = blocked && apps.any { it.status == "vpn_off" }
                WLane(
                    name = l.name,
                    index = index,
                    title = laneTitle(l),
                    short = laneTitle(l).substringBefore(" · "),
                    glyph = Words.glyph(l),
                    tone = Words.routeTone(l),
                    line = problem ?: if (waitingVpn) "Waiting: VPN is off" else kindWord(l),
                    lineTone = if (problem != null || waitingVpn) Tone.AMBER else Tone.MUTED,
                    problem = problem,
                    reason = l.reason,
                    routable = l.routable,
                    identity = identity(l, subId, extra?.takeIf { it.has("carrier") && !it.isNull("carrier") }?.optString("carrier")),
                    simSlot = extra?.optInt("sim_slot", 0) ?: 0,
                    cellular = l.cellular,
                    down = if (showRates) l.rates?.down else null,
                    up = if (showRates) l.rates?.up else null,
                    apps = apps,
                )
            }
            // Lanes with apps first (most apps first), then routable lanes without apps. A lane that
            // is gone or not in use stays only while a route waits for it.
            val shown = wlanes.filter { it.apps.isNotEmpty() }.sortedByDescending { it.apps.size } +
                wlanes.filter { it.apps.isEmpty() && it.routable }

            val routed = if (head == Head.ROUTING) active.count { Words.routeStatus(it) == "routed" } else 0
            val waiting = active.size - routed
            val defaultLane = snap.defaultLane(rememberedDefault)
            val defaultTitle = defaultLane?.let(::laneTitle)
            val networks = shown.count { it.apps.isNotEmpty() }
            val (title, sub, subShort, action) = header(head, active.size, routed, waiting, networks, defaultTitle)
            val known = if (lastKnown) "Last known · " else ""

            val simLanes = wlanes.filter { it.cellular && it.simSlot > 0 }.sortedBy { it.simSlot }
            val sims = WSims(
                mode = when {
                    snap.simDetails == "needs_permission" -> SimMode.NEEDS_PERMISSION
                    simLanes.size < 2 -> SimMode.ONE_SIM
                    else -> SimMode.CHIPS
                },
                chips = simLanes.map { l ->
                    val lane = snap.lane(l.name)
                    WSim(l.name, l.simSlot, l.title, lane?.up == true, if (lane?.unavailable == true) l.apps else emptyList())
                },
            )
            return WidgetModel(
                reconnectOnMove = snap.reconnectOnMove,
                head = head,
                title = title,
                sub = known + sub,
                subShort = if (lastKnown) "Last known" else subShort,
                action = action,
                total = active.size,
                routed = routed,
                waiting = waiting,
                defaultTitle = defaultTitle,
                defaultLane = defaultLane?.name,
                lanes = shown,
                sims = sims,
                removed = snap.removed.map { WRemoved(it.app, it.iface) },
                lastKnown = lastKnown,
                ratesOn = showRates,
            )
        }

        private data class Header(val title: String, val sub: String, val subShort: String, val action: HeadAction?)

        private fun header(head: Head, total: Int, routed: Int, waiting: Int, networks: Int, default: String?): Header {
            fun apps(n: Int) = if (n == 1) "1 app" else "$n apps"
            return when (head) {
                Head.NO_ROUTES -> Header("No apps routed", "Pick an app and a network", "Pick an app and a network", HeadAction.ROUTE)
                Head.CONSENT -> Header("Needs your permission", "Allow InterMux's VPN once", "Allow the VPN once", HeadAction.ALLOW)
                Head.OTHER_VPN -> Header("Another VPN is on", "InterMux cannot start", "InterMux cannot start", null)
                Head.STARTING -> Header("Starting…", apps(total), apps(total), null)
                Head.OFF -> Header("VPN is off", "${apps(total)} waiting", "${apps(total)} waiting", HeadAction.TURN_ON)
                Head.ROUTING -> {
                    val parts = ArrayList<String>()
                    if (total != routed) parts.add(apps(total))
                    if (waiting > 0) parts.add("$waiting waiting")
                    default?.let { parts.add("Default: $it") }
                    val nets = if (networks == 1) "1 network" else "$networks networks"
                    Header(
                        "Routing ${apps(routed)}",
                        parts.joinToString(" · ").ifEmpty { nets },
                        if (waiting > 0) "$waiting waiting · $nets" else nets,
                        null,
                    )
                }
            }
        }

        /** What a lane is called on a widget: its name, or its kind when the name is the interface. */
        fun laneTitle(l: Lane): String = if (l.title == l.name) Words.kind(l) else l.title

        /** Why a lane cannot carry traffic now, in the app's words. */
        fun problem(l: Lane): String? = when {
            l.state == "missing" -> if (l.kind == "ethernet" || l.kind == "usb") "Unplugged" else "Missing"
            l.state == "down" -> "Disconnected"
            l.unavailable -> "Not in use"
            !l.bindable -> "No usable route"
            else -> null
        }

        private fun kindWord(l: Lane): String = when (l.kind) {
            "wifi" -> "Wi-Fi"
            "mobile" -> "Mobile data"
            "ethernet" -> "Plugged in"
            else -> Words.kind(l)
        }

        /** The engine's lane identity (SIM, else carrier, for mobile data; SSID for Wi-Fi), else the interface. */
        private fun identity(l: Lane, subId: Int?, carrier: String?): String = when {
            l.cellular && subId != null -> "sim:$subId"
            l.cellular && !carrier.isNullOrEmpty() -> carrier
            l.kind == "wifi" && !l.ssid.isNullOrEmpty() -> l.ssid
            else -> l.name
        }
    }
}

/** The App switch for one app: its route now and the lane buttons that fit. */
data class SwitchView(val pkg: String, val name: String, val current: WApp?, val buttons: List<WLane>)

object SwitchModel {
    /**
     * Up to [n] lane buttons for [pkg]: its lane now, then lanes it used before ([history], newest
     * first, plus Recently removed), then the other routable lanes. Shown in snapshot order, so a
     * button never changes place after a move.
     */
    fun view(model: WidgetModel, pkg: String, name: String, history: List<String>, n: Int): SwitchView {
        val current = model.app(pkg)
        val candidates = model.lanes.filter { it.routable || it.name == current?.lane }
        val used = history + model.removed.filter { it.app == pkg }.map { it.iface }
        val ordered = LinkedHashSet<WLane>()
        current?.let { c -> candidates.firstOrNull { it.name == c.lane }?.let(ordered::add) }
        for (h in used) candidates.firstOrNull { it.name == h }?.let(ordered::add)
        candidates.sortedBy { it.index }.forEach(ordered::add)
        val picked = ordered.take(n.coerceAtLeast(0)).sortedBy { it.index }
        return SwitchView(pkg, current?.name ?: name, current, picked)
    }

    /**
     * The op a lane button runs: `move_app` from the lane now, `batch` with an `adopt` item (routes
     * without starting the app) when there is no route yet, `remove_route` for Default (`to` empty).
     * Null when there is nothing to do.
     */
    fun op(model: WidgetModel, pkg: String, name: String, to: String): Pair<String, JSONObject>? {
        val current = model.app(pkg)
        return when {
            to.isEmpty() -> current?.let { "remove_route" to JSONObject().put("iface", it.lane).put("app", pkg) }
            current == null -> "batch" to JSONObject().put(
                "ops",
                org.json.JSONArray().put(JSONObject().put("op", "adopt").put("iface", to).put("app", pkg).put("name", name)),
            )
            current.lane == to -> null
            else -> "move_app" to JSONObject().put("iface", current.lane).put("app", pkg).put("to", to).put("running_policy", "adopt")
        }
    }

    /** The word under a lane button: the selected lane's state, or why a lane would make it wait. */
    fun buttonWord(model: WidgetModel, lane: WLane, selected: Boolean): String? = when {
        lane.problem != null -> lane.problem
        selected && model.vpnBlocked -> "VPN is off"
        selected && model.head == Head.STARTING -> "Starting…"
        else -> null
    }
}
