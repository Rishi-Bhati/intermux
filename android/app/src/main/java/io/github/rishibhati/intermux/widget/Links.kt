package io.github.rishibhati.intermux.widget

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import io.github.rishibhati.intermux.vpn.IntermuxVpnService

/**
 * Where widget and shortcut taps go. Every PendingIntent is explicit and immutable (except the list
 * template, which must take fill-ins), and carries a data URI made from the widget id and the target,
 * so two widgets or two buttons never share one.
 */
object Links {
    const val EXTRA_LANE = "io.github.rishibhati.intermux.extra.LANE"
    const val EXTRA_APP = "io.github.rishibhati.intermux.extra.APP"
    const val EXTRA_NAME = "io.github.rishibhati.intermux.extra.NAME"
    const val EXTRA_TO = "io.github.rishibhati.intermux.extra.TO"
    const val EXTRA_ACTION = "io.github.rishibhati.intermux.extra.ACTION"
    const val EXTRA_LANE_ID = "io.github.rishibhati.intermux.extra.LANE_ID"
    const val EXTRA_OP = "io.github.rishibhati.intermux.extra.OP"

    /**
     * MainActivity's name for InterMux's own widgets and shortcuts, a manifest alias that is not
     * exported. MainActivity itself has to be open to every app (the launcher starts it), so it
     * follows a link only when it was started under this name.
     */
    const val LINK_ACTIVITY = "io.github.rishibhati.intermux.ui.LinkActivity"

    /** Whether an activity started as [component] may follow the link in its intent. */
    fun trusted(component: String?): Boolean = component == LINK_ACTIVITY

    /** An intent for MainActivity that may carry a link. */
    fun main(context: Context): Intent = Intent().setComponent(ComponentName(context, LINK_ACTIVITY))

    /** `EXTRA_ACTION` values MainActivity handles. */
    const val DO_CONSENT = "consent"
    const val DO_ROUTE = "route"
    const val DO_SIM_NAMES = "sim_names"

    /** The static "Route an app" launcher shortcut's intent action. */
    const val ACTION_ROUTE_APP = "io.github.rishibhati.intermux.action.ROUTE_APP"

    /** Widget ops the VPN service runs (`EXTRA_OP`). */
    const val OP_TURN_ON = "turn_on"
    const val OP_SWITCH = "switch"

    private const val IMMUTABLE = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT

    private fun key(intent: Intent, key: String): Intent = intent.setData(Uri.parse("intermux-widget:$key"))

    fun activity(context: Context, key: String, intent: Intent): PendingIntent =
        PendingIntent.getActivity(context, 0, key(intent, key).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), IMMUTABLE)

    /** InterMux, optionally at a lane's card, an app's Details, or running an action. */
    fun open(context: Context, key: String, lane: String? = null, app: String? = null, action: String? = null): PendingIntent {
        val intent = main(context)
        lane?.let { intent.putExtra(EXTRA_LANE, it) }
        app?.let { intent.putExtra(EXTRA_APP, it) }
        action?.let { intent.putExtra(EXTRA_ACTION, it) }
        return activity(context, key, intent)
    }

    /** The list size's row template: rows fill in EXTRA_LANE or EXTRA_APP. */
    fun openTemplate(context: Context, key: String): PendingIntent {
        val flags = (if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0) or PendingIntent.FLAG_UPDATE_CURRENT
        return PendingIntent.getActivity(
            context, 0,
            key(main(context), key).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            flags,
        )
    }

    /**
     * A widget op through the VPN service, the notification's Turn on path: a tap on the app's
     * widget may start its foreground service, and a move can be the one that starts the VPN.
     */
    fun widgetOp(context: Context, key: String, op: String, app: String = "", name: String = "", to: String = ""): PendingIntent {
        val intent = Intent(context, IntermuxVpnService::class.java)
            .setAction(IntermuxVpnService.ACTION_WIDGET_OP)
            .putExtra(EXTRA_OP, op).putExtra(EXTRA_APP, app).putExtra(EXTRA_NAME, name).putExtra(EXTRA_TO, to)
        return PendingIntent.getForegroundService(context, 0, key(intent, key), IMMUTABLE)
    }

    /** The Move to… sheet, or with `to` the "Move Video to SIM 2?" prompt. */
    fun picker(context: Context, key: String, widgetId: Int, app: String, name: String, to: String?): PendingIntent {
        val intent = Intent(context, MovePickerActivity::class.java)
            .putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, widgetId)
            .putExtra(EXTRA_APP, app).putExtra(EXTRA_NAME, name)
        to?.let { intent.putExtra(EXTRA_TO, it) }
        return activity(context, key, intent)
    }

    /**
     * The widget an intent is about, or no widget when its extras cannot be read.
     */
    fun widgetId(intent: Intent): Int = try {
        intent.getIntExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID)
    } catch (e: RuntimeException) {
        AppWidgetManager.INVALID_APPWIDGET_ID
    }

    fun setup(context: Context, widgetId: Int): PendingIntent = activity(
        context, "switch/$widgetId/setup",
        Intent(context, AppSwitchSetupActivity::class.java).putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, widgetId),
    )

    /**
     * Android's screen for the data SIM. No app may switch it, so the widget only goes there: the
     * internet panel (lists the SIMs on most phones), else the mobile network settings, else
     * wireless settings. Which one really switches the SIM differs per maker.
     */
    fun simSettings(context: Context): PendingIntent {
        val pm = context.packageManager
        val intent = listOf(
            Intent(Settings.Panel.ACTION_INTERNET_CONNECTIVITY),
            Intent(Settings.ACTION_NETWORK_OPERATOR_SETTINGS),
            Intent(Settings.ACTION_WIRELESS_SETTINGS),
        ).firstOrNull { it.resolveActivity(pm) != null } ?: Intent(Settings.ACTION_SETTINGS)
        return PendingIntent.getActivity(context, 0, intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), IMMUTABLE)
    }
}
