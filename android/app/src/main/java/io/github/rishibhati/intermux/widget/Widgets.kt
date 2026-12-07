package io.github.rishibhati.intermux.widget

import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.util.SizeF
import android.view.View
import android.widget.RemoteViews
import androidx.core.widget.RemoteViewsCompat
import io.github.rishibhati.intermux.Core
import io.github.rishibhati.intermux.R
import io.github.rishibhati.intermux.ui.Tone
import io.github.rishibhati.intermux.ui.Words
import io.github.rishibhati.intermux.vpn.VpnConsent
import org.json.JSONObject

/** A size in dp. Pure, so the size tables are testable on the JVM. */
data class Dp(val w: Float, val h: Float) {
    val area: Float get() = w * h
}

/** What the board draws at one size. */
data class BoardSpec(val kind: Kind, val rows: Int = 0, val icons: Boolean = false) {
    enum class Kind { STATUS, STRIP, LANES, LIST }
}

/** App switch: how many lane buttons fit, and whether "Default" does. 0 lanes = the 1x1 icon. */
data class SwitchSpec(val lanes: Int, val withDefault: Boolean)

object Sizes {
    val BOARD: List<Pair<Dp, BoardSpec>> = listOf(
        Dp(40f, 40f) to BoardSpec(BoardSpec.Kind.STATUS),
        Dp(110f, 150f) to BoardSpec(BoardSpec.Kind.LANES, rows = 2),
        Dp(110f, 205f) to BoardSpec(BoardSpec.Kind.LANES, rows = 3),
        Dp(230f, 40f) to BoardSpec(BoardSpec.Kind.STRIP),
        Dp(230f, 150f) to BoardSpec(BoardSpec.Kind.LANES, rows = 2, icons = true),
        Dp(230f, 205f) to BoardSpec(BoardSpec.Kind.LANES, rows = 3, icons = true),
        Dp(230f, 270f) to BoardSpec(BoardSpec.Kind.LIST, icons = true),
    )

    val SWITCH: List<Pair<Dp, SwitchSpec>> = listOf(
        Dp(40f, 40f) to SwitchSpec(0, false),
        Dp(150f, 40f) to SwitchSpec(2, false),
        Dp(220f, 40f) to SwitchSpec(2, true),
        Dp(290f, 40f) to SwitchSpec(3, true),
        Dp(360f, 40f) to SwitchSpec(4, true),
    )

    /** Data SIM: waiting apps' icons in the chips from about 3x1. */
    val SIM: List<Pair<Dp, Boolean>> = listOf(Dp(40f, 40f) to false, Dp(230f, 40f) to true)

    /** As Android 12 picks a responsive layout: the largest that fits, else the smallest. */
    fun <T> pick(table: List<Pair<Dp, T>>, w: Float, h: Float): T =
        (table.filter { it.first.w <= w && it.first.h <= h }.maxByOrNull { it.first.area }
            ?: table.minBy { it.first.area }).second
}

/** Builds and pushes the widgets' views. Works with or without InterMux's engine running. */
object Widgets {
    fun boardIds(c: Context): IntArray = ids(c, BoardWidget::class.java)
    fun switchIds(c: Context): IntArray = ids(c, AppSwitchWidget::class.java)
    fun simIds(c: Context): IntArray = ids(c, DataSimWidget::class.java)

    private fun ids(c: Context, cls: Class<*>): IntArray =
        runCatching { AppWidgetManager.getInstance(c).getAppWidgetIds(ComponentName(c, cls)) }.getOrNull() ?: IntArray(0)

    fun anyPlaced(c: Context): Boolean = boardIds(c).isNotEmpty() || switchIds(c).isNotEmpty() || simIds(c).isNotEmpty()

    /**
     * The model to draw now: the live one while the engine runs, else the saved copy as "Last known"
     * (with no engine process InterMux's VPN cannot be up).
     */
    fun currentModel(c: Context): WidgetModel {
        Core.peek()?.widgets?.model?.let { return it }
        val consent = VpnConsent.missing(c)
        val saved = WidgetStore.load(c) ?: return WidgetModel.build(JSONObject(), consentMissing = consent)
        return WidgetModel.build(saved.snapshot, lastKnown = true, consentMissing = consent, rememberedDefault = saved.defaultLane)
    }

