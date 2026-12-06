package io.github.rishibhati.intermux.vpn

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import io.github.rishibhati.intermux.AppLog
import io.github.rishibhati.intermux.R
import org.json.JSONObject

object Notifications {
    const val CHANNEL_ROUTES = "routes"
    const val CHANNEL_NOTICES = "notices"
    const val ID_ROUTING = 1
    private var noticeId = 100

    fun ensureChannels(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_ROUTES, context.getString(R.string.channel_routes), NotificationManager.IMPORTANCE_LOW)
                .apply { setShowBadge(false) },
        )
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_NOTICES, context.getString(R.string.channel_notices), NotificationManager.IMPORTANCE_LOW),
        )
    }

    fun routingText(count: Int): String = when (count) {
        1 -> "InterMux is routing 1 app"
        else -> "InterMux is routing $count apps"
    }

    /** The ongoing notification of the VPN service, with a Stop action. */
    fun routing(context: Context, count: Int): Notification {
        ensureChannels(context)
        val stop = PendingIntent.getService(
            context, 0,
            Intent(context, IntermuxVpnService::class.java).setAction(IntermuxVpnService.ACTION_STOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val builder = Notification.Builder(context, CHANNEL_ROUTES)
            .setSmallIcon(R.drawable.ic_stat_route)
            .setContentTitle(routingText(count))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(Notification.CATEGORY_SERVICE)
            .addAction(Notification.Action.Builder(null, context.getString(R.string.notif_stop), stop).build())
        openAppIntent(context)?.let { builder.setContentIntent(it) }
        return builder.build()
    }

    fun openAppIntent(context: Context): PendingIntent? {
        val launch = context.packageManager.getLaunchIntentForPackage(context.packageName) ?: return null
        return PendingIntent.getActivity(context, 1, launch, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    }

    /** A notice from the engine: `{"text":"..."}`. Quietly ignored without notification permission. */
    fun notice(context: Context, json: String) {
        val text = try {
            JSONObject(json).optString("text")
        } catch (e: Exception) {
            ""
        }
        if (text.isEmpty()) return
        AppLog.i("notice: $text")
        try {
            ensureChannels(context)
            val n = Notification.Builder(context, CHANNEL_NOTICES)
                .setSmallIcon(R.drawable.ic_stat_route)
                .setContentTitle("InterMux")
                .setContentText(text)
                .setAutoCancel(true)
                .build()
            context.getSystemService(NotificationManager::class.java).notify(noticeId++ % 120 + 100, n)
        } catch (e: RuntimeException) {
            AppLog.w("notice not shown: ${e.message}")
        }
    }
}
