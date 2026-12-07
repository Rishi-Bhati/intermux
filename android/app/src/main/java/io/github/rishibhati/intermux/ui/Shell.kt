package io.github.rishibhati.intermux.ui

import android.content.res.ColorStateList
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import com.google.android.material.appbar.MaterialToolbar
import com.google.android.material.bottomnavigation.BottomNavigationView
import com.google.android.material.navigation.NavigationBarView
import com.google.android.material.navigationrail.NavigationRailView
import io.github.rishibhati.intermux.R

/** The frame around the pages: the desktop's side rail (tablets) or a top bar (phones), the page
 *  header, banners and the status line. */
object Shell {
    private fun brand(a: MainActivity): View {
        val ui = a.ui
        return ui.row(gap = 9).apply {
            addView(ImageView(a).apply {
                setImageResource(R.drawable.ic_mark)
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            }, ui.size(25, 25))
            addView(ui.copy("InterMux", 22f, 740, Tone.TEXT).apply { isAccessibilityHeading = true })
        }
    }

    /** The connection dot and word at the foot of the rail. */
    private fun liveness(a: MainActivity): Pair<String, Tone> = when {
        a.snapError != null -> "Reconnecting" to Tone.AMBER
        a.snap == null -> "Connecting" to Tone.FAINT
        else -> "Live updates" to Tone.GREEN
    }

    private fun navItem(a: MainActivity, label: String, icon: Int, page: Page): View {
        val ui = a.ui
        val selected = a.page == page
        return ui.row(gap = 9).apply {
            minimumHeight = ui.dp(48)
            setPadding(ui.dp(10), 0, ui.dp(10), 0)
            background = ui.pressedBg(ui.rect(if (selected) ui.p.active else 0, 5f), ui.p.hover)
            addView(ImageView(a).apply {
                setImageResource(icon)
                imageTintList = ColorStateList.valueOf(if (selected) ui.p.focus else ui.p.faint)
            }, ui.size(18, 18))
            addView(ui.copy(label, 13f, 650, if (selected) Tone.TEXT else Tone.MUTED))
            contentDescription = label
            isSelected = selected
            setOnClickListener { a.openPage(page) }
        }
    }

    /** Material You: Routes and Settings as navigation items (a rail on tablets, a bar on phones). */
    private fun navItems(a: MainActivity, nav: NavigationBarView) {
        nav.menu.add(0, R.id.nav_routes, 0, "Routes").setIcon(R.drawable.ic_nav_routes)
        nav.menu.add(0, R.id.nav_settings, 1, "Settings").setIcon(R.drawable.ic_nav_settings)
        nav.labelVisibilityMode = NavigationBarView.LABEL_VISIBILITY_LABELED
        nav.selectedItemId = if (a.page == Page.SETTINGS) R.id.nav_settings else R.id.nav_routes
        nav.setOnItemSelectedListener { item ->
            a.openPage(if (item.itemId == R.id.nav_settings) Page.SETTINGS else Page.ROUTES)
            true
        }
        nav.setOnItemReselectedListener { if (it.itemId == R.id.nav_routes && a.selection != null && !a.wide) a.select(null) }
    }

    /** Material You, phones: the navigation bar at the foot of the screen. */
    fun bottomBar(a: MainActivity): View = BottomNavigationView(a.ui.context).apply {
        navItems(a, this)
        setBackgroundColor(a.ui.p.panel)
    }

