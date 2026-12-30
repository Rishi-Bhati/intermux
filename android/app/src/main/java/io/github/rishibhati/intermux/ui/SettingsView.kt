package io.github.rishibhati.intermux.ui

import android.content.Intent
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.LinearLayout
import io.github.rishibhati.intermux.BuildInfo
import io.github.rishibhati.intermux.bridge.Reports
import io.github.rishibhati.intermux.widget.BoardWidget
import io.github.rishibhati.intermux.widget.WidgetPrefs
import io.github.rishibhati.intermux.widget.WidgetRates
import org.json.JSONObject

/**
 * The Settings page (desktop `settings.rs`): Saved routes, Recently removed, Networks (DNS and speed
 * limit per network), Always-on VPN, Appearance, Newsletter, Recovery, Widgets, Diagnostics, Updates,
 * About. Two columns on tablets.
 */
object SettingsView {
    const val SUBTITLE = "Manage routes, the newsletter, updates, and diagnostics."

    private val MAIN_SECTIONS = listOf("saved_routes", "recently_removed", "networks", "recovery")
    private val SIDE_SECTIONS = listOf(
        "vpn_control", "always_on", "appearance", "newsletter",
        "widgets", "diagnostics", "updates", "about",
    )

    /** Section order used by [build] so JVM unit tests verify actual placement without Android views. */
    fun sectionOrder(wide: Boolean): List<String> = if (wide) {
        MAIN_SECTIONS + SIDE_SECTIONS
    } else {
        SIDE_SECTIONS.take(1) + MAIN_SECTIONS.take(3) + SIDE_SECTIONS.drop(1).take(3) +
            MAIN_SECTIONS.drop(3) + SIDE_SECTIONS.drop(4)
    }

    fun build(a: MainActivity): View {
        val ui = a.ui
        val s = a.snap
        val enabled = s != null && a.busy == null
        val page = ui.col(gap = 19)
        if (s == null) {
            page.addView(ui.panel().apply {
                setPadding(ui.dp(18), ui.dp(18), ui.dp(18), ui.dp(18))
                addView(ui.copy("Waiting for the InterMux service", 16f, 650, Tone.TEXT))
                addView(ui.copy("These settings become available as soon as it answers.", 13f, 450, Tone.MUTED).apply { setPadding(0, ui.dp(6), 0, 0) })
            }, ui.fill())
        }
        fun render(key: String): View = when (key) {
            "saved_routes" -> savedRoutes(a, s, enabled)
            "recently_removed" -> recentlyRemoved(a, s, enabled)
            "networks" -> networks(a, s, enabled)
            "recovery" -> recovery(a, enabled)
            "vpn_control" -> vpnControl(a, s, enabled)
            "always_on" -> alwaysOn(a)
            "appearance" -> appearance(a)
            "newsletter" -> newsletter(a)
            "widgets" -> widgets(a)
            "diagnostics" -> diagnostics(a, enabled)
            "updates" -> section(a, "Updates", null, rows(a, UpdatesView.rows(a)))
            "about" -> about(a, s)
            else -> error("Unknown settings section: $key")
        }
        if (!a.wide) {
            sectionOrder(wide = false).forEach { page.addView(render(it), ui.fill()) }
            return page
        }
        page.addView(ui.row().apply {
            gravity = Gravity.TOP
            addView(ui.col(gap = 19).apply { MAIN_SECTIONS.forEach { addView(render(it), ui.fill()) } }, ui.weighted())
            addView(ui.col(gap = 19).apply { SIDE_SECTIONS.forEach { addView(render(it), ui.fill()) } },
                LinearLayout.LayoutParams(ui.dp(304), ViewGroup.LayoutParams.WRAP_CONTENT).apply { leftMargin = ui.dp(19) })
        }, ui.fill())
        return page
    }

    private fun section(a: MainActivity, title: String, meta: String?, card: View): View = a.ui.col(gap = 11).apply {
        addView(a.ui.sectionHead(title, meta), a.ui.fill())
        addView(card, a.ui.fill())
    }

