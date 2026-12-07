package io.github.rishibhati.intermux.ui

import android.content.ClipData
import android.view.DragEvent
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import io.github.rishibhati.intermux.R

/**
 * The routes dashboard (desktop `dashboard.rs`): the Default network card, one card per network with
 * its routed apps, and on tablets the Details column beside them.
 */
object RoutesView {
    /** What a card shows while an app is dragged over it. */
    private class DropTarget(val frame: View, val hint: TextView, val hide: List<View>)

    private val targets = HashMap<String, DropTarget>()
    private const val DEFAULT = ""

    fun build(a: MainActivity): View {
        val ui = a.ui
        targets.clear()
        val s = a.snap
        if (s == null || s.lanes.isEmpty()) {
            val (title, detail) = if (s != null) {
                "No network interfaces available" to "Connect to a network, then refresh to see available routes."
            } else {
                "Reading your network" to "The available interfaces and routed applications will appear here."
            }
            return ui.panel().apply {
                setPadding(ui.dp(25), ui.dp(25), ui.dp(25), ui.dp(25))
                addView(ui.copy(title, 18f, 650, Tone.TEXT))
                addView(ui.copy(detail, 14f, 450, Tone.MUTED).apply { setPadding(0, ui.dp(7), 0, 0) })
            }
        }
        val list = ui.col(gap = 11).apply {
            addView(ui.sectionHead("Interfaces", Words.count(s)), ui.fill())
            addView(defaultCard(a, s), ui.fill())
            for (lane in s.lanes) addView(card(a, s, lane), ui.fill())
        }
        if (!a.wide) return list
        val details = ui.col(gap = 11).apply {
            addView(ui.copy("Details", 17f, 690, Tone.TEXT).apply { isAccessibilityHeading = true })
            val sel = a.selection ?: s.lanes.firstOrNull()?.let { Selection.Lane(it.name) }
            sel?.let { DetailsView.build(a, it) }?.let { addView(it, ui.fill()) }
        }
        return ui.row().apply {
            gravity = Gravity.TOP
            addView(list, ui.weighted())
            addView(details, LinearLayout.LayoutParams(ui.dp(304), ViewGroup.LayoutParams.WRAP_CONTENT).apply { leftMargin = ui.dp(19) })
        }
    }

    // ---- cards ---------------------------------------------------------------------------------

