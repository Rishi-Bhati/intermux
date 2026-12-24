package io.github.rishibhati.intermux.debug

import android.app.Activity
import android.appwidget.AppWidgetHost
import android.appwidget.AppWidgetHostView
import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.os.Bundle
import android.view.View
import android.view.ViewGroup
import android.widget.ScrollView
import io.github.rishibhati.intermux.ui.Palette
import io.github.rishibhati.intermux.ui.Tone
import io.github.rishibhati.intermux.ui.Ui
import io.github.rishibhati.intermux.widget.AppSwitchWidget
import io.github.rishibhati.intermux.widget.BoardWidget
import io.github.rishibhati.intermux.widget.DataSimWidget
import io.github.rishibhati.intermux.widget.WidgetPrefs

/**
 * Debug builds only, for `android/screens/screens.py`: the real widgets, bound as a launcher binds
 * them, side by side at the sizes that pick each layout. A launcher shows one size at a time and only
 * the sizes of its own grid. Needs `adb shell appwidget grantbind --package <package>` first.
 *
 * Extras: `show` = `boards` or `small` (App switch and Data SIM), `app` and `label` = the App
 * switch's app, `pin` = `sim` to ask the launcher for a Data SIM widget instead.
 */
class WidgetStageActivity : Activity() {
    private lateinit var ui: Ui
    private lateinit var host: AppWidgetHost
    private val manager by lazy { AppWidgetManager.getInstance(this) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (intent.getStringExtra("pin") == "sim") {
            manager.requestPinAppWidget(ComponentName(this, DataSimWidget::class.java), null, null)
            return
        }
        ui = Ui(this, Palette.of(this))
        host = AppWidgetHost(this, HOST_ID).apply { deleteHost() }
        host = AppWidgetHost(this, HOST_ID)
        val flow = ui.flow(gap = 12)
        val pkg = intent.getStringExtra("app").orEmpty()
        val label = intent.getStringExtra("label") ?: pkg
        when (intent.getStringExtra("show")) {
            "small" -> {
                for ((w, h) in SWITCHES) flow.addView(widget(AppSwitchWidget::class.java, w, h) { WidgetPrefs.setSwitchApp(this, it, pkg, label) })
                for ((w, h) in SIMS) flow.addView(widget(DataSimWidget::class.java, w, h) {})
            }
            else -> for ((w, h) in BOARDS) flow.addView(widget(BoardWidget::class.java, w, h) {})
        }
        val scroll = ScrollView(this).apply {
            setBackgroundColor(if (ui.p.dark) 0xFF26364A.toInt() else 0xFF9DB4CC.toInt())
            fitsSystemWindows = true
            addView(ui.padded(flow, 12))
        }
        setContentView(scroll)
    }

    private fun widget(provider: Class<*>, w: Int, h: Int, prepare: (Int) -> Unit): View {
        val id = host.allocateAppWidgetId()
        prepare(id)
        val name = "${provider.simpleName} $w x $h"
        val options = Bundle().apply {
            putInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH, w)
            putInt(AppWidgetManager.OPTION_APPWIDGET_MAX_WIDTH, w)
            putInt(AppWidgetManager.OPTION_APPWIDGET_MIN_HEIGHT, h)
            putInt(AppWidgetManager.OPTION_APPWIDGET_MAX_HEIGHT, h)
        }
        if (!manager.bindAppWidgetIdIfAllowed(id, ComponentName(this, provider), options)) return ui.copy("$name: not bound", 12f, 600, Tone.RED)
        val view: AppWidgetHostView = host.createView(applicationContext, id, manager.getAppWidgetInfo(id))
        view.setPadding(0, 0, 0, 0)
        return ui.col(gap = 3).apply {
            addView(ui.copy(name, 10f, 600, Tone.TEXT))
            addView(view, ui.size(w, h))
            layoutParams = ViewGroup.LayoutParams(ui.dp(w), ViewGroup.LayoutParams.WRAP_CONTENT)
        }
    }

    override fun onStart() {
        super.onStart()
        if (::host.isInitialized) host.startListening()
    }

    override fun onStop() {
        if (::host.isInitialized) host.stopListening()
        super.onStop()
    }

    override fun onDestroy() {
        if (::host.isInitialized && isFinishing) host.deleteHost()
        super.onDestroy()
    }

    private companion object {
        const val HOST_ID = 0x1A7E

        /** Cells as a phone's launcher has them (about 78 x 92 dp); one size for each layout in `Sizes`. */
        val BOARDS = listOf(156 to 92, 330 to 92, 156 to 190, 156 to 290, 330 to 190, 330 to 250, 330 to 390)
        val SWITCHES = listOf(78 to 92, 156 to 92, 236 to 92, 314 to 92, 372 to 92)
        val SIMS = listOf(156 to 92, 314 to 92)
    }
}