    /** Panel rows separated by rules. */
    private fun rows(a: MainActivity, items: List<View>): View = a.ui.panel().apply {
        items.forEachIndexed { i, v ->
            if (i > 0) addView(a.ui.rule())
            addView(v, a.ui.fill())
        }
    }

    private fun padded(a: MainActivity): LinearLayout = a.ui.panel().apply {
        val ui = a.ui
        setPadding(ui.dp(15), ui.dp(15), ui.dp(15), ui.dp(15))
        showDividers = LinearLayout.SHOW_DIVIDER_MIDDLE
        dividerDrawable = android.graphics.drawable.GradientDrawable().apply { setSize(0, ui.dp(12)); setColor(0) }
    }

    private fun savedRoutes(a: MainActivity, s: Snap?, enabled: Boolean): View {
        val ui = a.ui
        val known = s != null
        val auto = s?.autoRestore ?: false
        val onStart = s?.routeOnStart ?: false
        val reconnect = s?.reconnectOnMove ?: false
        val items = listOf(
            ui.switchRow(
                "Restore routes automatically when their network comes back",
                "While a network is away its apps are paused, never sent through another one.",
                known && auto, enabled,
            ) { a.run("set_settings", JSONObject().put("auto_restore", !auto)) { a.refreshNow() } },
            ui.switchRow(
                "Route saved apps when they start, even if started outside InterMux",
                "Applies to saved routes that restore automatically.",
                known && onStart, enabled,
            ) { a.run("set_settings", JSONObject().put("route_on_start", !onStart)) { a.refreshNow() } },
            ui.switchRow(
                "Reconnect open connections when moving an app",
                "Open connections end and the app reconnects on its new network. Turn off to keep downloads and SSH sessions going on the old network until they close.",
                known && reconnect, enabled,
            ) { a.run("set_settings", JSONObject().put("reconnect_on_move", !reconnect)) { a.refreshNow() } },
        )
        val saved = s?.routes?.count { it.restore }
        return section(a, "Saved routes", saved?.let { "$it saved" }, rows(a, items))
    }