    /** A card: header strip in the network's colour, rows below, and the 2 dp drop frame on top. */
    private fun shell(a: MainActivity, stripe: Int, header: View, rows: List<View>): Pair<FrameLayout, View> {
        val ui = a.ui
        val panel = ui.panel()
        val head = ui.row().apply {
            // Material You: the tinted circle carries the network colour; no stripe.
            if (!ui.p.material) addView(View(a).apply { setBackgroundColor(stripe) }, LinearLayout.LayoutParams(ui.dp(2), ViewGroup.LayoutParams.MATCH_PARENT))
            addView(header, ui.weighted())
        }
        panel.addView(head, ui.fill())
        for (r in rows) {
            panel.addView(ui.rule())
            panel.addView(r, ui.fill())
        }
        val frame = View(a).apply {
            visibility = View.GONE
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }
        val card = ui.cardFrame().apply {
            addView(panel, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
            addView(frame, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        }
        return card to frame
    }

    private fun headerRow(a: MainActivity, selected: Boolean): LinearLayout {
        val ui = a.ui
        return ui.row(gap = 10).apply {
            minimumHeight = ui.dp(59)
            setPadding(ui.dp(12), ui.dp(8), ui.dp(12), ui.dp(8))
            background = ui.pressedBg(ui.rect(if (selected) ui.p.active else ui.p.panel, 0f), ui.p.hover)
        }
    }

    /** "↓ 8.4 MB/s  ↑ 740 kB/s" in mono, kept current by the rate updaters. */
    private fun ratesLine(a: MainActivity, rates: (Snap) -> Rates?, extra: ((Snap) -> String?)? = null): View {
        val ui = a.ui
        val down = ui.mono("", 11.5f, Tone.TEXT)
        val up = ui.mono("", 11.5f, Tone.MUTED)
        val ip = ui.mono("", 11.5f, Tone.MUTED)
        val update = { s: Snap ->
            val r = rates(s)
            down.text = "↓ ${Words.rate(r?.down)}"
            up.text = "↑ ${Words.rate(r?.up)}"
            val e = extra?.invoke(s)
            ip.text = e ?: ""
            ip.visibility = if (e == null) View.GONE else View.VISIBLE
        }
        a.snap?.let(update)
        a.rateUpdaters.add(update)
        return ui.row(gap = 12).apply {
            addView(down)
            addView(up)
            addView(ip)
        }
    }

    private fun defaultCard(a: MainActivity, s: Snap): View {
        val ui = a.ui
        val lane = s.defaultLane(a.lastDefault)
        val header = headerRow(a, false)
        header.addView(ui.mark(Glyph.HOME, Tone.MUTED, false))
        val hint = ui.copy("", 12f, 650, Tone.FOCUS).apply { visibility = View.GONE }
        val sub = ui.mono(lane?.let { Words.subtitle(it) } ?: "No connection", 11f, Tone.MUTED).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END }
        header.addView(ui.col(gap = 2).apply {
            addView(ui.copy("Default network", 16f, 700, Tone.TEXT))
            addView(sub)
            addView(hint)
        }, ui.weighted())
        header.contentDescription = "Default network, ${lane?.title ?: "no connection"}. Apps without a route use it."
        lane?.let { l -> header.setOnClickListener { a.select(Selection.Lane(l.name)) } }
        val note = ui.quietRow("Apps without a route use this network. Drop an app here to remove its route.")
        val (card, frame) = shell(a, ui.p.muted, header, listOf(note))
        targets[DEFAULT] = DropTarget(frame, hint, listOf(sub))
        card.setOnDragListener { v, e -> onDrag(a, v, e, DEFAULT) }
        return card
    }

    private fun card(a: MainActivity, s: Snap, lane: Lane): View {
        val ui = a.ui
        val tone = Words.routeTone(lane)
        val (state, stateTone) = Words.laneState(lane)
        val selected = a.selection == Selection.Lane(lane.name)
        val header = headerRow(a, selected && a.wide)
        header.addView(ui.mark(Words.glyph(lane), tone, false))
        val hint = ui.copy("", 12f, 650, Tone.FOCUS).apply { visibility = View.GONE; maxLines = 1 }
        val text = ui.col(gap = 2)
        text.addView(ui.copy(Words.kind(lane), 16f, 700, Tone.TEXT))
        text.addView(ui.mono(Words.subtitle(lane), 11f, Tone.MUTED).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END })
        val rates = ratesLine(a, { it.lane(lane.name)?.rates }, { _ -> a.publicIps[lane.name]?.let { "IP $it" } })
        val hide = ArrayList<View>()
        if (a.wide) {
            header.addView(text, ui.weighted())
            header.addView(rates)
            header.addView(hint)
            hide.add(rates)
        } else {
            if (lane.rates != null || a.publicIps.containsKey(lane.name)) {
                text.addView(rates)
                hide.add(rates)
            }
            text.addView(hint)
            header.addView(text, ui.weighted())
        }
        header.addView(ui.badge(state, stateTone))
        header.contentDescription = "${Words.kind(lane)} ${Words.subtitle(lane)}. $state"
        header.setOnClickListener { a.select(Selection.Lane(lane.name)) }

        val rows = ArrayList<View>()
        val routes = s.routesOn(lane.name)
        val jobs = a.jobs.filter { it.iface == lane.name }
        lane.reason?.let { rows.add(ui.quietRow(it, ui.p.amber)) }
        if (routes.isEmpty() && jobs.isEmpty()) {
            rows.add(ui.quietRow("No apps routed through this interface"))
        }
        for (r in routes) rows.add(appRow(a, s, r, lane))
        for (j in jobs) rows.add(jobRow(a, j, tone))
        if (lane.routable) rows.add(addRow(a, lane))
        val (card, frame) = shell(a, ui.p[tone], header, rows)
        targets[lane.name] = DropTarget(frame, hint, hide)
        card.setOnDragListener { v, e -> onDrag(a, v, e, lane.name) }
        return card
    }

