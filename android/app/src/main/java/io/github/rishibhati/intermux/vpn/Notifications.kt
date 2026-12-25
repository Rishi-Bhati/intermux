package io.github.rishibhati.intermux.vpn

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Handler
import android.os.Looper
import io.github.rishibhati.intermux.AppLog
import io.github.rishibhati.intermux.R
import io.github.rishibhati.intermux.VpnReason
import io.github.rishibhati.intermux.VpnState
import org.json.JSONObject

object Notifications {
    const val CHANNEL_ROUTES = "routes"
    const val CHANNEL_NOTICES = "notices"
    const val CHANNEL_ALERTS = "alerts"
    const val ID_ROUTING = 1
    const val ID_VPN_OFF = 2
    private const val VPN_OFF_DELAY_MS = 3000L
    private val main = Handler(Looper.getMainLooper())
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
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_ALERTS, "VPN alerts", NotificationManager.IMPORTANCE_DEFAULT)
                .apply { setShowBadge(false) },
        )
    }

    /** What the "VPN is off" notification says for a reason (the engine uses the same words). */
    fun vpnOffText(reason: String, otherVpn: Boolean): String = when {
        reason == VpnReason.NO_CONSENT -> "InterMux needs your permission to start its VPN. Open InterMux to allow it."
        otherVpn && reason == VpnReason.REVOKED -> "Another VPN took over from InterMux's VPN. Open InterMux to turn it back on."
        otherVpn -> "Another VPN is on, so InterMux's VPN is off. Open InterMux to turn it back on."
        else -> "InterMux's VPN is off. Open InterMux to turn it back on."
    }

    /**
     * Tells the user the VPN is off while routes are active, after a short wait: a service restart
     * the system is about to do may bring it back at once, and then nothing is shown. The "Turn on"
     * action starts the VPN service from the notification, which Android always allows. Without
     * notification permission Android drops the notification; the snapshot still says the VPN is off.
     */
    fun vpnOffSoon(context: Context, reason: String) {
        val app = context.applicationContext
        main.postDelayed({
            // Back up, or stopped by the user in the meantime: nothing to say.
            if (!VpnState.active && VpnState.reason == reason) showVpnOff(app, reason)
        }, VPN_OFF_DELAY_MS)
    }

    /** The other VPN came or went: a "VPN is off" notification that is still shown says so. */
    fun refreshVpnOff(context: Context) {
        val app = context.applicationContext
        main.post {
            val shown = runCatching {
                app.getSystemService(NotificationManager::class.java).activeNotifications.any { it.id == ID_VPN_OFF }
            }.getOrDefault(false)
            if (shown && !VpnState.active) showVpnOff(app, VpnState.reason)
        }
    }

    private fun showVpnOff(app: Context, reason: String) {
        try {
            ensureChannels(app)
            val text = vpnOffText(reason, VpnState.otherVpn)
            val builder = Notification.Builder(app, CHANNEL_ALERTS)
                .setSmallIcon(R.drawable.ic_stat_route)
                .setContentTitle("InterMux's VPN is off")
                .setContentText(text)
                .setStyle(Notification.BigTextStyle().bigText(text))
                .setOnlyAlertOnce(true)
                .setCategory(Notification.CATEGORY_ERROR)
            openAppIntent(app)?.let { builder.setContentIntent(it) }
            if (reason != VpnReason.NO_CONSENT) {
                val turnOn = PendingIntent.getForegroundService(
                    app, 3,
                    Intent(app, IntermuxVpnService::class.java).setAction(IntermuxVpnService.ACTION_TURN_ON),
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                )
                builder.addAction(Notification.Action.Builder(null, "Turn on", turnOn).build())
            }
            app.getSystemService(NotificationManager::class.java).notify(ID_VPN_OFF, builder.build())
        } catch (e: RuntimeException) {
            AppLog.w("VPN-off notification not shown: ${e.message}")
        }
    }

    fun cancelVpnOff(context: Context) {
        runCatching { context.getSystemService(NotificationManager::class.java).cancel(ID_VPN_OFF) }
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
