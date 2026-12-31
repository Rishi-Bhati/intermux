package io.github.rishibhati.intermux.ui

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.ApplicationInfo
import android.content.res.Configuration
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import io.github.rishibhati.intermux.Core
import io.github.rishibhati.intermux.net.SimPermission
import io.github.rishibhati.intermux.news.Moment
import io.github.rishibhati.intermux.news.NewsRules
import io.github.rishibhati.intermux.news.Newsletter
import io.github.rishibhati.intermux.news.Stage
import io.github.rishibhati.intermux.vpn.IntermuxVpnService
import io.github.rishibhati.intermux.vpn.VpnConsent
import io.github.rishibhati.intermux.widget.Links
import com.google.android.material.bottomsheet.BottomSheetBehavior
import com.google.android.material.bottomsheet.BottomSheetDialog
import com.google.android.material.bottomsheet.BottomSheetDragHandleView
import com.google.android.material.dialog.MaterialAlertDialogBuilder
import com.google.android.material.snackbar.BaseTransientBottomBar
import com.google.android.material.snackbar.Snackbar
import org.json.JSONArray
import org.json.JSONObject

enum class Page { ROUTES, SETTINGS }

/** What Details shows: an app's route (by [Route.key]) or a network. */
sealed class Selection {
    data class App(val key: String) : Selection()
    data class Lane(val name: String) : Selection()
}

/** An add on its way to a card ("Starting…"), or one that failed (Retry, Dismiss). */
data class Job(val app: String, val name: String, val iface: String, val failed: String? = null) {
    val key: String get() = "job:$iface\u0000$app"
}

/** A change that can be undone, offered on the status line for 8 s. */
class Offer(val text: String, val undo: Undo?, val fromNotice: Boolean = false)

/**
 * The one screen of the app: the routes dashboard, Details (a page on phones, a side column on
 * tablets) and Settings, with the desktop's status line and overlays.
 */
class MainActivity : Activity(), Newsletter.Screen {
    internal lateinit var core: Core
    internal lateinit var ui: Ui
    internal lateinit var prefs: SharedPreferences
    private val main = Handler(Looper.getMainLooper())

    // ---- state -----------------------------------------------------------------------------
    internal var snap: Snap? = null
    internal var snapError: String? = null
    internal var page = Page.ROUTES
    internal var selection: Selection? = null
    internal var busy: String? = null
    internal var status: Pair<String, Boolean>? = null
    internal var offer: Offer? = null
    internal var lastUndo: Undo? = null
    internal val jobs = ArrayList<Job>()
    internal val rowErrors = HashMap<String, String>()
    internal val histories = HashMap<String, ArrayDeque<Double>>()
    internal val publicIps = HashMap<String, String>()
    internal var dragKey: String? = null
    internal var lastReport: String? = null
    /** The last network Android called the default before InterMux's VPN took that place. */
    internal var lastDefault: String? = null
    private lateinit var notices: NoticeTracker
    /** Where a widget or shortcut tap wants to go, applied once a snapshot is here. */
    private var link: Link? = null

    private class Link(val lane: String?, val app: String?, val action: String?)

    // ---- views -----------------------------------------------------------------------------
    private lateinit var root: FrameLayout
    private lateinit var overlayLayer: FrameLayout
    internal var overlay: View? = null
        private set
    /** Material You: the open dialog or bottom sheet (the InterMux look uses [overlay]). */
    private var dialog: android.app.Dialog? = null
    /** Material You: the Snackbar showing the offer or status it was made for ([snackFor]). */
    private var snack: Snackbar? = null
    private var snackFor: Any? = null
    internal var look = Look.INTERMUX
        private set
    private val scrolls = HashMap<String, Int>()
    /** The page that render() has not scrolled to its place yet; its position does not count. */
    private var unplaced: ScrollView? = null
    private var current: ScrollView? = null
    private var currentScrollKey = ""
    /** Updates rates and graphs in place when only the traffic numbers changed. */
    internal val rateUpdaters = ArrayList<(Snap) -> Unit>()
    private var pendingRender = false
    private var touching = false
    private var heldBack = false
    private var drawnWith: List<Any?>? = null
    /** Redraws the open newsletter form; null without one. The form comes back after a turn of the phone. */
    internal var newsForm: (() -> Unit)? = null
    private var firstSnapshot = 0L
    private var visible = false
    private var polling = false
    private var backCallback: Any? = null
    private var insetTop = 0
    private var insetBottom = 0
    private var insetLeft = 0
    private var insetRight = 0
    /** The keyboard and the bottom bar as the window sees them (Android 11 and newer). */
    private var windowIme = 0
    private var windowBars = 0

