package io.github.rishibhati.intermux.vpn

import android.annotation.SuppressLint
import android.app.PendingIntent
import android.content.Intent
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import io.github.rishibhati.intermux.Core
import io.github.rishibhati.intermux.VpnState

/** Quick Settings tile: routes on (all saved routes) or off. */
class IntermuxTileService : TileService() {
    private val listener: () -> Unit = { refresh() }

    override fun onStartListening() {
        VpnState.listen(listener)
        refresh()
    }

    override fun onStopListening() {
        VpnState.unlisten(listener)
    }

    override fun onClick() {
        val core = Core.get(this)
        when {
            VpnState.active -> core.vpn.stopFromUser()
            VpnConsent.missing(this) -> openApp()
            else -> core.vpn.restoreAsync()
        }
        refresh()
    }

    private fun refresh() {
        val tile = qsTile ?: return
        val on = VpnState.active
        tile.state = if (on) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
        tile.subtitle = if (on) {
            val n = VpnState.routedApps.size
            if (n == 1) "1 app" else "$n apps"
        } else "Off"
        tile.updateTile()
    }

    @Suppress("DEPRECATION")
    @SuppressLint("StartActivityAndCollapseDeprecated")
    private fun openApp() {
        val launch = packageManager.getLaunchIntentForPackage(packageName) ?: return
        launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (Build.VERSION.SDK_INT >= 34) {
            startActivityAndCollapse(PendingIntent.getActivity(this, 2, launch, PendingIntent.FLAG_IMMUTABLE))
        } else {
            startActivityAndCollapse(launch)
        }
    }
}
