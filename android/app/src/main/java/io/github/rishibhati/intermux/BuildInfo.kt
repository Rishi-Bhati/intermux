package io.github.rishibhati.intermux

import android.content.Context
import android.os.Build

object BuildInfo {
    fun describe(context: Context): String {
        val v = try {
            context.packageManager.getPackageInfo(context.packageName, 0).versionName
        } catch (e: Exception) {
            "?"
        }
        return "InterMux $v on Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT}, ${Build.MODEL})"
    }
}