    private fun recentlyRemoved(a: MainActivity, s: Snap?, enabled: Boolean): View {
        val ui = a.ui
        val removed = s?.removed.orEmpty()
        val now = System.currentTimeMillis() / 1000.0
        val items: List<View> = when {
            s == null -> listOf(ui.quietRow("Loading…"))
            removed.isEmpty() -> listOf(ui.quietRow("Nothing removed lately. Routes you remove stay here for a while, so you can bring them back."))
            else -> removed.reversed().map { item ->
                val lane = s.lane(item.iface)
                val network = item.network ?: s.laneTitle(item.iface)
                val tone = Words.routeTone(lane)
                val whenText = Words.removed(item.removedAt, now)
                val args = JSONObject().put("iface", item.iface).put("app", item.app)
                ui.row(gap = 10).apply {
                    setPadding(ui.dp(14), ui.dp(8), ui.dp(8), ui.dp(8))
                    minimumHeight = ui.dp(50)
                    addView(ui.appIcon(a.icon(item.app, ui.dp(21)), tone, 26))
                    addView(ui.col(gap = 2).apply {
                        addView(ui.copy(item.name, 14f, 630, Tone.TEXT).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END })
                        addView(ui.row(gap = 8).apply {
                            addView(ui.mono(network, 11f, Tone.MUTED).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END })
                            addView(ui.copy(whenText, 11.5f, 500, Tone.FAINT).apply { maxLines = 1 })
                        })
                    }, ui.weighted())
                    addView(ui.button("Restore", enabled = enabled) {
                        a.withSetup { a.run("restore_route", JSONObject(args.toString()), item.name) }
                    })
                    addView(ui.button("Forget", enabled = enabled) { a.run("forget_route", JSONObject(args.toString()), item.name) })
                    contentDescription = "${item.name}, through $network, $whenText"
                }
            }
        }
        return section(a, "Recently removed", removed.takeIf { it.isNotEmpty() }?.let { "${it.size} removed" }, rows(a, items))
    }

    /** DNS and speed limit per network, and Check public IP, where Android allows them. */
    private fun networks(a: MainActivity, s: Snap?, enabled: Boolean): View {
        val ui = a.ui
        val lanes = s?.lanes.orEmpty()
        val items: List<View> = if (lanes.isEmpty()) listOf(ui.quietRow(if (s == null) "Loading…" else "No networks yet.")) else lanes.map { lane ->
            ui.col(gap = 4).apply {
                setPadding(ui.dp(14), ui.dp(10), ui.dp(14), ui.dp(4))
                addView(ui.row(gap = 9).apply {
                    addView(ui.mark(Words.glyph(lane), Words.routeTone(lane), false))
                    addView(ui.col(gap = 2).apply {
                        addView(ui.copy(Words.kind(lane), 14f, 630, Tone.TEXT))
                        addView(ui.mono(Words.subtitle(lane), 11f, Tone.MUTED).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END })
                    }, ui.weighted())
                }, ui.fill())
                addView(ui.dataRow("DNS", Words.dns(lane)), ui.fill())
                addView(ui.dataRow("Speed limit", Words.limit(lane)), ui.fill())
                a.publicIps[lane.name]?.let { addView(ui.dataRow("Public IP", it), ui.fill()) }
                addView(ui.flow().apply {
                    if (lane.canSetDns) addView(ui.button("DNS…", enabled = enabled) { Overlays.dns(a, lane) })
                    if (lane.canSetLimit) addView(ui.button("Limit…", enabled = enabled) { Overlays.limit(a, lane) })
                    addView(ui.button("Check public IP", enabled = enabled && lane.canCheckIp) { DetailsView.checkIp(a, lane) })
                }, ui.fill())
            }
        }
        val all = if (s?.simDetails == "needs_permission" && lanes.any { it.cellular }) {
            items + DetailsView.simNames(a).apply { setPadding(a.ui.dp(14), a.ui.dp(10), a.ui.dp(14), a.ui.dp(4)) }
        } else {
            items
        }
        return section(a, "Networks", null, rows(a, all))
    }

    /** Android's Always-on VPN with "Block connections without VPN" cuts off every app without a route. */
    private fun alwaysOn(a: MainActivity): View {
        val ui = a.ui
        val (word, tone) = when {
            a.lockdown() -> "Blocks without VPN" to Tone.AMBER
            a.alwaysOn() -> "On" to Tone.GREEN
            else -> "Off" to Tone.FAINT
        }
        val card = padded(a).apply {
            addView(ui.row(gap = 9).apply {
                addView(ui.copy("InterMux as Always-on VPN", 14f, 630, Tone.TEXT), ui.weighted())
                addView(ui.badge(word, tone))
            }, ui.fill())
            addView(ui.copy(
                if (a.lockdown()) {
                    "\"Block connections without VPN\" is on, so Android gives a connection to the apps you route and to no other app. Without any routes the whole phone is cut off. Turn it off in the VPN settings if your other apps need the internet."
                } else {
                    "Turn on Always-on VPN for InterMux if you want Android to restart its VPN reliably after a phone restart. Leave \"Block connections without VPN\" off: with it on, every app that you have not routed has no connection at all, and without any routes the whole phone is cut off."
                },
                12.5f, 450, Tone.MUTED,
            ))
            addView(ui.row().apply {
                addView(ui.button("VPN settings") { a.startActivity(Intent(android.provider.Settings.ACTION_VPN_SETTINGS)) })
            })
        }
        return section(a, "Always-on VPN", null, card)
    }

    /**
     * InterMux's VPN, on or off, from inside the app. Turn off is the notification's Stop (saved routes
     * stay saved, nothing restarts it by itself); Turn on asks Android for consent first when needed.
     */
    private fun vpnControl(a: MainActivity, s: Snap?, enabled: Boolean): View {
        val ui = a.ui
        val control = s?.let { Words.vpnControl(it) } ?: Words.VpnControl("Checking…", Tone.FAINT, null)
        val hint = when (control.button) {
            "Turn off" -> "Routed apps go back to the default network. Your routes stay saved."
            "Turn on" -> "Your routes are saved and come back when it is on."
            else -> if (control.word.startsWith("Off")) "It starts by itself when you route an app." else "Android is starting it."
        }
        val button = control.button?.let { label ->
            ui.button(label, if (label == "Turn on") ButtonKind.PRIMARY else ButtonKind.QUIET, enabled) {
                if (label == "Turn off") {
                    a.core.vpn.stopFromUser()
                    a.say("InterMux's VPN is off. Your routes are saved.")
                    a.refreshNow()
                } else {
                    a.turnOnVpn()
                }
            }
        }
        val card = padded(a).apply {
            addView(ui.row(gap = 9).apply {
                addView(ui.copy("InterMux VPN", 14f, 630, Tone.TEXT), ui.weighted())
                addView(ui.badge(control.word, control.tone))
            }, ui.fill())
            addView(ui.copy(hint, 12.5f, 450, Tone.MUTED))
            if (button != null) addView(ui.row().apply { addView(button) })
        }
        return section(a, "VPN", null, card)
    }

    /** Home-screen widgets: the App switch prompt and live rates on the board. Its own block. */
    private fun widgets(a: MainActivity): View {
        val ui = a.ui
        val ask = WidgetPrefs.askBeforeMove(a)
        val rates = WidgetPrefs.liveRates(a)
        val items = listOf(
            ui.switchRow(
                "Ask before moving from widgets",
                "The App switch asks first, for example \"Move Video to SIM 2?\".",
                ask, true,
            ) {
                WidgetPrefs.setAskBeforeMove(a, !ask)
                a.core.widgets.refreshNow()
                a.render()
            },
            ui.switchRow(
                "Show speeds on the board",
                "Only while the screen is on and the VPN is up. Updates every 5 seconds.",
                rates, true,
            ) {
                WidgetPrefs.setLiveRates(a, !rates)
                a.core.widgets.refreshNow()
                WidgetRates.sync(a)
                a.render()
            },
        )
        val all = if (BoardWidget.supported(a)) {
            items + ui.settingRow("Network board", "Which network each routed app uses, on your home screen.", true,
                ui.button("Add to home screen") {
                    if (!BoardWidget.pin(a)) a.say("This home screen does not take widgets from apps.", problem = true)
                })
        } else items
        return section(a, "Home-screen widgets", null, rows(a, all))
    }

    private fun recovery(a: MainActivity, enabled: Boolean): View {
        val ui = a.ui
        val items = listOf(
            ui.settingRow("Re-apply saved routes", "Puts every saved route back in place after a problem.", enabled,
                ui.button("Re-apply", enabled = enabled) { a.run("reconnect", JSONObject()) }),
            ui.settingRow("Reset everything", "Removes every InterMux route, DNS and speed setting.", enabled,
                ui.button("Reset…", ButtonKind.DANGER, enabled) {
                    Overlays.confirm(a, "Reset everything?",
                        "This removes every InterMux route, DNS and speed setting. Apps keep working on the default network.",
                        "Reset everything", danger = true) { a.run("reset", JSONObject()) }
                }),
        )
        return section(a, "Recovery", null, rows(a, items))
    }

    private fun diagnostics(a: MainActivity, enabled: Boolean): View {
        val ui = a.ui
        val card = padded(a).apply {
            addView(ui.copy("Save a local report with logs and system details. You decide whether to share it.", 12.5f, 450, Tone.MUTED))
            addView(ui.flow().apply {
                addView(ui.button("Share report", enabled = enabled) {
                    a.run("save_report", JSONObject()) { result ->
                        a.lastReport = result?.optString("path")
                        a.core.bridge.call("open_report", JSONObject()) { }
                        a.say("Report saved")
                    }
                })
                addView(ui.button("Share log", enabled = enabled) {
                    a.core.bridge.call("open_log", JSONObject()) { reply ->
                        if (!reply.contains("\"ok\":true")) a.say("No log has been written yet.", problem = true)
                    }
                })
                addView(ui.button("Open reporting portal") {
                    try {
                        a.startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse(Reports.PORTAL_URL)))
                    } catch (e: android.content.ActivityNotFoundException) {
                        a.say("No browser could open the reporting portal.", problem = true)
                    }
                })
            }, ui.fill())
            a.lastReport?.takeIf { it.isNotEmpty() }?.let { path ->
                addView(ui.rule())
                addView(ui.col(gap = 4).apply {
                    addView(ui.copy("Last report", 12f, 550, Tone.FAINT))
                    addView(ui.mono(path, 11f, Tone.TEXT))
                })
            }
        }
        return section(a, "Diagnostics", null, card)
    }

    private fun newsletter(a: MainActivity): View {
        val ui = a.ui
        val stage = a.core.news.stage
        val (word, tone, detail) = NewsletterView.words(stage, a.core.news.unsubscribing, a.core.news.hasToken)
        val card = padded(a).apply {
            addView(ui.row(gap = 9).apply {
                addView(ui.copy("News by email", 14f, 630, Tone.TEXT), ui.weighted())
                addView(ui.badge(word, tone))
            }, ui.fill())
            addView(ui.copy(detail, 12.5f, 450, Tone.MUTED))
            addView(ui.flow().apply { NewsletterView.actions(a, stage).forEach { addView(it) } }, ui.fill())
        }
        return section(a, "Newsletter", null, card)
    }

    /** The look: InterMux (the desktop window's) or Material You. Light and dark follow Android. */
    private fun appearance(a: MainActivity): View {
        val ui = a.ui
        val looks = listOf(Look.INTERMUX, Look.MATERIAL)
        val card = padded(a).apply {
            addView(ui.caption("Look", "Material You takes its colours from your wallpaper on Android 12 and later. Light and dark follow Android's setting."))
            addView(ui.segmented(listOf("InterMux", "Material You"), looks.indexOf(a.look)) { i -> a.chooseLook(looks[i]) }, ui.wrap())
        }
        return section(a, "Appearance", null, card)
    }

    private fun about(a: MainActivity, s: Snap?): View {
        val ui = a.ui
        val version = try { a.packageManager.getPackageInfo(a.packageName, 0).versionName ?: "" } catch (e: Exception) { "" }
        val (engine, engineTone) = when {
            s == null -> "Checking…" to Tone.FAINT
            s.engine.needsSetup -> "Not set up" to Tone.AMBER
            s.engine.running -> ("Running" + (s.engine.version?.let { " · $it" } ?: "")) to Tone.GREEN
            else -> "Stopped" to Tone.AMBER
        }
        val vpn = when {
            s == null -> "Checking…" to Tone.FAINT
            s.engine.otherVpn -> "Another VPN is on" to Tone.AMBER
            s.engine.vpnActive -> "On" to Tone.GREEN
            else -> "Off (no routes)" to Tone.FAINT
        }
        val card = padded(a).apply {
            val versionRow = ui.dataRow("Version", version)
            if (a.debuggable) {
                // Debug builds only: long-press the version for the debug screen.
                versionRow.setOnLongClickListener { a.openDebug(); true }
            }
            addView(versionRow, ui.fill())
            addView(ui.dataRow("Platform", "Android"), ui.fill())
            addView(ui.dataRow("Engine", engine, ui.p[engineTone]), ui.fill())
            addView(ui.dataRow("VPN", vpn.first, ui.p[vpn.second]), ui.fill())
            addView(ui.rule(), ui.fill())
            addView(ui.row(gap = 8).apply {
                gravity = android.view.Gravity.CENTER_VERTICAL
                addView(ui.copy("Open-source licences", 12f, 550, Tone.FAINT))
                addView(ui.spacer())
                addView(ui.button("View") { Overlays.licences(a) })
            }, ui.fill())
            addView(ui.copy(BuildInfo.describe(a), 11f, 450, Tone.FAINT))
        }
        return section(a, "About", null, card)
    }
}
