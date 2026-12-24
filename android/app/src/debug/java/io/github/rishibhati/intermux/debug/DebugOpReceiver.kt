package io.github.rishibhati.intermux.debug

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import io.github.rishibhati.intermux.Core

/**
 * Debug builds only: runs one bridge request for `scripts/e2e-android.sh` and `android/screens/screens.py`
 * and returns the reply as the broadcast's result. The manifest lets only adb call it (it needs the
 * DUMP permission). `--ez layout true` returns [LayoutCheck]'s report of the open screen instead.
 *
 *     adb shell "am broadcast -n <package>/.debug.DebugOpReceiver --es request '{\"op\":\"snapshot\"}'"
 */
class DebugOpReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.getBooleanExtra("layout", false)) {
            resultData = runCatching { LayoutCheck.report().toString() }.getOrElse { "{\"error\":\"${it.javaClass.simpleName}\"}" }
            return
        }
        val pending = goAsync()
        Core.get(context).bridge.call(intent.getStringExtra("request").orEmpty()) { reply ->
            pending.resultData = reply
            pending.finish()
        }
    }
}