    internal val wide: Boolean get() = resources.configuration.screenWidthDp >= WIDE_DP
    internal val debuggable: Boolean get() = applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        core = Core.get(this)
        prefs = getSharedPreferences("ui", Context.MODE_PRIVATE)
        look = Look.parse(prefs.getString(Look.PREF, null))
        notices = NoticeTracker(prefs.getLong("last_notice", 0), prefs.getBoolean("notices_started", false))
        savedInstanceState?.let { s ->
            scrolls["settings"] = s.getInt("settings_scroll")
            page = if (s.getString("page") == Page.SETTINGS.name) Page.SETTINGS else Page.ROUTES
            s.getString("sel_app")?.let { selection = Selection.App(it) }
            s.getString("sel_lane")?.let { selection = Selection.Lane(it) }
        }
        root = FrameLayout(this)
        overlayLayer = FrameLayout(this)
        root.setOnApplyWindowInsetsListener { _, insets -> applyInsets(insets); insets }
        // Up to Android 14 the window keeps the content off the bars and does not pass the keyboard on to it.
        if (Build.VERSION.SDK_INT >= 30) window.decorView.setOnApplyWindowInsetsListener { v, insets ->
            windowIme = insets.getInsets(WindowInsets.Type.ime()).bottom
            windowBars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout()).bottom
            padOverlay()
            v.onApplyWindowInsets(insets)
        }
        // Paint the window in the chosen look before the content exists, so neither look flashes
        // the other look's background while the content is being built. The bars need the decor.
        paintWindow(Palette.of(this, look))
        setContentView(root)
        theme()
        core.news.screen = this
        if (savedInstanceState == null) core.news.opened()
        render()
        if (savedInstanceState == null) takeLink(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        takeLink(intent)
    }

    /** A home-screen widget or shortcut: a lane's card, an app's Details, or an action. */
    private fun takeLink(i: Intent?) {
        // Extras count only under the name that InterMux's own widgets and shortcuts use.
        if (i == null || !Links.trusted(i.component?.className)) return
        val action = i.getStringExtra(Links.EXTRA_ACTION) ?: if (i.action == Links.ACTION_ROUTE_APP) Links.DO_ROUTE else null
        val lane = i.getStringExtra(Links.EXTRA_LANE)
        val app = i.getStringExtra(Links.EXTRA_APP)
        if (action == null && lane == null && app == null) return
        link = Link(lane, app, action)
        if (snap != null) applyLink()
    }

    private fun applyLink() {
        val l = link ?: return
        val s = snap ?: return
        link = null
        if (overlay != null) closeOverlay()
        page = Page.ROUTES
        val route = l.app?.let { pkg -> s.routes.firstOrNull { it.app == pkg && (l.lane == null || it.iface == l.lane) } ?: s.routes.firstOrNull { it.app == pkg } }
        when {
            route != null -> select(Selection.App(route.key))
            l.lane != null && s.lane(l.lane) != null -> select(Selection.Lane(l.lane))
            else -> render()
        }
        when (l.action) {
            Links.DO_CONSENT -> turnOnVpn()
            Links.DO_ROUTE -> Overlays.addApp(this, l.lane?.takeIf { s.lane(it)?.routable == true })
            Links.DO_SIM_NAMES -> askSimNames()
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        saveScroll()
        outState.putInt("settings_scroll", scrolls["settings"] ?: 0)
        outState.putString("page", page.name)
        when (val s = selection) {
            is Selection.App -> outState.putString("sel_app", s.key)
            is Selection.Lane -> outState.putString("sel_lane", s.name)
            null -> {}
        }
    }

    override fun onStart() {
        super.onStart()
        visible = true
        VpnConsent.attach(this)
        SimPermission.attach(this)
        core.news.check(Moment.ARRIVED)
        startPolling()
        core.updates.onChange = { render() }
        core.updates.opened()
    }

    override fun onStop() {
        visible = false
        polling = false
        main.removeCallbacks(poll)
        core.updates.onChange = null
        VpnConsent.detach(this)
        SimPermission.detach(this)
        super.onStop()
    }

    override fun onDestroy() {
        if (core.news.screen === this) core.news.screen = null
        super.onDestroy()
    }

    /** Rotation, window size and dark mode are handled here, so state and overlays survive. */
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        // An open overlay/dialog belongs to the old theme; close it and let the caller reopen it.
        val closing = overlay != null || dialog != null
        val news = newsForm != null
        theme()
        if (closing) closeOverlay()
        render()
        if (news) Overlays.newsletter(this, turned = true)
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (!VpnConsent.onActivityResult(requestCode, resultCode)) {
            @Suppress("DEPRECATION") super.onActivityResult(requestCode, resultCode, data)
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (SimPermission.onResult(requestCode, permissions, grantResults)) return
        if (requestCode == REQ_LOCATION) core.monitor.refresh()
        // The routing notification may have been hidden until now: post it again.
        if (requestCode == REQ_NOTIFICATIONS) io.github.rishibhati.intermux.vpn.IntermuxVpnService.instance?.refreshNotification()
        refreshNow()
    }

    private fun theme() {
        val palette = Palette.of(this, look)
        ui = Ui(palette.themed ?: this, palette)
        paintWindow(palette)
        if (Build.VERSION.SDK_INT >= 30) {
            val light = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
            window.insetsController?.setSystemBarsAppearance(if (palette.dark) 0 else light, light)
        } else {
            @Suppress("DEPRECATION")
            window.decorView.systemUiVisibility = if (palette.dark) 0 else
                View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR or View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR
        }
    }

    /** The window colour and bars; safe before [setContentView]. */
    private fun paintWindow(palette: Palette) {
        window.setBackgroundDrawable(android.graphics.drawable.ColorDrawable(palette.bg))
        @Suppress("DEPRECATION")
        if (Build.VERSION.SDK_INT < 35) {
            window.statusBarColor = palette.bg
            window.navigationBarColor = palette.bg
        }
    }

    private fun applyInsets(insets: WindowInsets) {
        if (Build.VERSION.SDK_INT >= 30) {
            val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
            insetTop = bars.top; insetBottom = bars.bottom; insetLeft = bars.left; insetRight = bars.right
        } else {
            @Suppress("DEPRECATION")
            run {
                insetTop = insets.systemWindowInsetTop; insetBottom = insets.systemWindowInsetBottom
                insetLeft = insets.systemWindowInsetLeft; insetRight = insets.systemWindowInsetRight
            }
        }
        root.getChildAt(0)?.setPadding(insetLeft, insetTop, insetRight, insetBottom)
        padOverlay()
    }

    /** Keeps the open dialog of the InterMux look between the bars and above the keyboard. */
    private fun padOverlay() {
        val scrim = overlay as? DialogScrim ?: return
        scrim.keyboard = windowIme > windowBars
        scrim.setPadding(insetLeft, insetTop, insetRight, DialogPlace.covered(windowIme, windowBars, insetBottom))
    }

    // ---- snapshot polling ---------------------------------------------------------------------

    private val poll = Runnable { fetch() }

    private fun startPolling() {
        if (polling) return
        polling = true
        fetch()
    }

    /** Asks for a snapshot now (after a change), without starting a second poll loop. */
    internal fun refreshNow() {
        fixture()?.let { return receiveSnapshot(it, schedule = false) }
        core.bridge.call("snapshot", JSONObject()) { reply -> receiveSnapshot(reply, schedule = false) }
    }

    private fun fetch() {
        main.removeCallbacks(poll)
        fixture()?.let { return receiveSnapshot(it, schedule = true) }
        core.bridge.call("snapshot", JSONObject()) { reply -> receiveSnapshot(reply, schedule = true) }
    }

    /**
     * Debug builds only: a snapshot file in `files/ui-fixture.json` replaces the engine's, to show
     * networks the emulator cannot have (two SIMs, Ethernet) for screenshots.
     */
    private fun fixture(): String? {
        if (!debuggable) return null
        val f = java.io.File(filesDir, "ui-fixture.json")
        return if (f.isFile) "{\"ok\":true,\"result\":${f.readText()}}" else null
    }

    private fun receiveSnapshot(reply: String, schedule: Boolean) {
        if (schedule && polling && visible) main.postDelayed(poll, POLL_MS)
        val parsed = try { JSONObject(reply) } catch (e: Exception) { null }
        if (parsed == null || !parsed.optBoolean("ok")) {
            snapError = "InterMux is not answering. Retrying…"
            render()
            return
        }
        val next = try { Snap.parse(parsed.optJSONObject("result") ?: JSONObject()) } catch (e: Exception) { null } ?: return
        snapError = null
        // "Turning the VPN on…" goes once the VPN is up (or nothing wants it any more).
        val turnedOn = status?.first == TURNING_ON && next.engine.vpnMessage == null
        if (turnedOn) status = null
        next.defaultLane()?.let { lastDefault = it.name }
        rememberLockdown()
        for (lane in next.lanes) {
            val h = histories.getOrPut(lane.name) { ArrayDeque() }
            h.addLast(lane.rates?.down ?: 0.0)
            while (h.size > Graph.MAX) h.removeFirst()
        }
        val fresh = notices.take(next.notices).filterNot { Words.noticeOutdated(it.text, next) }
        prefs.edit().putLong("last_notice", notices.last).putBoolean("notices_started", notices.started).apply()
        val clearedOffer = if (fresh.isNotEmpty()) {
            showOffer(fresh.joinToString("  ") { it.text }, fresh.last().undo, fromNotice = true)
            false
        } else if (offer?.fromNotice == true && Words.noticeOutdated(offer!!.text, next)) {
            offer = null
            main.removeCallbacks(expire)
            true
        } else {
            false
        }
        val old = snap
        snap = next
        // A route that went away takes its errors and selection with it.
        rowErrors.keys.retainAll { k -> next.route(k) != null }
        if (next.routes.any { Words.routeStatus(it) == "routed" }) core.news.routed()
        core.news.check(if (page == Page.SETTINGS) Moment.SETTINGS else Moment.RUNNING)
        val hadCard = core.news.card
        if (firstSnapshot == 0L) {
            firstSnapshot = SystemClock.elapsedRealtime()
            askNews()
        }
        when {
            core.news.card == hadCard && !turnedOn && !clearedOffer && fresh.isEmpty() && old != null &&
                structure(old) == structure(next) && drawnWith == besides() -> rateUpdaters.forEach { it(next) }
            touching -> heldBack = true
            else -> render()
        }
        applyLink()
    }

    /**
     * Offers the newsletter when nothing else wants attention. Called only as the routes page
     * appears, so the card never moves the networks under a finger.
     */
    private fun askNews() {
        val s = snap ?: return
        val busy = selection != null || overlay != null || dialog != null || link != null ||
            snapError != null || busy != null || offer != null || status != null || jobs.isNotEmpty() || dragKey != null ||
            s.engine.needsSetup || Shell.banners(this).isNotEmpty() ||
            s.routes.any { Words.routeStatus(it) == "failed" || Words.routeStatus(it) == "waiting" }
        if (NewsRules.quiet(page == Page.ROUTES, busy, core.updates.notice != null)) core.news.ask()
    }

    /** The saved state can follow the first snapshot by a moment. Later answers never add the card. */
    override fun newsReady() {
        if (firstSnapshot != 0L && SystemClock.elapsedRealtime() - firstSnapshot < SETTLE_MS) askNews()
        if (core.news.card) render()
    }

    override fun newsChanged(before: Stage, cannotCancel: Boolean) {
        if (cannotCancel) {
            status = NewsRules.cancelled(core.news.stage, cannotCancel = true) to true
        } else if (offer == null && (status == null || NewsRules.aboutStep(status?.first))) {
            NewsRules.news(before, core.news.stage)?.let { status = it }
        }
        render()
    }

    override fun newsAnswered(email: String, problem: String?) {
        val form = newsForm
        when {
            problem == null -> {
                if (form != null) closeOverlay()
                say(NewsRules.accepted(core.news.stage, email))
            }
            form != null -> form()
            else -> say(problem, problem = true)
        }
    }

    override fun newsCancelled(cancelQueued: Boolean, cannotCancel: Boolean, wasSubscribed: Boolean) =
        say(NewsRules.cancelled(core.news.stage, cancelQueued, cannotCancel, wasSubscribed), problem = cannotCancel)

    /** "Maybe later" or "Don't ask again" on the newsletter card. */
    internal fun dismissNews(answer: Newsletter.() -> Unit) {
        core.news.answer()
        say(NewsRules.DISMISSED_STATUS)
    }

    /** The snapshot without its traffic numbers: when only those change, no rebuild is needed. */
    private fun structure(s: Snap) = s.copy(lanes = s.lanes.map { it.copy(rates = null) }, routes = s.routes.map { it.copy(rates = null) })

    /** What the pages show besides the snapshot and can change without a call to [render]. Settings says "5 min ago". */
    private fun besides(): List<Any?> = listOf(snapError, lockdown(), alwaysOn(), snap?.let { noConsent(it) },
        if (page == Page.SETTINGS) System.currentTimeMillis() / 60_000 else null)

    // ---- rendering -----------------------------------------------------------------------------

    /** A rebuild under a finger loses the tap and stops the scrolling, so news from the engine waits for it to lift. */
    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_DOWN) touching = true
        val handled = super.dispatchTouchEvent(event)
        if (event.actionMasked == MotionEvent.ACTION_UP || event.actionMasked == MotionEvent.ACTION_CANCEL) {
            touching = false
            // Posted: a click runs just after its touch.
            if (heldBack) main.post { if (heldBack && !touching) render() }
        }
        return handled
    }

    private fun saveScroll() {
        current?.takeIf { it !== unplaced }?.let { scrolls[currentScrollKey] = it.scrollY }
    }

    /** Rebuilds the screen from the state. Overlays are left alone. */
    internal fun render() {
        if (dragKey != null) {
            pendingRender = true
            return
        }
        pendingRender = false
        heldBack = false
        drawnWith = besides()
        saveScroll()
        rateUpdaters.clear()
        // Details for something that went away closes.
        val s = snap
        when (val sel = selection) {
            is Selection.App -> if (s != null && s.route(sel.key) == null && jobs.none { it.key == sel.key }) selection = null
            is Selection.Lane -> if (s != null && s.lane(sel.name) == null) selection = null
            null -> {}
        }
        val screen = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setBackgroundColor(ui.p.bg)
            setPadding(insetLeft, insetTop, insetRight, insetBottom)
        }
        if (wide) screen.addView(Shell.rail(this), LinearLayout.LayoutParams(
            if (ui.p.material) ViewGroup.LayoutParams.WRAP_CONTENT else ui.dp(184), ViewGroup.LayoutParams.MATCH_PARENT))
        val mainCol = ui.col()
        val phoneDetails = !wide && page == Page.ROUTES && selection != null
        if (!wide) mainCol.addView(Shell.topBar(this, phoneDetails), ui.fill())
        val inset = if (wide) 28 else 16
        val body = ui.col(gap = if (wide) 21 else 17).apply { setPadding(ui.dp(inset), ui.dp(if (wide) 28 else 8), ui.dp(inset), ui.dp(inset + 8)) }
        val key: String
        when {
            page == Page.SETTINGS -> {
                key = "settings"
                body.addView(ui.heading("Settings", SettingsView.SUBTITLE, if (wide) 35f else 28f))
                body.addView(SettingsView.build(this))
            }
            phoneDetails -> {
                key = "details:${selection}"
                body.addView(DetailsView.build(this, selection!!) ?: View(this))
            }
            else -> {
                key = "routes"
                body.addView(Shell.routesHeader(this))
                Shell.banners(this).forEach { body.addView(it) }
                if (core.news.card) body.addView(NewsletterView.card(this))
                body.addView(RoutesView.build(this))
            }
        }
        val scroll = ScrollView(this).apply {
            isFillViewport = true
            addView(body, ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
            RoutesView.autoScrollTarget(this@MainActivity, this)
        }
        mainCol.addView(scroll, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
        (Shell.statusLine(this) ?: UpdatesView.notice(this))?.let { bar ->
            mainCol.addView(bar, ui.fill().apply { setMargins(ui.dp(inset), ui.dp(6), ui.dp(inset), ui.dp(10)) })
        }
        val bottomBar = if (ui.p.material && !wide) Shell.bottomBar(this) else null
        bottomBar?.let { mainCol.addView(it, ui.fill()) }
        screen.addView(mainCol, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1f))
        // The overlay stays in place, so a field being typed in keeps the keyboard.
        if (root.childCount > 0) root.removeViewAt(0)
        root.addView(screen, 0, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        if (overlay != null) screen.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        if (overlayLayer.parent == null) root.addView(overlayLayer, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        current = scroll
        currentScrollKey = key
        val y = scrolls[key] ?: 0
        unplaced = if (y > 0) scroll else null
        if (y > 0) scroll.post {
            scroll.scrollTo(0, y)
            if (unplaced === scroll) unplaced = null
        }
        updateBack()
        root.requestApplyInsets()
        if (ui.p.material) syncSnack(bottomBar) else if (snack != null) { snack?.dismiss(); snack = null; snackFor = null }
    }

    /** Material You: the offer (with Undo) or the last result as a Snackbar, once per message. */
    private fun syncSnack(anchor: View?) {
        val o = offer
        val st = status
        val key: Any? = o ?: st
        if (key === snackFor) {
            snack?.anchorView = anchor
            return
        }
        snackFor = key
        snack?.dismiss()
        snack = null
        if (key == null) return
        val bar = Snackbar.make(ui.context, root, o?.text ?: st!!.first,
            if (o != null) Snackbar.LENGTH_INDEFINITE else Snackbar.LENGTH_LONG)
        if (o?.undo != null) bar.setAction("Undo") { undo(o.undo) }
        bar.addCallback(object : BaseTransientBottomBar.BaseCallback<Snackbar>() {
            override fun onDismissed(transientBottomBar: Snackbar, event: Int) {
                if (snack !== transientBottomBar) return
                snack = null
                if (event == DISMISS_EVENT_CONSECUTIVE || event == DISMISS_EVENT_MANUAL) return
                if (o != null && offer === o) offer = null
                if (st != null && status === st) status = null
                render()
            }
        })
        bar.anchorView = anchor
        snack = bar
        bar.show()
    }

    /** Settings > Appearance > Look. */
    internal fun chooseLook(next: Look) {
        if (next == look) return
        look = next
        prefs.edit().putString(Look.PREF, next.key).apply()
        closeOverlay()
        snack?.dismiss()
        snack = null
        snackFor = null
        theme()
        render()
    }

    // ---- navigation ----------------------------------------------------------------------------

    internal fun select(sel: Selection?) {
        if (!wide && sel != null) scrolls.remove("details:$sel")
        selection = sel
        render()
    }

    internal fun openPage(p: Page) {
        page = p
        if (p == Page.SETTINGS && !wide) selection = null
        if (p == Page.SETTINGS) core.news.check(Moment.SETTINGS) else askNews()
        render()
    }

    /** Back closes an overlay, then Details (phone), then Settings. */
    internal fun back(): Boolean {
        when {
            overlay != null -> closeOverlay()
            page == Page.SETTINGS -> openPage(Page.ROUTES)
            !wide && selection != null -> select(null)
            else -> return false
        }
        return true
    }

    private fun canGoBack() = overlay != null || page == Page.SETTINGS || (!wide && selection != null)

    private fun updateBack() {
        if (Build.VERSION.SDK_INT < 33) return
        val dispatcher = onBackInvokedDispatcher
        val want = canGoBack()
        if (want && backCallback == null) {
            val cb = OnBackInvokedCallback { back() }
            dispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, cb)
            backCallback = cb
        } else if (!want && backCallback != null) {
            dispatcher.unregisterOnBackInvokedCallback(backCallback as OnBackInvokedCallback)
            backCallback = null
        }
    }

    /** Android 12 and older only; newer versions use the OnBackInvokedCallback above. */
    @android.annotation.SuppressLint("GestureBackNavigation")
    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        if (!back()) @Suppress("DEPRECATION") super.onBackPressed()
    }

    // ---- overlays --------------------------------------------------------------------------------

    /**
     * Shows a dialog card over a scrim, like the desktop overlay: in the middle of the space above the
     * keyboard. Tapping the scrim closes it. [list]: the part of the card that shrinks when space is short.
     */
    internal fun showOverlay(card: View, sheet: Boolean = false, list: View? = null) {
        closeOverlay()
        if (ui.p.material) {
            showMaterial(card, sheet)
            return
        }
        val scrim = DialogScrim(this, keyboardStep = if (Build.VERSION.SDK_INT < 30) ui.dp(100) else 0).apply {
            setBackgroundColor(ui.p.scrim)
            isClickable = true
            setOnClickListener { closeOverlay() }
        }
        val width = minOf(resources.displayMetrics.widthPixels - ui.dp(32), ui.dp(490))
        card.isClickable = true
        val body = card as? ScrollView ?: DialogScroll(this, card, list, ui.dp(120), ui.dpf(8f))
        // The scrim sets the height at which the card sits.
        scrim.addView(body, FrameLayout.LayoutParams(width, ViewGroup.LayoutParams.WRAP_CONTENT,
            Gravity.CENTER_HORIZONTAL or Gravity.TOP).apply {
            topMargin = ui.dp(16); bottomMargin = ui.dp(16)
        })
        overlayLayer.addView(scrim, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        overlay = scrim
        padOverlay()
        // Android 10 does not tell the keyboard's height; there the window gets smaller while a dialog is open.
        if (Build.VERSION.SDK_INT < 30) @Suppress("DEPRECATION")
            window.setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
        // TalkBack stays inside the dialog.
        root.getChildAt(0)?.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        card.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_YES
        card.post { card.sendAccessibilityEvent(android.view.accessibility.AccessibilityEvent.TYPE_VIEW_FOCUSED) }
        updateBack()
    }

    /** Material You: a bottom sheet (Add app, Move to…, Route … through) or a Material dialog. */
    private fun showMaterial(card: View, sheet: Boolean) {
        val d = if (sheet) {
            BottomSheetDialog(ui.context).apply {
                setContentView(ui.col().apply {
                    addView(BottomSheetDragHandleView(ui.context), ui.fill())
                    addView(card, ui.fill())
                })
                behavior.state = BottomSheetBehavior.STATE_EXPANDED
                behavior.skipCollapsed = true
                window?.navigationBarColor = ui.p.sheet
            }
        } else {
            card.setPadding(card.paddingLeft, ui.dp(24), card.paddingRight, card.paddingBottom)
            MaterialAlertDialogBuilder(ui.context).setView(card).create()
        }
        d.setOnDismissListener { if (dialog === d) { dialog = null; newsForm = null } }
        dialog = d
        d.show()
    }

    internal fun closeOverlay() {
        newsForm = null
        dialog?.let { d -> dialog = null; d.dismiss() }
        overlay?.let {
            overlayLayer.removeView(it)
            if (Build.VERSION.SDK_INT < 30) window.setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING)
        }
        overlay = null
        root.getChildAt(0)?.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_AUTO
        currentFocus?.let { f ->
            getSystemService(android.view.inputmethod.InputMethodManager::class.java)?.hideSoftInputFromWindow(f.windowToken, 0)
        }
        if (pendingRender) render()
        updateBack()
    }

    // ---- status line -----------------------------------------------------------------------------

    private val expire = Runnable { offer = null; render() }

    internal fun showOffer(text: String, undo: Undo?, fromNotice: Boolean = false) {
        status = null
        offer = Offer(text, undo, fromNotice)
        if (undo != null) lastUndo = undo
        main.removeCallbacks(expire)
        main.postDelayed(expire, OFFER_MS)
        render()
    }

    internal fun say(text: String, problem: Boolean = false) {
        status = text to problem
        render()
    }

    // ---- ops -------------------------------------------------------------------------------------

    /**
     * Runs one op through the bridge with the desktop's busy line, then reads a fresh snapshot.
     * `row` ties a failure to an app row (shown there with Retry) instead of the status line.
     */
    internal fun run(
        op: String,
        args: JSONObject,
        app: String = "",
        row: String? = null,
        onOk: (JSONObject?) -> Unit = { result -> say(Words.done(op, app, laneTitle(args.optString("iface")), result)) },
    ) {
        if (busy != null) return
        busy = Words.busy(op, app, laneTitle(args.optString("iface")), laneTitle(args.optString("to")))
        if (row != null) rowErrors.remove(row)
        render()
        core.bridge.call(op, args) { reply ->
            busy = null
            val parsed = try { JSONObject(reply) } catch (e: Exception) { null }
            if (parsed?.optBoolean("ok") == true) {
                onOk(parsed.optJSONObject("result"))
            } else {
                val message = parsed?.let { errorText(it) } ?: "The request failed."
                if (row != null) {
                    rowErrors[row] = message
                    render()
                } else {
                    say(message, problem = true)
                }
            }
            refreshNow()
        }
    }

    private fun errorText(reply: JSONObject): String {
        val e = reply.opt("error")
        return when (e) {
            is JSONObject -> e.optString("message").ifEmpty { e.optString("code") }
            is String -> e
            else -> reply.optString("message", "The request failed.")
        }.ifEmpty { "The request failed." }
    }

    internal fun laneTitle(name: String): String = if (name.isEmpty()) "" else snap?.laneTitle(name) ?: name

    /** VPN consent first: the first route explains it in one line, then shows Android's dialog. */
    internal fun withSetup(then: () -> Unit) {
        // Android can withdraw the VPN permission behind the engine's back: always ask Android too.
        val needs = snap?.engine?.needsSetup == true || VpnConsent.missing(this)
        if (!needs) return then()
        Overlays.setup(this) {
            busy = Words.busy("setup_engine", "", "", "")
            render()
            core.bridge.call("setup_engine", JSONObject()) { reply ->
                busy = null
                val ok = try { JSONObject(reply).optBoolean("ok") } catch (e: Exception) { false }
                if (ok) then() else say("InterMux needs the VPN permission to route apps.", problem = true)
                refreshNow()
            }
        }
    }

    /** Routes an app through a network now (the Add app popup). */
    internal fun route(pkg: String, name: String, iface: String) {
        if (busy != null) return
        withSetup {
            if (busy != null) return@withSetup
            val job = Job(pkg, name, iface)
            jobs.removeAll { it.key == job.key }
            jobs.add(job)
            remember(pkg)
            val item = JSONObject().put("op", "bind").put("iface", iface).put("app", pkg).put("name", name)
            busy = Words.busy("batch", name, laneTitle(iface), "")
            render()
            core.bridge.call("batch", JSONObject().put("ops", JSONArray().put(item))) { reply ->
                busy = null
                val parsed = try { JSONObject(reply) } catch (e: Exception) { null }
                val entry = parsed?.takeIf { it.optBoolean("ok") }?.optJSONArray("result")?.optJSONObject(0)
                jobs.removeAll { it.key == job.key }
                if (entry?.optBoolean("ok") == true) {
                    val lane = laneTitle(iface)
                    val undo = Undo("remove_route", JSONObject().put("iface", iface).put("app", pkg).toString())
                    showOffer("$name is routed through $lane." + cellularNote(iface), undo)
                    askNotifications()
                } else {
                    val err = entry?.optJSONObject("error")?.optString("message")
                        ?: parsed?.let { errorText(it) } ?: "Not routed"
                    jobs.add(job.copy(failed = err))
                    render()
                }
                refreshNow()
            }
        }
    }

    internal fun move(route: Route, to: String) {
        if (to == route.iface) return
        val args = JSONObject().put("iface", route.iface).put("app", route.app).put("to", to).put("running_policy", "adopt")
        run("move_app", args, route.name, row = route.key) { result ->
            val undo = Undo.from(result?.opt("undo"))
                ?: Undo("move_app", JSONObject().put("iface", to).put("app", route.app).put("to", route.iface).put("running_policy", "adopt").toString())
            val sel = selection
            if (sel is Selection.App && sel.key == route.key) selection = Selection.App("$to\u0000${route.app}")
            showOffer("${route.name} moved to ${laneTitle(to)}." + cellularNote(to), undo)
        }
    }

    /** Remove route: at once, with Undo; a warning first when it would cut the phone off (lockdown). */
    internal fun removeRoute(route: Route) {
        val go = {
            val args = JSONObject().put("iface", route.iface).put("app", route.app)
            run("remove_route", args, route.name, row = route.key) { result ->
                val undo = Undo.from(result?.opt("undo")) ?: Undo("restore_route", args.toString())
                showOffer("Removed the route for ${route.name}. It uses the default network now.", undo)
            }
        }
        val others = snap?.activeRoutes()?.count { it.key != route.key } ?: 1
        if (others == 0 && lockdown() && (route.active || Words.routeStatus(route) != "not_running")) {
            Overlays.lockdownWarning(this, go)
        } else {
            go()
        }
    }

    internal fun removeAll(lane: Lane) {
        val routes = snap?.routesOn(lane.name).orEmpty()
        val go = {
            run("remove_namespace", JSONObject().put("iface", lane.name), "", null)
        }
        val othersActive = snap?.activeRoutes()?.count { it.iface != lane.name } ?: 1
        when {
            othersActive == 0 && lockdown() && routes.any { it.active || Words.routeStatus(it) != "not_running" } ->
                Overlays.lockdownWarning(this, go)
            routes.any { it.running } -> Overlays.confirm(
                this, "Remove all routes here?",
                "Apps routed through ${lane.title} that are open now go back to the default network.",
                "Remove all routes", danger = false, action = go,
            )
            else -> go()
        }
    }

    internal fun startApp(route: Route) {
        withSetup {
            run("start_app", JSONObject().put("iface", route.iface).put("app", route.app), route.name, row = route.key)
        }
    }

    /** The VPN-off banner and rows: consent first if it is missing, then ask the engine to try again. */
    internal fun turnOnVpn() {
        withSetup {
            core.vpn.retryAsync()
            say(TURNING_ON)
            main.postDelayed({ refreshNow() }, 1200)
            // Never leave "Turning … on" up for good: say so when the VPN did not come up.
            main.postDelayed({
                if (status?.first == TURNING_ON) {
                    status = null
                    say("InterMux's VPN did not start. Try again, or check Android's VPN settings.", problem = true)
                }
            }, TURN_ON_TIMEOUT_MS)
        }
    }

    /** The VPN permission is missing: from the engine's reason, or asked of Android directly. */
    internal fun noConsent(s: Snap): Boolean = s.engine.vpnReason == "no_consent" || VpnConsent.missing(this)

    internal fun retry(route: Route) {
        withSetup {
            run("restore_route", JSONObject().put("iface", route.iface).put("app", route.app), route.name, row = route.key)
        }
    }

    internal fun undo(u: Undo) {
        offer = null
        main.removeCallbacks(expire)
        val args = u.argsJson()
        val name = snap?.routes?.firstOrNull { it.app == args.optString("app") }?.name
            ?: snap?.removed?.firstOrNull { it.app == args.optString("app") }?.name ?: args.optString("app")
        run(u.op, args, name)
    }

    /**
     * Android 13 and up hide an app's notifications until it is allowed to post them, and the VPN's
     * notification carries Stop. Asked once, with one line on why, after a route is created.
     */
    private fun askNotifications() {
        if (Build.VERSION.SDK_INT < 33 || prefs.getBoolean("notif_asked", false)) return
        if (checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) == android.content.pm.PackageManager.PERMISSION_GRANTED) return
        prefs.edit().putBoolean("notif_asked", true).apply()
        Overlays.confirm(
            this, "Show InterMux's notification?",
            "While the VPN runs, Android shows a notification with Stop and says when routed apps wait.",
            "Continue", danger = false,
        ) { requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), REQ_NOTIFICATIONS) }
    }

    /** A one-line note the first time an app is routed through mobile data. */
    private fun cellularNote(iface: String): String {
        val lane = snap?.lane(iface) ?: return ""
        if (!lane.cellular || prefs.getBoolean("cellular_note", false)) return ""
        prefs.edit().putBoolean("cellular_note", true).apply()
        return " It uses mobile data, which your plan may charge for."
    }

    // ---- lockdown (Always-on VPN with "Block connections without VPN") -----------------------------

    /** True when InterMux is the Always-on VPN with blocking on. Last known value while the VPN is down. */
    internal fun lockdown(): Boolean = prefs.getBoolean("lockdown", false)

    internal fun alwaysOn(): Boolean = prefs.getBoolean("always_on", false)

    private fun rememberLockdown() {
        val service = IntermuxVpnService.instance ?: return
        val on = try { service.isAlwaysOn } catch (e: Exception) { return }
        val block = try { service.isLockdownEnabled } catch (e: Exception) { false }
        if (on != alwaysOn() || block != lockdown()) prefs.edit().putBoolean("always_on", on).putBoolean("lockdown", on && block).apply()
    }

    // ---- recent apps ------------------------------------------------------------------------------

    internal fun recent(): List<String> = prefs.getString("recent", "")!!.split(',').filter { it.isNotEmpty() }

    private fun remember(pkg: String) {
        val list = (listOf(pkg) + recent().filter { it != pkg }).take(5)
        prefs.edit().putString("recent", list.joinToString(",")).apply()
    }

    internal fun openDebug() {
        if (!debuggable) return
        try {
            startActivity(Intent().setClassName(this, "$packageName.debug.DebugActivity"))
        } catch (e: RuntimeException) {
            say("The debug screen is not in this build.", problem = true)
        }
    }

    /** "Show SIM names": the phone permission, asked only from this button (never at start). */
    internal fun askSimNames() {
        core.bridge.call("request_sim_details", JSONObject()) { reply ->
            val parsed = try { JSONObject(reply) } catch (e: Exception) { null }
            if (parsed?.optBoolean("ok") != true) {
                val code = parsed?.optJSONObject("error")?.optString("code") ?: parsed?.optString("code")
                if (code == "denied") say("Without the phone permission, InterMux shows one mobile data lane without SIM numbers.", problem = true)
            }
            refreshNow()
        }
    }

    internal fun askLocation() {
        requestPermissions(arrayOf(android.Manifest.permission.ACCESS_FINE_LOCATION), REQ_LOCATION)
    }

    internal fun icon(pkg: String, sidePx: Int) = core.catalog.icon(pkg, sidePx)

    companion object {
        const val POLL_MS = 2000L
        private const val SETTLE_MS = 1500L
        private const val TURNING_ON = "Turning InterMux's VPN on…"
        private const val TURN_ON_TIMEOUT_MS = 10_000L
        const val OFFER_MS = 8000L
        const val WIDE_DP = 720
        private const val REQ_LOCATION = 7
        private const val REQ_NOTIFICATIONS = 8
    }
}
