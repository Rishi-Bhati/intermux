package io.github.rishibhati.intermux.vpn

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import io.github.rishibhati.intermux.AppLog
import io.github.rishibhati.intermux.Core

/** After a reboot: bring the saved routes back when the setting "route on start" is on. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED) return
        val pending = goAsync()
        Thread({
            try {
                Core.get(context).vpn.restoreAll(requireSetting = true)
            } catch (e: Exception) {
                AppLog.e("boot restore failed: ${e.message}")
            } finally {
                pending.finish()
            }
        }, "intermux-boot").start()
    }
}