    /** The side rail: the desktop sidebar (184 dp), or a Material navigation rail in Material You. */
    fun rail(a: MainActivity): View {
        val ui = a.ui
        val p = ui.p
        if (p.material) {
            return ui.col().apply {
                setBackgroundColor(p.rail)
                addView(NavigationRailView(ui.context).apply {
                    headerView?.let { removeHeaderView() }
                    addHeaderView(ImageView(ui.context).apply {
                        setImageResource(R.drawable.ic_mark)
                        contentDescription = "InterMux"
                        setPadding(0, ui.dp(16), 0, ui.dp(20))
                    })
                    menuGravity = Gravity.TOP
                    setBackgroundColor(p.rail)
                    navItems(a, this)
                }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, 0, 1f))
                val (word, tone) = liveness(a)
                addView(ui.col(gap = 6).apply {
                    gravity = Gravity.CENTER_HORIZONTAL
                    setPadding(ui.dp(4), 0, ui.dp(4), ui.dp(16))
                    addView(View(a).apply { background = ui.rect(p[tone], 4f) }, ui.size(8, 8))
                    addView(ui.copy(word.substringBefore(' '), 11f, 600, tone).apply { gravity = Gravity.CENTER_HORIZONTAL })
                    contentDescription = word
                }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
            }
        }
        return ui.col(gap = 22).apply {
            setBackgroundColor(p.rail)
            setPadding(ui.dp(16), ui.dp(16), ui.dp(16), ui.dp(16))
            addView(brand(a))
            addView(ui.col(gap = 5).apply {
                addView(navItem(a, "Routes", R.drawable.ic_nav_routes, Page.ROUTES), ui.fill())
                addView(navItem(a, "Settings", R.drawable.ic_nav_settings, Page.SETTINGS), ui.fill())
            }, ui.fill())
            addView(View(a), LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
            addView(ui.rule())
            val (word, tone) = liveness(a)
            addView(ui.row(gap = 7).apply {
                addView(View(a).apply { background = ui.rect(p[tone], 3f) }, ui.size(6, 6))
                addView(ui.copy(word, 12f, 600, tone))
            })
            // The right edge line of the desktop rail.
            foreground = android.graphics.drawable.InsetDrawable(ui.rect(0, 0f, p.line), -ui.dp(2), -ui.dp(2), 0, -ui.dp(2))
        }
    }

    /** Phones: brand and Settings, or a back arrow and the page name. */
    fun topBar(a: MainActivity, details: Boolean): View {
        val ui = a.ui
        val p = ui.p
        if (p.material) {
            // A top app bar; Settings is on the navigation bar, so only Details has a back arrow.
            return MaterialToolbar(ui.context).apply {
                setBackgroundColor(p.bg)
                if (details) {
                    title = "Details"
                    setNavigationIcon(R.drawable.ic_back)
                    setNavigationIconTint(p.text)
                    navigationContentDescription = "Back"
                    setNavigationOnClickListener { a.back() }
                } else {
                    title = "InterMux"
                    // The brand mark with a gap before the title.
                    logo = android.graphics.drawable.InsetDrawable(a.getDrawable(R.drawable.ic_mark), 0, 0, ui.dp(12), 0)
                    logoDescription = null
                    val (word, tone) = liveness(a)
                    if (tone != Tone.GREEN) {
                        subtitle = word
                        setSubtitleTextColor(p[tone])
                    }
                }
            }
        }
        val bar = ui.row(gap = 4).apply {
            setPadding(ui.dp(8), ui.dp(4), ui.dp(8), ui.dp(4))
            minimumHeight = ui.dp(56)
        }
        if (details || a.page == Page.SETTINGS) {
            bar.addView(ui.iconButton(R.drawable.ic_back, "Back", p.text) { a.back() })
            // Settings has its page heading below; Details has none, so the bar names it.
            if (details) bar.addView(ui.copy("Details", 17f, 690, Tone.TEXT).apply { isAccessibilityHeading = true }, ui.weighted())
        } else {
            bar.addView(brand(a).apply { setPadding(ui.dp(8), 0, 0, 0) }, ui.weighted())
            val (word, tone) = liveness(a)
            if (tone != Tone.GREEN) {
                bar.addView(ui.row(gap = 6).apply {
                    addView(View(a).apply { background = ui.rect(p[tone], 3f) }, ui.size(6, 6))
                    addView(ui.copy(word, 12f, 600, tone))
                    setPadding(0, 0, ui.dp(6), 0)
                })
            }
            bar.addView(ui.iconButton(R.drawable.ic_nav_settings, "Settings", p.muted) { a.openPage(Page.SETTINGS) })
        }
        return bar
    }

    /** "Network routes" and its line, with Refresh and "+ Route an app". */
    fun routesHeader(a: MainActivity): View {
        val ui = a.ui
        val title = ui.heading("Network routes", "See which connection each application is using.", if (a.wide) 35f else 28f)
        val actions = ui.row(gap = 8).apply {
            addView(ui.button("Refresh") { a.refreshNow() })
            addView(ui.button("+  Route an app", ButtonKind.PRIMARY) { Overlays.addApp(a, null) })
        }
        return if (a.wide) {
            ui.row(gap = 12).apply {
                addView(title, ui.weighted())
                addView(actions)
            }
        } else {
            ui.col(gap = 13).apply {
                addView(title)
                addView(actions)
            }
        }
    }

    /** Another VPN, and missing VPN consent, as amber panels above the cards. */
    fun banners(a: MainActivity): List<View> {
        val s = a.snap ?: return emptyList()
        val out = ArrayList<View>()
        if (s.engine.vpnOff && !s.engine.otherVpn && s.activeRoutes().isNotEmpty()) {
            val noConsent = a.noConsent(s)
            val text = when (if (noConsent) "no_consent" else s.engine.vpnReason) {
                "no_consent" -> "InterMux needs your permission to start its VPN. Your routes are saved and come back when it is on."
                "revoked" -> "Another VPN took over from InterMux's VPN. Your routes are saved and come back when it is on."
                else -> if (a.lockdown()) "Android's \"Block connections without VPN\" is on, so apps have no connection until it is back on. Your routes are saved."
                else "Your routed apps use the default network until it is back on. Your routes are saved."
            }
            out.add(banner(a, "InterMux's VPN is off", text,
                if (noConsent) "Allow" else "Turn on") { a.turnOnVpn() })
        }
        if (s.engine.otherVpn) {
            out.add(banner(a, "Another VPN is on",
                "Android runs one VPN at a time, so InterMux cannot route apps while it is connected. Turn it off in Android's VPN settings.",
                "VPN settings") { a.startActivity(android.content.Intent(android.provider.Settings.ACTION_VPN_SETTINGS)) })
        }
        return out
    }

    private fun banner(a: MainActivity, title: String, text: String, action: String?, onAction: () -> Unit): View {
        val ui = a.ui
        val amber = ui.p.amber
        return ui.col(gap = 6).apply {
            background = if (ui.p.material) ui.rect(Palette.alpha(amber, 0.14f), CARD_RADIUS)
            else ui.rect(Palette.alpha(amber, 0.065f), 5f, Palette.alpha(amber, 0.18f))
            setPadding(ui.dp(12), ui.dp(10), ui.dp(12), ui.dp(6))
            addView(ui.copy(title, 14f, 650, amber))
            addView(ui.copy(text, 13f, 450, Tone.MUTED))
            if (action != null) addView(ui.row().apply { addView(ui.button(action) { onAction() }) })
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_YES
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
    }

    /**
     * The status line at the bottom: a connection problem, else the operation running, else a
     * change that can be undone ("Firefox moved to mist.  Undo  Dismiss"), else the last result.
     */
    fun statusLine(a: MainActivity): View? {
        val ui = a.ui
        val error = a.snapError?.let { it to true }
        val busy = a.busy?.let { it to false }
        val offer = a.offer?.let { it.text to false }
        // Material You shows changes and results as a Snackbar (MainActivity); only work and problems stay here.
        val (message, problem) = error ?: busy ?: (if (ui.p.material) null else offer ?: a.status) ?: return null
        val color = if (problem) ui.p.amber else ui.p.focus
        val bar = ui.row(gap = 8).apply {
            background = if (ui.p.material) ui.rect(Palette.alpha(color, 0.12f), 16f)
            else ui.rect(Palette.alpha(color, 0.065f), 5f, Palette.alpha(color, 0.18f))
            setPadding(ui.dp(9), ui.dp(4), ui.dp(4), ui.dp(4))
            minimumHeight = ui.dp(48)
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        bar.addView(ui.copy(message, 13f, 500, color).apply { setPadding(0, ui.dp(6), 0, ui.dp(6)) }, ui.weighted())
        if (error == null && busy == null) {
            val o = a.offer
            if (o?.undo != null) bar.addView(ui.button("Undo") { a.undo(o.undo) })
            bar.addView(ui.button("Dismiss") {
                if (o != null) a.offer = null else a.status = null
                a.render()
            })
        }
        return bar
    }

    /** Small helper for a TextView that should read as one line with an ellipsis. */
    fun TextView.single(): TextView = apply {
        maxLines = 1
        ellipsize = android.text.TextUtils.TruncateAt.END
        gravity = gravity or Gravity.CENTER_VERTICAL
    }
}
