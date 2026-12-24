package io.github.rishibhati.intermux.widget

import android.app.Activity
import android.appwidget.AppWidgetManager
import android.content.Intent
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Bundle
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.widget.FrameLayout
import android.widget.LinearLayout
import io.github.rishibhati.intermux.Core
import io.github.rishibhati.intermux.ui.ButtonKind
import io.github.rishibhati.intermux.ui.Glyph
import io.github.rishibhati.intermux.ui.MainActivity
import io.github.rishibhati.intermux.ui.Palette
import io.github.rishibhati.intermux.ui.Tone
import io.github.rishibhati.intermux.ui.Ui
import io.github.rishibhati.intermux.ui.Words
import io.github.rishibhati.intermux.vpn.VpnConsent
import org.json.JSONObject

/**
 * The App switch's sheet over the home screen. Without `EXTRA_TO` it is Move to… (the 1x1 size):
 * every lane the app can use, and Default network. With `EXTRA_TO` it is the prompt before a one-tap
 * move ("Move Video to SIM 2?") with "Don't ask again". It is an activity in front, so a move may
 * start the VPN from here.
 */
class MovePickerActivity : Activity() {
    private lateinit var ui: Ui
    private lateinit var sheet: LinearLayout
    private lateinit var core: Core
    private var pkg = ""
    private var name = ""
    private var to: String? = null
    private var busy = false
    private var dontAsk = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        pkg = intent.getStringExtra(Links.EXTRA_APP).orEmpty()
        if (pkg.isEmpty()) return finish()
        name = intent.getStringExtra(Links.EXTRA_NAME).orEmpty().ifEmpty { pkg }
        to = if (intent.hasExtra(Links.EXTRA_TO)) intent.getStringExtra(Links.EXTRA_TO).orEmpty() else null
        if (VpnConsent.missing(this)) {
            // The consent dialog belongs to the app's own flow (one line, then Android's dialog).
            startActivity(Intent(this, MainActivity::class.java).putExtra(Links.EXTRA_ACTION, Links.DO_CONSENT)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            return finish()
        }
        ui = Ui(this, Palette.of(this))
        core = Core.get(this)
        val root = FrameLayout(this).apply {
            setBackgroundColor(ui.p.scrim)
            setOnClickListener { if (!busy) finish() }
        }
        sheet = ui.col(gap = 4).apply {
            background = GradientDrawable().apply {
                setColor(ui.p.panel)
                val r = ui.dpf(18f)
                cornerRadii = floatArrayOf(r, r, r, r, 0f, 0f, 0f, 0f)
            }
            isClickable = true
            setPadding(ui.dp(16), ui.dp(10), ui.dp(16), ui.dp(12))
        }
        val width = minOf(resources.displayMetrics.widthPixels, ui.dp(560))
        root.addView(sheet, FrameLayout.LayoutParams(width, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL))
        root.setOnApplyWindowInsetsListener { _, insets ->
            val bottom = if (Build.VERSION.SDK_INT >= 30) insets.getInsets(WindowInsets.Type.systemBars()).bottom
            else @Suppress("DEPRECATION") insets.systemWindowInsetBottom
            sheet.setPadding(ui.dp(16), ui.dp(10), ui.dp(16), ui.dp(12) + bottom)
            insets
        }
        setContentView(root)
        sheet.addView(handle())
        sheet.addView(ui.copy("Loading…", 14f, 500, Tone.MUTED).apply { setPadding(0, ui.dp(12), 0, ui.dp(12)) })
        Thread({
            val snap = WidgetOps.snapshot(core)
            runOnUiThread { if (!isFinishing) show(WidgetModel.build(snap ?: JSONObject())) }
        }, "intermux-picker").start()
    }

    private fun handle(): View = FrameLayout(this).apply {
        addView(View(context).apply { background = ui.rect(ui.p.border, 2f) },
            FrameLayout.LayoutParams(ui.dp(36), ui.dp(4), Gravity.CENTER))
        layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ui.dp(14))
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    private fun show(m: WidgetModel) {
        val target = to
        when {
            target == null -> picker(m)
            !WidgetPrefs.askBeforeMove(this) -> go(target)
            else -> confirm(m, target)
        }
    }

    private fun header(title: String, hint: String): View = ui.row(gap = 12).apply {
        setPadding(0, ui.dp(6), 0, ui.dp(10))
        addView(ui.appIcon(core.catalog.icon(pkg, ui.dp(30)), Tone.FOCUS, 40))
        addView(ui.col(gap = 2).apply {
            addView(ui.copy(title, 18f, 700, Tone.TEXT).apply { isAccessibilityHeading = true })
            addView(ui.copy(hint, 12.5f, 450, Tone.MUTED))
        }, ui.weighted())
    }

    /** An app without a route enters the VPN now, and Android ends its open connections whatever the setting says. */
    private fun moveHint(m: WidgetModel): String =
        "Moves are live. " + Words.moveNote(name, reconnect = m.reconnectOnMove || m.app(pkg) == null)

    private fun waitsUntil(lane: WLane): String = when (lane.problem) {
        "Not in use" -> "$name waits until it is the data SIM"
        "Unplugged" -> "$name waits until it is plugged in"
        else -> "$name waits until it is back"
    }

    private fun sub(lane: WLane): Pair<String, Tone> = when {
        lane.problem != null -> "${lane.problem} · ${waitsUntil(lane)}" to Tone.AMBER
        lane.cellular -> "Mobile data · uses your data plan" to Tone.MUTED
        lane.line == "Plugged in" -> "Ethernet · Plugged in" to Tone.MUTED
        else -> "${lane.line} · Connected" to Tone.MUTED
    }

