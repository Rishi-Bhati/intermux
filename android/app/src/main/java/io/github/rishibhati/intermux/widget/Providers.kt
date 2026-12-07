package io.github.rishibhati.intermux.widget

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.telephony.SubscriptionManager

/*
 * The three widget providers. None of them starts InterMux's engine: with no engine running they
 * draw the saved copy ("Last known"). No timers: `updatePeriodMillis` is 0 and updates are pushed
 * by WidgetUpdater when the state changes.
 */

/** Network board: status (2x1), strip (4x1), lanes (4x2), lanes with apps (4x3 and up). */
class BoardWidget : AppWidgetProvider() {
    override fun onReceive(context: Context, intent: Intent) {
        if (Widgets.redrawAllForDebug(context, intent, BoardWidget::class.java)) return
        super.onReceive(context, intent)
    }

    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) =
        Widgets.update(context, BoardWidget::class.java, ids)

    override fun onAppWidgetOptionsChanged(context: Context, manager: AppWidgetManager, id: Int, options: Bundle) {
        // Android 12 and up picks the size's layout itself; older versions are redrawn per size.
        if (Build.VERSION.SDK_INT < 31) Widgets.update(context, BoardWidget::class.java, intArrayOf(id))
    }

    override fun onEnabled(context: Context) = WidgetRates.sync(context)

    override fun onDeleted(context: Context, ids: IntArray) = WidgetRates.sync(context)

    override fun onDisabled(context: Context) = WidgetRates.sync(context)

    companion object {
        fun supported(context: Context): Boolean = AppSwitchWidget.supported(context)

        /** Settings > Home-screen widgets > "Add to home screen": the launcher asks where. */
        fun pin(context: Context): Boolean = runCatching {
            val manager = AppWidgetManager.getInstance(context)
            manager.isRequestPinAppWidgetSupported &&
                manager.requestPinAppWidget(ComponentName(context, BoardWidget::class.java), null, null)
        }.getOrDefault(false)
    }
}

/** App switch: one app, 1x1 (opens Move to…) or 2x1 to 4x1 (one-tap lane buttons). */
class AppSwitchWidget : AppWidgetProvider() {
    override fun onReceive(context: Context, intent: Intent) {
        if (Widgets.redrawAllForDebug(context, intent, AppSwitchWidget::class.java)) return
        if (intent.action == ACTION_PINNED) {
            // The pin request from an app's Details finished: this widget is for that app.
            val id = intent.getIntExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID)
            val pkg = intent.getStringExtra(Links.EXTRA_APP)
            if (id != AppWidgetManager.INVALID_APPWIDGET_ID && !pkg.isNullOrEmpty()) {
                WidgetPrefs.setSwitchApp(context, id, pkg, intent.getStringExtra(Links.EXTRA_NAME) ?: pkg)
                Widgets.update(context, AppSwitchWidget::class.java, intArrayOf(id))
            }
            return
        }
        super.onReceive(context, intent)
    }

    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) =
        Widgets.update(context, AppSwitchWidget::class.java, ids)

    override fun onAppWidgetOptionsChanged(context: Context, manager: AppWidgetManager, id: Int, options: Bundle) {
        if (Build.VERSION.SDK_INT < 31) Widgets.update(context, AppSwitchWidget::class.java, intArrayOf(id))
    }

    override fun onDeleted(context: Context, ids: IntArray) {
        for (id in ids) WidgetPrefs.dropSwitch(context, id)
    }

    companion object {
        const val ACTION_PINNED = "io.github.rishibhati.intermux.action.SWITCH_PINNED"
        const val OPTION_APP = "io.github.rishibhati.intermux.switch_app"
        const val OPTION_LABEL = "io.github.rishibhati.intermux.switch_label"

        fun supported(context: Context): Boolean =
            runCatching { AppWidgetManager.getInstance(context).isRequestPinAppWidgetSupported }.getOrDefault(false)

        /** "Add switch to home screen" in an app's Details: the app is chosen already, so no setup screen. */
        fun pin(context: Context, pkg: String, label: String): Boolean {
            val manager = AppWidgetManager.getInstance(context)
            if (!manager.isRequestPinAppWidgetSupported) return false
            val mutable = if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
            // Mutable: Android fills in the new widget's id.
            val done = PendingIntent.getBroadcast(
                context, pkg.hashCode(),
                Intent(context, AppSwitchWidget::class.java).setAction(ACTION_PINNED)
                    .putExtra(Links.EXTRA_APP, pkg).putExtra(Links.EXTRA_NAME, label),
                mutable or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            val extras = Bundle().apply {
                putString(OPTION_APP, pkg)
                putString(OPTION_LABEL, label)
            }
            return manager.requestPinAppWidget(ComponentName(context, AppSwitchWidget::class.java), extras, done)
        }
    }
}

/**
 * Data SIM (dual-SIM phones only). The receiver ships disabled, so single-SIM phones never see it in
 * the widget picker; [enableIfDualSim] turns it on once two SIMs show up.
 */
class DataSimWidget : AppWidgetProvider() {
    override fun onReceive(context: Context, intent: Intent) {
        if (Widgets.redrawAllForDebug(context, intent, DataSimWidget::class.java)) return
        super.onReceive(context, intent)
    }

    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) =
        Widgets.update(context, DataSimWidget::class.java, ids)

    override fun onAppWidgetOptionsChanged(context: Context, manager: AppWidgetManager, id: Int, options: Bundle) {
        if (Build.VERSION.SDK_INT < 31) Widgets.update(context, DataSimWidget::class.java, intArrayOf(id))
    }

    companion object {
        /** Never disabled again once on: disabling would remove widgets the user placed. */
        fun enableIfDualSim(context: Context, model: WidgetModel?) {
            val name = ComponentName(context, DataSimWidget::class.java)
            val pm = context.packageManager
            if (pm.getComponentEnabledSetting(name) == PackageManager.COMPONENT_ENABLED_STATE_ENABLED) return
            val slots = runCatching {
                context.getSystemService(SubscriptionManager::class.java)?.activeSubscriptionInfoCountMax ?: 0
            }.getOrDefault(0)
            if (slots >= 2 || model?.sims?.mode == SimMode.CHIPS) {
                pm.setComponentEnabledSetting(name, PackageManager.COMPONENT_ENABLED_STATE_ENABLED, PackageManager.DONT_KILL_APP)
            }
        }
    }
}
