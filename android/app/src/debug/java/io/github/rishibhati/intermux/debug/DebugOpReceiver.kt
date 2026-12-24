package io.github.rishibhati.intermux.debug

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import io.github.rishibhati.intermux.Core

/**
 * Debug builds only: runs one bridge request for `scripts/e2e-android.sh` and returns the reply as
 * the broadcast's result. The manifest lets only adb call it (it needs the DUMP permission).
 *
 *     adb shell "am broadcast -n <package>/.debug.DebugOpReceiver --es request '{\"op\":\"snapshot\"}'"
 */
class DebugOpReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val pending = goAsync()
        Core.get(context).bridge.call(intent.getStringExtra("request").orEmpty()) { reply ->
            pending.resultData = reply
            pending.finish()
        }
    }
}
