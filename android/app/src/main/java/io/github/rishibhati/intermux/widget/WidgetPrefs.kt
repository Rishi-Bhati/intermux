package io.github.rishibhati.intermux.widget

import android.content.Context
import android.content.SharedPreferences

/** Widget settings and per-widget choices. Readable from any process state (no engine needed). */
object WidgetPrefs {
    private fun p(c: Context): SharedPreferences = c.getSharedPreferences("widgets", Context.MODE_PRIVATE)

    /** "Ask before moving from widgets" (Settings). On by default; "Don't ask again" turns it off. */
    fun askBeforeMove(c: Context): Boolean = p(c).getBoolean("ask_move", true)

    fun setAskBeforeMove(c: Context, on: Boolean) = p(c).edit().putBoolean("ask_move", on).apply()

    /** "Show speeds on the board" (Settings). Off by default. */
    fun liveRates(c: Context): Boolean = p(c).getBoolean("live_rates", false)

    fun setLiveRates(c: Context, on: Boolean) = p(c).edit().putBoolean("live_rates", on).apply()

    /** The app an App switch widget is for: package and label. */
    fun switchApp(c: Context, widgetId: Int): Pair<String, String>? {
        val pkg = p(c).getString("switch_$widgetId", null) ?: return null
        return pkg to (p(c).getString("switch_label_$widgetId", null) ?: pkg)
    }

    fun setSwitchApp(c: Context, widgetId: Int, pkg: String, label: String) =
        p(c).edit().putString("switch_$widgetId", pkg).putString("switch_label_$widgetId", label).apply()

    fun dropSwitch(c: Context, widgetId: Int) =
        p(c).edit().remove("switch_$widgetId").remove("switch_label_$widgetId").apply()

    /** Lanes an app was moved to from a widget, newest first (the 2x1 App switch's second button). */
    fun history(c: Context, pkg: String): List<String> =
        p(c).getString("hist_$pkg", "")!!.split(',').filter { it.isNotEmpty() }

    fun noteLane(c: Context, pkg: String, lane: String) {
        if (lane.isEmpty()) return
        val list = (listOf(lane) + history(c, pkg).filter { it != lane }).take(4)
        p(c).edit().putString("hist_$pkg", list.joinToString(",")).apply()
    }

    /** The last dynamic launcher shortcut set, so an unchanged set is not sent again. */
    fun shortcutKey(c: Context): String = p(c).getString("shortcut_key", "")!!

    fun setShortcutKey(c: Context, key: String) = p(c).edit().putString("shortcut_key", key).apply()
}
