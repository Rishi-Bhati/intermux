package io.github.rishibhati.intermux.bridge

import android.content.Context

/** Debug builds can run the in-memory [FakeEngine] instead of (or when there is no) Go engine. */
object FakeSupport {
    private const val PREFS = "intermux_debug"
    private const val KEY = "fake_engine"

    /** Fake when asked for, and by default when no real engine is compiled in. */
    fun wanted(context: Context, realAvailable: Boolean): Boolean =
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(KEY, !realAvailable)

    fun setWanted(context: Context, fake: Boolean) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean(KEY, fake).apply()
    }

    fun create(context: Context): Engine? = FakeEngine()
}