    fun renderAll(c: Context, m: WidgetModel) {
        val mgr = AppWidgetManager.getInstance(c)
        val r = Renderer(c, m)
        for (id in boardIds(c)) runCatching { mgr.updateAppWidget(id, r.board(mgr, id)) }
        for (id in switchIds(c)) runCatching { mgr.updateAppWidget(id, r.switch(mgr, id)) }
        for (id in simIds(c)) runCatching { mgr.updateAppWidget(id, r.sim(mgr, id)) }
    }

    /**
     * Debug builds only: an `APPWIDGET_UPDATE` broadcast without widget ids (as `adb shell am
     * broadcast` sends it) redraws every widget of that provider, so a tester can see the
     * dead-process ("Last known") drawing on demand. True when it handled the intent.
     */
    fun redrawAllForDebug(c: Context, intent: Intent, which: Class<*>): Boolean {
        if (intent.action != AppWidgetManager.ACTION_APPWIDGET_UPDATE) return false
        if (intent.hasExtra(AppWidgetManager.EXTRA_APPWIDGET_IDS)) return false
        if (c.applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE == 0) return false
        update(c, which, ids(c, which))
        return true
    }

    /** A provider callback: draw these widgets now, and let a running engine refresh them. */
    fun update(c: Context, which: Class<*>, ids: IntArray) {
        val mgr = AppWidgetManager.getInstance(c)
        val r = Renderer(c, currentModel(c))
        for (id in ids) runCatching {
            val views = when (which) {
                BoardWidget::class.java -> r.board(mgr, id)
                AppSwitchWidget::class.java -> r.switch(mgr, id)
                else -> r.sim(mgr, id)
            }
            mgr.updateAppWidget(id, views)
        }
        Core.peek()?.widgets?.poke()
    }
}

/** One render pass over one model (app icon URIs are looked up once per pass). */
private class Renderer(private val c: Context, private val m: WidgetModel) {
    private val skin = WidgetSkin.of(c)
    private val icons = HashMap<String, Uri?>()

    private fun icon(pkg: String): Uri? = icons.getOrPut(pkg) { WidgetStore.iconUri(c, pkg) }

    // ---- colours: resources on Android 12+, so the launcher follows light and dark itself ----

    private fun text(rv: RemoteViews, id: Int, tone: Tone) {
        if (Build.VERSION.SDK_INT >= 31) rv.setColorStateList(id, "setTextColor", skin.color(tone))
        else rv.setTextColor(id, c.getColor(skin.color(tone)))
    }

    private fun tint(rv: RemoteViews, id: Int, tone: Tone) {
        if (Build.VERSION.SDK_INT >= 31) rv.setColorStateList(id, "setImageTintList", skin.color(tone))
        else rv.setInt(id, "setColorFilter", c.getColor(skin.color(tone)))
    }

    private fun shown(rv: RemoteViews, id: Int, on: Boolean) = rv.setViewVisibility(id, if (on) View.VISIBLE else View.GONE)

    private fun image(rv: RemoteViews, id: Int, pkg: String) {
        val uri = icon(pkg)
        if (uri != null) rv.setImageViewUri(id, uri) else rv.setImageViewResource(id, R.drawable.ic_app)
    }