    private fun addRow(a: MainActivity, lane: Lane): View {
        val ui = a.ui
        return ui.copy("+  Add app", 13f, 600, Tone.FOCUS).apply {
            gravity = Gravity.CENTER_VERTICAL
            minHeight = ui.dp(48)
            setPadding(ui.dp(14), 0, ui.dp(14), 0)
            background = ui.pressedBg(ui.rect(ui.p.panel, 0f), ui.p.hover)
            contentDescription = "Add app to ${lane.title}"
            ui.asButton(this)
            setOnClickListener { Overlays.addApp(a, lane.name) }
        }
    }

    // ---- rows ----------------------------------------------------------------------------------

    /** An app's status on its card, as on the desktop: work or an error on the row first. */
    fun status(a: MainActivity, s: Snap, r: Route): Pair<String, Int> {
        val p = a.ui.p
        a.rowErrors[r.key]?.let { return it to p.amber }
        val lane = s.lane(r.iface)
        if (Words.routeStatus(r) == "waiting" && s.engine.vpnMessage != null) {
            return (if (s.engine.vpnStarting) "Starting…" else "Waiting: VPN is off") to
                (if (s.engine.vpnStarting) p.faint else p.amber)
        }
        return Words.status(r, s.laneTitle(r.iface)) to p[Words.statusTone(r, lane)]
    }

    /** The one button a row shows when it needs a hand: Retry, or Restore now while it waits. */
    fun fix(a: MainActivity, r: Route): View? {
        val ui = a.ui
        val idle = a.busy == null
        if (a.rowErrors.containsKey(r.key)) return ui.button("Retry", enabled = idle) { a.retry(r) }
        val engine = a.snap?.engine
        if (engine?.vpnMessage != null && Words.routeStatus(r) == "waiting") {
            val label = if (a.snap?.let { a.noConsent(it) } == true) "Allow" else "Turn on"
            return if (engine.vpnStarting) null else ui.button(label, enabled = idle) { a.turnOnVpn() }
        }
        return when (Words.routeStatus(r)) {
            "failed" -> ui.button("Retry", enabled = idle) { a.retry(r) }
            "waiting" -> ui.button("Restore now", enabled = idle) {
                a.run("restore_now", org.json.JSONObject().put("iface", r.iface))
            }
            else -> null
        }
    }

