package io.github.rishibhati.intermux.vpn

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import io.github.rishibhati.intermux.AppLog
import io.github.rishibhati.intermux.Core

/**
 * After a reboot: start the engine. It loads the saved routes and, when "route on start" is on,
 * calls `ApplyRoutedApps` itself, which starts the VPN service.
 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED) return
        val pending = goAsync()
        Thread({
            try {
                // The boot path starts the routes as before, even after a Stop before the reboot.
                // Nobody asked for it, so it leaves another VPN alone (VpnStart).
                VpnController.allowStart(context)
                Core.get(context)
            } catch (e: Exception) {
                AppLog.e("boot start failed: ${e.message}")
            } finally {
                pending.finish()
            }
        }, "intermux-boot").start()
    }
}
