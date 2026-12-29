package io.github.rishibhati.intermux.widget

import android.app.Activity
import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.text.TextUtils
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.widget.BaseAdapter
import android.widget.LinearLayout
import android.widget.ListView
import io.github.rishibhati.intermux.Core
import io.github.rishibhati.intermux.apps.AppCatalog
import io.github.rishibhati.intermux.apps.AppEntry
import io.github.rishibhati.intermux.ui.Palette
import io.github.rishibhati.intermux.ui.Tone
import io.github.rishibhati.intermux.ui.Ui

/** Picks the app for a new App switch (and again on Reconfigure, Android 12 and up). Routed apps first. */
class AppSwitchSetupActivity : Activity() {
    private lateinit var ui: Ui
    private var widgetId = AppWidgetManager.INVALID_APPWIDGET_ID

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        widgetId = Links.widgetId(intent)
        setResult(RESULT_CANCELED, Intent().putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, widgetId))
        // Any app may start this activity: only a widget that is on the home screen and ours has a setup.
        val provider = AppWidgetManager.getInstance(this).getAppWidgetInfo(widgetId)?.provider
        if (provider != ComponentName(this, AppSwitchWidget::class.java)) return finish()
        ui = Ui(this, Palette.of(this))
        window.decorView.setBackgroundColor(ui.p.bg)
        val catalog = Core.peek()?.catalog ?: AppCatalog(this)
        val model = Widgets.currentModel(this)
        val routed = model.lanes.flatMap { l -> l.apps.map { it.pkg to l.title } }.toMap()
        val page = ui.col(gap = 12).apply { setPadding(ui.dp(16), ui.dp(16), ui.dp(16), 0) }
        page.addView(ui.heading("Choose an app", "The switch moves it between networks with one tap.", 24f), ui.fill())
        val list = ListView(this).apply {
            divider = null
            selector = android.graphics.drawable.ColorDrawable(0)
        }
        page.addView(list, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
        page.setOnApplyWindowInsetsListener { v, insets ->
            if (Build.VERSION.SDK_INT >= 30) {
                val bars = insets.getInsets(WindowInsets.Type.systemBars())
                v.setPadding(ui.dp(16) + bars.left, ui.dp(16) + bars.top, ui.dp(16) + bars.right, bars.bottom)
            }
            insets
        }
        setContentView(page)
        Thread({
            val apps = catalog.list().sortedBy { if (routed.containsKey(it.packageName)) 0 else 1 }
            runOnUiThread { list.adapter = Adapter(apps, routed, catalog) }
        }, "intermux-setup").start()
        list.setOnItemClickListener { _, _, pos, _ ->
            val app = list.adapter.getItem(pos) as AppEntry
            WidgetPrefs.setSwitchApp(this, widgetId, app.packageName, app.label)
            val context = applicationContext
            val id = widgetId
            Thread({ Widgets.update(context, AppSwitchWidget::class.java, intArrayOf(id)) }, "intermux-setup").start()
            setResult(RESULT_OK, Intent().putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, widgetId))
            finish()
        }
    }

    private inner class Adapter(
        private val apps: List<AppEntry>,
        private val routed: Map<String, String>,
        private val catalog: AppCatalog,
    ) : BaseAdapter() {
        override fun getCount() = apps.size
        override fun getItem(position: Int) = apps[position]
        override fun getItemId(position: Int) = position.toLong()

        override fun getView(position: Int, convertView: View?, parent: ViewGroup?): View {
            val app = apps[position]
            val lane = routed[app.packageName]
            return ui.row(gap = 12).apply {
                minimumHeight = ui.dp(56)
                setPadding(ui.dp(8), 0, ui.dp(8), 0)
                background = ui.pressedBg(ui.rect(ui.p.bg, 6f), ui.p.hover)
                addView(ui.appIcon(catalog.icon(app.packageName, ui.dp(26)), Tone.FOCUS, 34))
                addView(ui.col(gap = 1).apply {
                    addView(ui.copy(app.label, 15f, 600, Tone.TEXT).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END })
                    if (lane != null) addView(ui.copy("Routed through $lane", 12f, 450, Tone.MUTED))
                }, ui.weighted())
                contentDescription = app.label + (lane?.let { ", routed through $it" } ?: "")
            }
        }
    }
}