    private fun appRow(a: MainActivity, s: Snap, r: Route, lane: Lane): View {
        val ui = a.ui
        val tone = Words.routeTone(lane)
        val (word, color) = status(a, s, r)
        val selected = a.wide && a.selection == Selection.App(r.key)
        val fix = fix(a, r)
        // Narrow screens: the row's button goes under the name and status instead of squeezing the name.
        val stacked = fix != null && !a.wide
        val top = ui.row(gap = 9).apply {
            minimumHeight = ui.dp(52)
            setPadding(ui.dp(14), 0, ui.dp(2), 0)
        }
        top.addView(ui.appIcon(a.icon(r.app, ui.dp(21)), tone, 26))
        top.addView(ui.copy(r.name, 14f, 630, Tone.TEXT).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END }, ui.weighted())
        top.addView(ui.copy(word, 12f, 600, color).apply {
            maxLines = 1
            ellipsize = android.text.TextUtils.TruncateAt.END
            maxWidth = ui.dp(if (a.wide) 280 else 150)
        })
        if (fix != null && !stacked) top.addView(fix)
        top.addView(ui.iconButton(R.drawable.ic_more, "More for ${r.name}", ui.p.faint) { v -> Overlays.rowMenu(a, v, r) })
        val line: LinearLayout = if (stacked) {
            ui.col().apply {
                addView(top, ui.fill())
                // Lined up with the name (14 dp edge + 26 dp icon + 9 dp gap).
                addView(ui.row().apply {
                    setPadding(ui.dp(49), 0, ui.dp(14), ui.dp(6))
                    addView(fix)
                }, ui.fill())
            }
        } else top
        line.background = ui.pressedBg(ui.rect(if (selected) ui.p.active else ui.p.panel, 0f), ui.p.hover)
        line.contentDescription = "${r.name}, $word"
        line.setOnClickListener { a.select(Selection.App(r.key)) }
        line.setOnLongClickListener { v -> startDrag(a, v, r) }
        line.accessibilityDelegate = object : View.AccessibilityDelegate() {
            override fun onInitializeAccessibilityNodeInfo(host: View, info: android.view.accessibility.AccessibilityNodeInfo) {
                super.onInitializeAccessibilityNodeInfo(host, info)
                info.addAction(android.view.accessibility.AccessibilityNodeInfo.AccessibilityAction(
                    android.view.accessibility.AccessibilityNodeInfo.ACTION_CLICK, "Show details"))
                info.addAction(android.view.accessibility.AccessibilityNodeInfo.AccessibilityAction(
                    android.view.accessibility.AccessibilityNodeInfo.ACTION_LONG_CLICK, "Drag to another network"))
            }
        }
        if (a.dragKey == r.key) line.alpha = 0.45f
        return line
    }

    private fun jobRow(a: MainActivity, j: Job, tone: Tone): View {
        val ui = a.ui
        val top = ui.row(gap = 9).apply {
            minimumHeight = ui.dp(52)
            setPadding(ui.dp(14), 0, ui.dp(8), 0)
            setBackgroundColor(ui.p.panel)
        }
        val (word, color) = if (j.failed != null) "Failed: ${j.failed}" to ui.p.amber else "Starting…" to ui.p.faint
        top.addView(ui.appIcon(a.icon(j.app, ui.dp(21)), tone, 26))
        top.addView(ui.copy(j.name, 14f, 630, Tone.TEXT).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END }, ui.weighted())
        top.addView(ui.copy(word, 12f, 600, color).apply { maxLines = 2; maxWidth = ui.dp(if (a.wide) 280 else 140) })
        var line: LinearLayout = top
        if (j.failed != null) {
            val retry = ui.button("Retry", enabled = a.busy == null) {
                a.jobs.remove(j)
                a.route(j.app, j.name, j.iface)
            }
            val dismiss = ui.button("Dismiss") {
                a.jobs.remove(j)
                a.render()
            }
            if (a.wide) {
                top.addView(retry)
                top.addView(dismiss)
            } else {
                // Narrow screens: the buttons go under the name and status (as on app rows).
                line = ui.col().apply {
                    setBackgroundColor(ui.p.panel)
                    addView(top, ui.fill())
                    addView(ui.row(gap = 7).apply {
                        setPadding(ui.dp(49), 0, ui.dp(14), ui.dp(6))
                        addView(retry)
                        addView(dismiss)
                    }, ui.fill())
                }
            }
        }
        line.contentDescription = "${j.name}, $word"
        return line
    }

    // ---- drag and drop -------------------------------------------------------------------------

    private fun startDrag(a: MainActivity, row: View, r: Route): Boolean {
        if (a.busy != null) return false
        a.dragKey = r.key
        row.alpha = 0.45f
        val started = row.startDragAndDrop(ClipData.newPlainText("route", r.key), View.DragShadowBuilder(row), r.key, 0)
        if (!started) {
            a.dragKey = null
            row.alpha = 1f
        }
        return started
    }

    /** Whether dropping the dragged app here works, and what the card says meanwhile. */
    private fun hintFor(a: MainActivity, target: String): Pair<String, Boolean>? {
        val s = a.snap ?: return null
        val r = a.dragKey?.let { s.route(it) } ?: return null
        if (target == DEFAULT) return "Drop to remove the route for ${r.name}" to true
        if (target == r.iface) return null
        val lane = s.lane(target) ?: return null
        return if (lane.routable) "Drop to move ${r.name} here" to true else "Not connected" to false
    }

    private fun show(a: MainActivity, target: String, on: Boolean) {
        val t = targets[target] ?: return
        val hint = if (on) hintFor(a, target) else null
        if (hint == null) {
            t.frame.visibility = View.GONE
            t.hint.visibility = View.GONE
            t.hide.forEach { it.visibility = View.VISIBLE }
            return
        }
        val color = if (hint.second) a.ui.p.accent else a.ui.p.amber
        t.frame.background = a.ui.rect(0, if (a.ui.p.material) CARD_RADIUS else 7f, color, 2f)
        t.frame.visibility = View.VISIBLE
        t.hint.text = hint.first
        t.hint.setTextColor(if (hint.second) a.ui.p.focus else a.ui.p.amber)
        t.hint.visibility = View.VISIBLE
        t.hide.forEach { it.visibility = View.GONE }
    }

    private fun onDrag(a: MainActivity, v: View, e: DragEvent, target: String): Boolean {
        when (e.action) {
            DragEvent.ACTION_DRAG_STARTED -> return e.localState is String
            DragEvent.ACTION_DRAG_ENTERED -> show(a, target, true)
            DragEvent.ACTION_DRAG_EXITED -> show(a, target, false)
            DragEvent.ACTION_DRAG_LOCATION -> autoScroll(v, e.y)
            DragEvent.ACTION_DROP -> {
                show(a, target, false)
                val hint = hintFor(a, target) ?: return false
                if (!hint.second) return false
                val r = a.snap?.route(e.localState as String) ?: return false
                // Run after the drag ends, so the screen can rebuild.
                v.post {
                    if (target == DEFAULT) a.removeRoute(r) else a.move(r, target)
                }
                return true
            }
            DragEvent.ACTION_DRAG_ENDED -> {
                show(a, target, false)
                if (a.dragKey != null) {
                    a.dragKey = null
                    v.post { a.render() }
                }
            }
        }
        return true
    }

    /** Scrolls the page while a drag is near its top or bottom edge. */
    private fun autoScroll(v: View, y: Float) {
        var parent = v.parent
        while (parent != null && parent !is ScrollView) parent = parent.parent
        val scroll = parent as? ScrollView ?: return
        val at = IntArray(2)
        v.getLocationInWindow(at)
        val top = IntArray(2)
        scroll.getLocationInWindow(top)
        val inScroll = at[1] - top[1] + y
        val edge = scroll.height * 0.15f
        val step = (scroll.resources.displayMetrics.density * 14).toInt()
        when {
            inScroll < edge -> scroll.scrollBy(0, -step)
            inScroll > scroll.height - edge -> scroll.scrollBy(0, step)
        }
    }

    /** The page itself takes drag events between cards, only to scroll. */
    fun autoScrollTarget(a: MainActivity, scroll: ScrollView) {
        scroll.setOnDragListener { v, e ->
            when (e.action) {
                DragEvent.ACTION_DRAG_STARTED -> e.localState is String
                DragEvent.ACTION_DRAG_LOCATION -> {
                    val edge = v.height * 0.15f
                    val step = (v.resources.displayMetrics.density * 14).toInt()
                    if (e.y < edge) v.scrollBy(0, -step) else if (e.y > v.height - edge) v.scrollBy(0, step)
                    true
                }
                DragEvent.ACTION_DRAG_ENDED -> {
                    if (a.dragKey != null) {
                        a.dragKey = null
                        v.post { a.render() }
                    }
                    true
                }
                else -> true
            }
        }
    }
}