    private fun <T> responsive(mgr: AppWidgetManager, id: Int, table: List<Pair<Dp, T>>, make: (T) -> RemoteViews): RemoteViews {
        if (Build.VERSION.SDK_INT >= 31) {
            val map = LinkedHashMap<SizeF, RemoteViews>()
            for ((dp, spec) in table) map[SizeF(dp.w, dp.h)] = make(spec)
            return RemoteViews(map)
        }
        // Android 10 and 11: the portrait size the launcher reports (redrawn on each resize).
        val o = mgr.getAppWidgetOptions(id)
        val w = o.getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH).toFloat()
        val h = o.getInt(AppWidgetManager.OPTION_APPWIDGET_MAX_HEIGHT).toFloat()
        if (w <= 0f || h <= 0f) return make(Sizes.pick(table, 250f, 110f))
        return make(Sizes.pick(table, w, h))
    }

    private fun rate(d: Double?, u: Double?) = "↓ ${Words.rate(d)}  ↑ ${Words.rate(u)}"

    // ---- Network board -----------------------------------------------------------------------

    fun board(mgr: AppWidgetManager, id: Int): RemoteViews = responsive(mgr, id, Sizes.BOARD) { spec ->
        when (spec.kind) {
            BoardSpec.Kind.STATUS -> status(id)
            BoardSpec.Kind.STRIP -> strip(id)
            BoardSpec.Kind.LANES -> lanes(id, spec)
            BoardSpec.Kind.LIST -> list(id)
        }
    }

    private val titleTone: Tone get() = if (m.vpnBlocked) Tone.AMBER else Tone.TEXT

    private fun actionLabel(short: Boolean): String? = when (m.action) {
        HeadAction.TURN_ON -> "Turn on"
        HeadAction.ALLOW -> "Allow"
        HeadAction.ROUTE -> if (short) "Route an app" else "+ Route an app"
        null -> null
    }

    private fun actionWords(): String = when (m.action) {
        HeadAction.TURN_ON -> "Turn on InterMux's VPN"
        HeadAction.ALLOW -> "Allow InterMux's VPN"
        HeadAction.ROUTE -> "Route an app"
        null -> ""
    }

    private fun actionIntent(id: Int) = when (m.action) {
        HeadAction.TURN_ON -> Links.widgetOp(c, "board/$id/on", Links.OP_TURN_ON)
        HeadAction.ALLOW -> Links.open(c, "board/$id/allow", action = Links.DO_CONSENT)
        HeadAction.ROUTE -> Links.open(c, "board/$id/route", action = Links.DO_ROUTE)
        null -> null
    }

    /** Title, line and button of the status, lanes and list sizes (same view ids). */
    private fun header(rv: RemoteViews, id: Int, short: Boolean) {
        rv.setTextViewText(R.id.title, m.title)
        text(rv, R.id.title, titleTone)
        val totals = m.totalRates()
        val sub = when {
            short && totals != null -> rate(totals.first, totals.second)
            short -> m.subShort
            else -> m.sub
        }
        rv.setTextViewText(R.id.sub, sub)
        val open = Links.open(c, "board/$id/head")
        rv.setOnClickPendingIntent(R.id.head, open)
        rv.setContentDescription(R.id.head, "${m.title}. $sub. Opens InterMux")
        val label = actionLabel(short)
        shown(rv, R.id.action, label != null)
        if (label != null) {
            rv.setTextViewText(R.id.action, label)
            rv.setContentDescription(R.id.action, actionWords())
            actionIntent(id)?.let { rv.setOnClickPendingIntent(R.id.action, it) }
        }
    }

    private fun status(id: Int): RemoteViews = RemoteViews(c.packageName, skin.boardStatus).also { rv ->
        header(rv, id, short = true)
        rv.setOnClickPendingIntent(android.R.id.background, Links.open(c, "board/$id/bg"))
    }

    private fun strip(id: Int): RemoteViews = RemoteViews(c.packageName, skin.boardStrip).also { rv ->
        val word = when (m.head) {
            Head.ROUTING -> "On"
            Head.OFF -> "VPN off"
            Head.STARTING -> "Starting"
            Head.CONSENT -> "Allow"
            Head.OTHER_VPN -> "Other VPN"
            Head.NO_ROUTES -> "No routes"
        }
        rv.setTextViewText(R.id.title, word)
        text(rv, R.id.title, titleTone)
        rv.setOnClickPendingIntent(R.id.head, actionIntent(id) ?: Links.open(c, "board/$id/head"))
        rv.setContentDescription(R.id.head, "${m.title}. ${m.sub}." + (actionWords().takeIf { it.isNotEmpty() }?.let { " $it" } ?: " Opens InterMux"))
        rv.removeAllViews(R.id.segs)
        for (lane in m.lanes.take(4)) {
            val seg = RemoteViews(c.packageName, skin.stripSeg)
            seg.setImageViewResource(R.id.glyph, WidgetSkin.glyph(lane.glyph))
            tint(seg, R.id.glyph, lane.tone)
            seg.setTextViewText(R.id.name, lane.short)
            text(seg, R.id.name, if (lane.problem != null) Tone.AMBER else Tone.TEXT)
            val n = lane.apps.size
            val line = when {
                m.ratesOn && lane.down != null -> "↓ ${Words.rate(lane.down)}"
                lane.problem != null && n == 0 -> lane.problem
                else -> if (n == 1) "1 app" else "$n apps"
            }
            seg.setTextViewText(R.id.line, line)
            seg.setOnClickPendingIntent(R.id.seg, Links.open(c, "board/$id/lane/${lane.name}", lane = lane.name))
            seg.setContentDescription(R.id.seg, "${lane.title}, ${lane.line}, $line. Opens the network")
            rv.addView(R.id.segs, seg)
        }
    }

    private fun lanes(id: Int, spec: BoardSpec): RemoteViews = RemoteViews(c.packageName, skin.boardLanes).also { rv ->
        header(rv, id, short = false)
        rv.removeAllViews(R.id.lanes)
        val rows = m.lanes.take(spec.rows)
        for (lane in rows) rv.addView(R.id.lanes, laneRow(id, lane, spec.icons))
        val more = m.lanes.size - rows.size
        shown(rv, R.id.more, more > 0)
        if (more > 0) rv.setTextViewText(R.id.more, if (more == 1) "+1 more network" else "+$more more networks")
    }

    private fun laneRow(id: Int, lane: WLane, icons: Boolean): RemoteViews {
        val row = RemoteViews(c.packageName, skin.laneRow)
        tint(row, R.id.bar, lane.tone)
        row.setImageViewResource(R.id.glyph, WidgetSkin.glyph(lane.glyph))
        tint(row, R.id.glyph, lane.tone)
        row.setTextViewText(R.id.name, lane.title)
        row.setTextViewText(R.id.line, lane.line)
        text(row, R.id.line, lane.lineTone)
        shown(row, R.id.rate, m.ratesOn)
        if (m.ratesOn) row.setTextViewText(R.id.rate, rate(lane.down, lane.up))
        row.removeAllViews(R.id.icons)
        val n = lane.apps.size
        if (icons) {
            val max = if (n > 5) 4 else 5
            for (app in lane.apps.take(max)) {
                val chip = RemoteViews(c.packageName, skin.appIcon)
                image(chip, R.id.icon, app.pkg)
                val waiting = app.status != "routed"
                shown(chip, R.id.badge, waiting)
                if (waiting) chip.setFloat(R.id.icon, "setAlpha", 0.62f)
                chip.setOnClickPendingIntent(R.id.icon, Links.open(c, "board/$id/app/${app.lane}/${app.pkg}", lane = app.lane, app = app.pkg))
                chip.setContentDescription(R.id.icon, "${app.name}, ${app.word}. Opens details")
                row.addView(R.id.icons, chip)
            }
            shown(row, R.id.count, n > max)
            if (n > max) row.setTextViewText(R.id.count, "+${n - max}")
        } else {
            shown(row, R.id.count, n > 0)
            if (n > 0) row.setTextViewText(R.id.count, if (n == 1) "1 app" else "$n apps")
        }
        row.setOnClickPendingIntent(R.id.row, Links.open(c, "board/$id/lane/${lane.name}", lane = lane.name))
        val apps = if (n == 0) "no apps" else lane.apps.joinToString(", ") { "${it.name} ${it.word}" }
        row.setContentDescription(R.id.row, "${lane.title}, ${lane.line}, $apps. Opens the network")
        return row
    }

    private fun list(id: Int): RemoteViews = RemoteViews(c.packageName, skin.boardList).also { rv ->
        header(rv, id, short = false)
        val items = RemoteViewsCompat.RemoteCollectionItems.Builder().setHasStableIds(true).setViewTypeCount(3)
        for (lane in m.lanes) {
            val head = RemoteViews(c.packageName, skin.listLane)
            head.setImageViewResource(R.id.glyph, WidgetSkin.glyph(lane.glyph))
            tint(head, R.id.glyph, lane.tone)
            head.setTextViewText(R.id.name, lane.title)
            head.setTextViewText(R.id.badge, "● ${lane.badge}")
            text(head, R.id.badge, lane.badgeTone)
            shown(head, R.id.rate, m.ratesOn)
            if (m.ratesOn) head.setTextViewText(R.id.rate, rate(lane.down, lane.up))
            head.setOnClickFillInIntent(R.id.row, Intent().putExtra(Links.EXTRA_LANE, lane.name))
            head.setContentDescription(R.id.row, "${lane.title}, ${lane.badge}. Opens the network")
            items.addItem("lane:${lane.name}".hashCode().toLong(), head)
            if (lane.problem != null && lane.reason != null) {
                val note = RemoteViews(c.packageName, skin.listNote)
                note.setTextViewText(R.id.note, lane.reason)
                items.addItem("note:${lane.name}".hashCode().toLong(), note)
            }
            for (app in lane.apps) {
                val row = RemoteViews(c.packageName, skin.listApp)
                image(row, R.id.icon, app.pkg)
                row.setTextViewText(R.id.name, app.name)
                row.setTextViewText(R.id.word, app.word)
                text(row, R.id.word, app.tone)
                row.setOnClickFillInIntent(R.id.row, Intent().putExtra(Links.EXTRA_LANE, app.lane).putExtra(Links.EXTRA_APP, app.pkg))
                row.setContentDescription(R.id.row, "${app.name}, ${app.word}. Opens details")
                items.addItem("app:${app.lane}:${app.pkg}".hashCode().toLong(), row)
            }
        }
        RemoteViewsCompat.setRemoteAdapter(c, rv, id, R.id.list, items.build())
        rv.setPendingIntentTemplate(R.id.list, Links.openTemplate(c, "board/$id/list"))
    }

    // ---- App switch --------------------------------------------------------------------------

    fun switch(mgr: AppWidgetManager, id: Int): RemoteViews {
        val chosen = WidgetPrefs.switchApp(c, id) ?: pinnedApp(mgr, id)
        if (chosen == null) return placeholder(id, "Choose an app", Links.setup(c, id))
        val (pkg, label) = chosen
        if (!WidgetStore.installed(c, pkg)) {
            return placeholder(id, "App removed", Links.open(c, "switch/$id/removed"))
        }
        val history = WidgetPrefs.history(c, pkg)
        return responsive(mgr, id, Sizes.SWITCH) { spec ->
            if (spec.lanes == 0) switchIcon(id, pkg, label) else switchWide(id, pkg, label, history, spec)
        }
    }

    /** A switch pinned from the app's Details carries its app in the widget options. */
    private fun pinnedApp(mgr: AppWidgetManager, id: Int): Pair<String, String>? {
        val o = mgr.getAppWidgetOptions(id)
        val pkg = o.getString(AppSwitchWidget.OPTION_APP) ?: return null
        val label = o.getString(AppSwitchWidget.OPTION_LABEL) ?: pkg
        WidgetPrefs.setSwitchApp(c, id, pkg, label)
        return pkg to label
    }

    private fun placeholder(id: Int, caption: String, tap: android.app.PendingIntent): RemoteViews =
        RemoteViews(c.packageName, skin.switchIcon).also { rv ->
            rv.setImageViewResource(R.id.icon, R.drawable.ic_app)
            tint(rv, R.id.icon, Tone.FAINT)
            tint(rv, R.id.ring, Tone.FAINT)
            shown(rv, R.id.badge_box, false)
            rv.setTextViewText(R.id.caption, caption)
            text(rv, R.id.caption, Tone.MUTED)
            rv.setOnClickPendingIntent(android.R.id.background, tap)
            rv.setContentDescription(android.R.id.background, "App switch. $caption")
        }

    /** Waiting, not routed: the app's traffic is held (VPN off, lane gone, SIM not in use). */
    private fun waiting(app: WApp?): Boolean = app != null && app.status != "routed"

    private fun switchIcon(id: Int, pkg: String, label: String): RemoteViews = RemoteViews(c.packageName, skin.switchIcon).also { rv ->
        val app = m.app(pkg)
        val lane = app?.let { m.lane(it.lane) }
        val wait = waiting(app)
        image(rv, R.id.icon, pkg)
        tint(rv, R.id.ring, when {
            app == null -> Tone.FAINT
            wait -> Tone.AMBER
            else -> lane?.tone ?: Tone.FAINT
        })
        when {
            app == null -> { rv.setImageViewResource(R.id.badge, R.drawable.ic_g_home); tint(rv, R.id.badge, Tone.FAINT) }
            wait -> { rv.setImageViewResource(R.id.badge, R.drawable.ic_g_pause); tint(rv, R.id.badge, Tone.AMBER) }
            else -> { rv.setImageViewResource(R.id.badge, WidgetSkin.glyph(lane?.glyph ?: io.github.rishibhati.intermux.ui.Glyph.BOTH)); tint(rv, R.id.badge, lane?.tone ?: Tone.FAINT) }
        }
        val caption = when {
            app == null -> "Default"
            wait -> lane?.problem ?: if (m.vpnBlocked) "VPN is off" else if (app.status == "starting") "Starting…" else "Waiting"
            else -> lane?.short ?: app.lane
        }
        rv.setTextViewText(R.id.caption, caption)
        text(rv, R.id.caption, if (wait) Tone.AMBER else Tone.TEXT)
        val name = app?.name ?: label
        val where = if (app == null) "on the default network" else "on ${lane?.title ?: app.lane}" + if (wait) ", ${app.word}" else ""
        val tap = if (m.head == Head.CONSENT) Links.open(c, "switch/$id/allow", action = Links.DO_CONSENT)
        else Links.picker(c, "switch/$id/pick", id, pkg, name, null)
        rv.setOnClickPendingIntent(android.R.id.background, tap)
        rv.setContentDescription(android.R.id.background, "$name, $where. Opens Move to")
    }

    private fun switchWide(id: Int, pkg: String, label: String, history: List<String>, spec: SwitchSpec): RemoteViews =
        RemoteViews(c.packageName, skin.switchWide).also { rv ->
            val view = SwitchModel.view(m, pkg, label, history, spec.lanes)
            val app = view.current
            image(rv, R.id.icon, pkg)
            shown(rv, R.id.badge, waiting(app))
            rv.setTextViewText(R.id.name, view.name)
            rv.setOnClickPendingIntent(R.id.app, Links.open(c, "switch/$id/app", lane = app?.lane, app = pkg))
            rv.setContentDescription(R.id.app, "${view.name}, " + (app?.let { "${m.lane(it.lane)?.title ?: it.lane}, ${it.word}" } ?: "on the default network") + ". Opens details")
            rv.removeAllViews(R.id.buttons)
            for (lane in view.buttons) {
                val selected = app?.lane == lane.name
                rv.addView(R.id.buttons, button(id, pkg, view.name, lane.name, lane.short, lane.title, WidgetSkin.glyph(lane.glyph),
                    if (selected) lane.tone else Tone.FAINT, selected, SwitchModel.buttonWord(m, lane, selected), lane.problem != null))
            }
            if (spec.withDefault) {
                val selected = app == null
                rv.addView(R.id.buttons, button(id, pkg, view.name, "", "Default", "Default network", R.drawable.ic_g_home,
                    Tone.FAINT, selected, null, false))
            }
        }

    private fun button(
        id: Int, pkg: String, name: String, to: String, short: String, title: String, glyph: Int,
        glyphTone: Tone, selected: Boolean, word: String?, problem: Boolean,
    ): RemoteViews = RemoteViews(c.packageName, skin.switchButton).also { b ->
        b.setImageViewResource(R.id.glyph, glyph)
        tint(b, R.id.glyph, glyphTone)
        b.setTextViewText(R.id.name, short)
        text(b, R.id.name, if (selected) Tone.TEXT else Tone.MUTED)
        shown(b, R.id.word, word != null)
        if (word != null) b.setTextViewText(R.id.word, word)
        b.setInt(R.id.button, "setBackgroundResource", when {
            selected -> skin.btnSelected
            problem -> skin.btnWait
            else -> skin.btn
        })
        val key = "switch/$id/to/${to.ifEmpty { "default" }}"
        val tap = when {
            selected -> Links.open(c, key, lane = to.ifEmpty { null }, app = pkg)
            m.head == Head.CONSENT -> Links.open(c, key, action = Links.DO_CONSENT)
            WidgetPrefs.askBeforeMove(c) -> Links.picker(c, key, id, pkg, name, to)
            else -> Links.widgetOp(c, key, Links.OP_SWITCH, pkg, name, to)
        }
        b.setOnClickPendingIntent(R.id.button, tap)
        val state = if (selected) ", selected" else ""
        val extra = word?.let { ", $it" } ?: ""
        b.setContentDescription(R.id.button, if (selected) "$title$state$extra" else "$title$extra. Moves $name here")
    }

    // ---- Data SIM ----------------------------------------------------------------------------

    fun sim(mgr: AppWidgetManager, id: Int): RemoteViews = responsive(mgr, id, Sizes.SIM) { icons -> simViews(id, icons) }

    private fun simViews(id: Int, icons: Boolean): RemoteViews = RemoteViews(c.packageName, skin.sim).also { rv ->
        val sims = m.sims
        rv.setOnClickPendingIntent(R.id.title, Links.open(c, "sim/$id/head"))
        rv.removeAllViews(R.id.chips)
        when (sims.mode) {
            SimMode.NEEDS_PERMISSION -> {
                shown(rv, R.id.note, true)
                rv.setTextViewText(R.id.note, "SIM names are hidden")
                text(rv, R.id.note, Tone.MUTED)
                shown(rv, R.id.action, true)
                rv.setTextViewText(R.id.action, "Show SIM names")
                rv.setOnClickPendingIntent(R.id.action, Links.open(c, "sim/$id/names", action = Links.DO_SIM_NAMES))
                shown(rv, R.id.chips, false)
            }
            SimMode.ONE_SIM -> {
                shown(rv, R.id.note, true)
                rv.setTextViewText(R.id.note, "One SIM in use")
                text(rv, R.id.note, Tone.MUTED)
                shown(rv, R.id.action, false)
                shown(rv, R.id.chips, false)
            }
            SimMode.CHIPS -> {
                shown(rv, R.id.note, m.vpnBlocked)
                if (m.vpnBlocked) {
                    rv.setTextViewText(R.id.note, m.title)
                    text(rv, R.id.note, Tone.AMBER)
                }
                shown(rv, R.id.action, true)
                rv.setTextViewText(R.id.action, "Switch")
                rv.setContentDescription(R.id.action, "Switch the data SIM in Android settings")
                rv.setOnClickPendingIntent(R.id.action, Links.simSettings(c))
                shown(rv, R.id.chips, true)
                for (sim in sims.chips.take(2)) rv.addView(R.id.chips, chip(id, sim, icons))
            }
        }
    }

    private fun chip(id: Int, sim: WSim, icons: Boolean): RemoteViews = RemoteViews(c.packageName, skin.simChip).also { chip ->
        chip.setTextViewText(R.id.name, sim.title)
        val n = sim.waiting.size
        val (word, tone) = when {
            sim.data -> "Data" to Tone.GREEN
            n > 0 -> (if (n == 1) "1 app waiting" else "$n apps waiting") to Tone.AMBER
            else -> "None waiting" to Tone.FAINT
        }
        chip.setTextViewText(R.id.word, word)
        text(chip, R.id.word, tone)
        chip.setInt(R.id.chip, "setBackgroundResource", when {
            sim.data -> skin.btnData
            n > 0 -> skin.btnWait
            else -> skin.btn
        })
        chip.removeAllViews(R.id.icons)
        if (icons) {
            for (app in sim.waiting.take(3)) {
                val i = RemoteViews(c.packageName, skin.smallIcon)
                image(i, R.id.icon, app.pkg)
                chip.addView(R.id.icons, i)
            }
        }
        chip.setOnClickPendingIntent(R.id.chip, Links.open(c, "sim/$id/lane/${sim.lane}", lane = sim.lane))
        val apps = if (n > 0) ": " + sim.waiting.joinToString(", ") { it.name } else ""
        chip.setContentDescription(R.id.chip, "${sim.title}, $word$apps. Opens the network")
    }
}
