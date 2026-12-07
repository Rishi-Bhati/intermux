package io.github.rishibhati.intermux.ui

import android.view.View
import io.github.rishibhati.intermux.widget.AppSwitchWidget
import io.github.rishibhati.intermux.widget.Shortcuts
import io.github.rishibhati.intermux.widget.WidgetModel
import org.json.JSONObject

/** The Details panel (desktop `interface_details` / `app_details`): a page on phones, a column on tablets. */
object DetailsView {
    fun build(a: MainActivity, sel: Selection): View? {
        val s = a.snap ?: return null
        return when (sel) {
            is Selection.Lane -> s.lane(sel.name)?.let { lane(a, s, it) }
            is Selection.App -> s.route(sel.key)?.let { app(a, s, it) }
        }
    }

    private fun card(a: MainActivity) = a.ui.panel().apply {
        val ui = a.ui
        setPadding(ui.dp(15), ui.dp(15), ui.dp(15), ui.dp(15))
        showDividers = android.widget.LinearLayout.SHOW_DIVIDER_MIDDLE
        dividerDrawable = android.graphics.drawable.GradientDrawable().apply { setSize(0, ui.dp(13)); setColor(0) }
    }

    private fun lane(a: MainActivity, s: Snap, lane: Lane): View {
        val ui = a.ui
        val tone = Words.routeTone(lane)
        val (state, stateTone) = Words.laneState(lane)
        val idle = a.busy == null
        val c = card(a)
        c.addView(ui.row(gap = 9).apply {
            addView(ui.mark(Words.glyph(lane), tone, true))
            addView(ui.col(gap = 2).apply {
                addView(ui.copy(Words.kind(lane), 20f, 720, Tone.TEXT).apply { isAccessibilityHeading = true })
                addView(ui.mono(Words.subtitle(lane), 11f, Tone.MUTED).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END })
            }, ui.weighted())
            addView(ui.badge(state, stateTone))
        }, ui.fill())
        c.addView(ui.rule())
        val graph = Graph(a, ui, tone)
        graph.set(a.histories[lane.name]?.toList().orEmpty())
        val down = ui.mono("", 11.5f, Tone.TEXT)
        val up = ui.mono("", 11.5f, Tone.MUTED)
        val update = { snap: Snap ->
            val r = snap.lane(lane.name)?.rates
            down.text = "↓ ${Words.rate(r?.down)}"
            up.text = "↑ ${Words.rate(r?.up)}"
            graph.set(a.histories[lane.name]?.toList().orEmpty())
        }
        update(s)
        a.rateUpdaters.add(update)
        c.addView(ui.col(gap = 8).apply {
            addView(ui.row().apply {
                addView(ui.copy("Interface traffic", 13f, 680, Tone.TEXT), ui.weighted())
                addView(ui.mono("Download", 10f, tone))
            }, ui.fill())
            addView(graph, ui.fill())
            addView(ui.row(gap = 12).apply { addView(down); addView(up) })
        }, ui.fill())
        c.addView(ui.rule())
        c.addView(ui.col(gap = 8).apply {
            addView(ui.dataRow("IPv4 address", lane.ipv4.firstOrNull() ?: "—"), ui.fill())
            addView(ui.dataRow("DNS", Words.dns(lane)), ui.fill())
            addView(ui.dataRow("Speed limit", Words.limit(lane)), ui.fill())
            addView(ui.dataRow("Public IP", a.publicIps[lane.name] ?: "Unchecked"), ui.fill())
            if (lane.cellular || lane.metered) {
                addView(ui.dataRow("Data", if (lane.cellular) "Mobile data" else "Metered"), ui.fill())
            }
        }, ui.fill())
        lane.reason?.let { c.addView(ui.copy(it, 13f, 600, Tone.AMBER)) }
        if (lane.cellular && s.simDetails == "needs_permission") {
            c.addView(simNames(a))
        }
        if (lane.kind == "wifi" && lane.ssid == null) {
            // Android hides the Wi-Fi name from apps without location access.
            c.addView(ui.col(gap = 6).apply {
                addView(ui.copy("Android shows the Wi-Fi name only to apps allowed to use location.", 12f, 450, Tone.MUTED))
                addView(ui.row().apply { addView(ui.button("Allow location") { a.askLocation() }) })
            })
        }
        val actions = ui.flow()
        val name = lane.name
        if (lane.waiting) {
            actions.addView(ui.button("Restore now", enabled = idle) { a.run("restore_now", JSONObject().put("iface", name)) })
        }
        if (lane.routable) {
            actions.addView(ui.button("Add app", ButtonKind.PRIMARY, idle) { Overlays.addApp(a, name) })
        }
        actions.addView(ui.button("Check public IP", enabled = idle && lane.canCheckIp) { checkIp(a, lane) })
        actions.addView(ui.button("Edit DNS", enabled = idle && lane.canSetDns) { Overlays.dns(a, lane) })
        actions.addView(ui.button("Speed limit", enabled = idle && lane.canSetLimit) { Overlays.limit(a, lane) })
        actions.addView(ui.button("Remove all routes here", enabled = idle && s.routesOn(name).isNotEmpty()) { a.removeAll(lane) })
        c.addView(actions, ui.fill())
        return c
    }

    /** One line on why, and the button that asks for the phone permission. */
    fun simNames(a: MainActivity): View = a.ui.col(gap = 6).apply {
        addView(a.ui.copy("Android shows SIM numbers and carrier names only to apps allowed to read the phone state.", 12f, 450, Tone.MUTED))
        addView(a.ui.row().apply { addView(a.ui.button("Show SIM names") { a.askSimNames() }) })
    }

    fun checkIp(a: MainActivity, lane: Lane) {
        a.run("verify", JSONObject().put("iface", lane.name)) { result ->
            val ip = result?.optString("public_ip").orEmpty()
            if (ip.isNotEmpty()) {
                a.publicIps[lane.name] = ip
                a.say("${lane.title} public IP · $ip")
            } else {
                a.say("Could not read the public IP of ${lane.title}", problem = true)
            }
        }
    }

    /** "Add to home screen" (open through this network) and "Add switch to home screen". */
    private fun homeScreen(a: MainActivity, r: Route, lane: Lane?): View? {
        val ui = a.ui
        val canPin = lane != null && Shortcuts.pinSupported(a)
        val canSwitch = AppSwitchWidget.supported(a)
        if (!canPin && !canSwitch) return null
        return ui.flow().apply {
            if (canPin && lane != null) addView(ui.button("Add to home screen") {
                val title = WidgetModel.laneTitle(lane)
                val identity = r.network ?: lane.name
                val glyph = Words.glyph(lane)
                val tone = Words.routeTone(lane)
                // ShortcutManager calls belong off the main thread.
                Thread({
                    val ok = Shortcuts.pinOpenThrough(a.applicationContext, r.app, r.name, lane.name, title, identity, glyph, tone)
                    if (!ok) a.runOnUiThread { a.say("This home screen does not take shortcuts.", problem = true) }
                }, "intermux-pin").start()
            })
            if (canSwitch) addView(ui.button("Add switch to home screen") {
                if (!AppSwitchWidget.pin(a, r.app, r.name)) a.say("This home screen does not take widgets from apps.", problem = true)
            })
        }
    }

    private fun app(a: MainActivity, s: Snap, r: Route): View {
        val ui = a.ui
        val lane = s.lane(r.iface)
        val (badge, badgeTone) = Words.badge(r)
        val idle = a.busy == null
        val status = Words.routeStatus(r)
        val c = card(a)
        c.addView(ui.row(gap = 10).apply {
            addView(ui.appIcon(a.icon(r.app, ui.dp(33)), Tone.FOCUS, 41))
            addView(ui.copy(r.name, 18f, 700, Tone.TEXT).apply {
                maxLines = 2
                ellipsize = android.text.TextUtils.TruncateAt.END
                isAccessibilityHeading = true
            }, ui.weighted())
            addView(ui.badge(badge, badgeTone))
        }, ui.fill())
        c.addView(ui.rule())
        val down = ui.mono("", 11f, Tone.TEXT)
        val update = { snap: Snap ->
            val rt = snap.route(r.key)?.rates
            down.text = "↓ ${Words.rate(rt?.down)}   ↑ ${Words.rate(rt?.up)}"
        }
        update(s)
        a.rateUpdaters.add(update)
        c.addView(ui.col(gap = 10).apply {
            addView(ui.dataRow("Interface", lane?.let { Words.subtitle(it) } ?: r.iface), ui.fill())
            addView(ui.row(gap = 8).apply {
                addView(ui.copy("Traffic", 12f, 550, Tone.FAINT), ui.weighted())
                addView(down)
            }, ui.fill())
            addView(ui.copy(r.app, 12f, 480, Tone.MUTED))
        }, ui.fill())
        val (word, color) = RoutesView.status(a, s, r)
        if (color == ui.p.amber) {
            c.addView(ui.col(gap = 8).apply {
                addView(ui.copy(word, 13f, 600, color))
                RoutesView.fix(a, r)?.let { fix -> addView(ui.row().apply { addView(fix) }) }
            })
        }
        c.addView(ui.row().apply {
            addView(ui.button("Show interface details") { a.select(Selection.Lane(r.iface)) })
        })
        val buttons = ui.flow()
        buttons.addView(ui.button("Start", enabled = idle && status != "starting" && status != "waiting") { a.startApp(r) })
        buttons.addView(ui.button("Move…", enabled = idle && s.moveTargets(r.iface).isNotEmpty()) { Overlays.moveTo(a, r) })
        buttons.addView(ui.button("Remove route", enabled = idle) { a.removeRoute(r) })
        c.addView(buttons, ui.fill())
        homeScreen(a, r, lane)?.let { c.addView(it, ui.fill()) }
        c.addView(ui.rule())
        val key = r.key
        c.addView(ui.col(gap = 4).apply {
            addView(ui.checkbox("Restore automatically", r.restore, idle) {
                val now = a.snap?.route(key)?.restore ?: r.restore
                a.run("set_route_options", JSONObject().put("iface", r.iface).put("app", r.app).put("restore", !now), r.name) { a.render() }
            })
            addView(ui.copy("Route the app again when its network comes back.", 12f, 440, Tone.MUTED))
        }, ui.fill())
        return c
    }
}