    /** Move to…: the lanes, then Default network. Picking one moves at once (the pick is the choice). */
    private fun picker(m: WidgetModel) {
        sheet.removeViews(1, sheet.childCount - 1)
        val current = m.app(pkg)
        sheet.addView(header("Move $name to…", moveHint(m)), ui.fill())
        val lanes = m.lanes.filter { it.routable || it.name == current?.lane }.sortedBy { it.index }
        if (lanes.isEmpty()) sheet.addView(ui.copy("Connect to a network first.", 13f, 450, Tone.MUTED))
        for (lane in lanes) {
            val (text, tone) = sub(lane)
            sheet.addView(choice(lane.glyph, lane.tone, lane.title, text, tone, current?.lane == lane.name) { go(lane.name) }, ui.fill())
        }
        sheet.addView(choice(Glyph.HOME, Tone.FAINT, "Default network",
            when {
                current == null -> "$name uses it now"
                m.reconnectOnMove -> "Remove the route"
                else -> "Remove the route. Its open connections end."
            }, Tone.MUTED, current == null) { go("") }, ui.fill())
        sheet.addView(ui.row().apply {
            gravity = Gravity.END
            addView(ui.button("Cancel") { finish() })
        }, ui.fill())
    }

    private fun choice(glyph: Glyph, tone: Tone, title: String, sub: String, subTone: Tone, now: Boolean, pick: () -> Unit): View =
        ui.row(gap = 12).apply {
            minimumHeight = ui.dp(58)
            setPadding(ui.dp(10), ui.dp(6), ui.dp(10), ui.dp(6))
            background = ui.pressedBg(ui.rect(if (now) ui.p.active else ui.p.panel, 8f), ui.p.hover)
            addView(ui.mark(glyph, tone, false))
            addView(ui.col(gap = 1).apply {
                addView(ui.copy(title, 15f, 650, Tone.TEXT).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END })
                addView(ui.copy(sub, 12.5f, 450, subTone).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END })
            }, ui.weighted())
            if (now) addView(ui.copy("Now", 12.5f, 500, Tone.MUTED))
            contentDescription = "$title, $sub" + if (now) ", now" else ""
            ui.asButton(this)
            setOnClickListener { if (!busy && !now) pick() }
        }

    /** "Move Video to SIM 2?" with "Don't ask again". */
    private fun confirm(m: WidgetModel, target: String) {
        sheet.removeViews(1, sheet.childCount - 1)
        val lane = m.lane(target)
        if (target.isEmpty()) {
            sheet.addView(header("Move $name to the default network?", "InterMux stops routing $name. It uses the default network."), ui.fill())
        } else {
            val title = lane?.title ?: target
            sheet.addView(header("Move $name to $title?", moveHint(m)), ui.fill())
            lane?.problem?.let { sheet.addView(ui.copy("$title: $it. ${waitsUntil(lane)}.", 13f, 600, Tone.AMBER)) }
            if (lane?.cellular == true && lane.problem == null) {
                sheet.addView(ui.copy("It uses mobile data, which your plan may charge for.", 12.5f, 450, Tone.MUTED))
            }
        }
        val box = FrameLayout(this)
        fun drawBox() {
            box.removeAllViews()
            box.addView(ui.checkbox("Don't ask again", dontAsk) {
                dontAsk = !dontAsk
                drawBox()
            })
        }
        drawBox()
        sheet.addView(box, ui.fill())
        sheet.addView(ui.copy("You can turn the question back on in Settings.", 12f, 450, Tone.FAINT))
        sheet.addView(ui.row(gap = 8).apply {
            gravity = Gravity.END
            setPadding(0, ui.dp(6), 0, 0)
            addView(ui.button("Cancel") { finish() })
            addView(ui.button(if (target.isEmpty()) "Use default" else "Move", ButtonKind.PRIMARY) {
                if (dontAsk) {
                    WidgetPrefs.setAskBeforeMove(this@MovePickerActivity, false)
                    // The widget's buttons now move at once.
                    core.widgets.refreshNow()
                }
                go(target)
            })
        }, ui.fill())
    }

    private fun go(target: String) {
        if (busy) return
        busy = true
        sheet.removeViews(1, sheet.childCount - 1)
        sheet.addView(ui.copy("Moving $name…", 15f, 600, Tone.TEXT).apply { setPadding(0, ui.dp(14), 0, ui.dp(14)) })
        val widgetId = intent.getIntExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID)
        Thread({
            val error = WidgetOps.switchNow(core, pkg, name, target)
            runOnUiThread {
                busy = false
                if (error == null) {
                    if (widgetId != AppWidgetManager.INVALID_APPWIDGET_ID) core.widgets.poke()
                    finish()
                } else {
                    sheet.removeViews(1, sheet.childCount - 1)
                    sheet.addView(ui.copy("$name was not moved", 17f, 700, Tone.TEXT))
                    sheet.addView(ui.copy(error, 13.5f, 500, Tone.AMBER).apply { setPadding(0, ui.dp(4), 0, ui.dp(8)) })
                    sheet.addView(ui.row().apply {
                        gravity = Gravity.END
                        addView(ui.button("Close") { finish() })
                    }, ui.fill())
                }
            }
        }, "intermux-move").start()
    }
}
