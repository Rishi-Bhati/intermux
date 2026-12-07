package io.github.rishibhati.intermux.widget

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import io.github.rishibhati.intermux.Core
import io.github.rishibhati.intermux.VpnState

/**
 * Live rates on the board (opt-in, off by default): a 5 s tick only while the screen is on, the VPN
 * is up, a board is placed and the setting is on. The screen receiver is registered at run time
 * only in that state (no manifest receiver, no alarms, no wake-ups while the screen is off).
 */
object WidgetRates {
    private const val TICK_MS = 5000L
    private val main = Handler(Looper.getMainLooper())
    private var receiver: BroadcastReceiver? = null
    private var ticking = false

    private val tick = object : Runnable {
        override fun run() {
            val core = Core.peek()
            if (core == null || !ticking) {
                ticking = false
                return
            }
            core.widgets.ratesTick()
            main.postDelayed(this, TICK_MS)
        }
    }

    /** Re-checks the conditions (VPN state, setting, boards placed). Any thread. */
    fun sync(context: Context) {
        val app = context.applicationContext
        main.post { syncNow(app) }
    }

    private fun syncNow(app: Context) {
        val want = Core.peek() != null && VpnState.active && WidgetPrefs.liveRates(app) && Widgets.boardIds(app).isNotEmpty()
        if (!want) {
            receiver?.let { runCatching { app.unregisterReceiver(it) } }
            receiver = null
            stop()
            return
        }
        if (receiver == null) {
            val r = object : BroadcastReceiver() {
                override fun onReceive(c: Context, intent: Intent) {
                    if (intent.action == Intent.ACTION_SCREEN_ON) start() else stop()
                }
            }
            val filter = IntentFilter(Intent.ACTION_SCREEN_ON).apply { addAction(Intent.ACTION_SCREEN_OFF) }
            if (Build.VERSION.SDK_INT >= 33) app.registerReceiver(r, filter, Context.RECEIVER_NOT_EXPORTED)
            else app.registerReceiver(r, filter)
            receiver = r
        }
        if (app.getSystemService(PowerManager::class.java)?.isInteractive != false) start() else stop()
    }

    private fun start() {
        if (ticking) return
        ticking = true
        main.post(tick)
    }

    private fun stop() {
        ticking = false
        main.removeCallbacks(tick)
    }
}
