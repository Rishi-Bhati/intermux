package io.github.rishibhati.intermux.widget

import android.content.Context
import io.github.rishibhati.intermux.R
import io.github.rishibhati.intermux.ui.Glyph
import io.github.rishibhati.intermux.ui.Tone

/**
 * The widgets' look: one switch for layouts and colours. Today there is only the InterMux look
 * (ui/Palette.kt tokens in `colors_widget.xml`). The optional Material You look adds a second
 * [WidgetSkin] with its own layouts (same view ids) and colours, and [of] picks it from the app's
 * look setting; nothing else in the widget code changes.
 */
class WidgetSkin(
    val boardStatus: Int,
    val boardStrip: Int,
    val boardLanes: Int,
    val boardList: Int,
    val stripSeg: Int,
    val laneRow: Int,
    val appIcon: Int,
    val listLane: Int,
    val listApp: Int,
    val listNote: Int,
    val switchIcon: Int,
    val switchWide: Int,
    val switchButton: Int,
    val sim: Int,
    val simChip: Int,
    val smallIcon: Int,
    val btn: Int,
    val btnSelected: Int,
    val btnWait: Int,
    val btnData: Int,
    private val colors: IntArray,
) {
    /** The colour resource for a tone (resolved by the launcher, so light and dark follow the system). */
    fun color(tone: Tone): Int = colors[tone.ordinal]

    companion object {
        val INTERMUX = WidgetSkin(
            boardStatus = R.layout.wg_board_status,
            boardStrip = R.layout.wg_board_strip,
            boardLanes = R.layout.wg_board_lanes,
            boardList = R.layout.wg_board_list,
            stripSeg = R.layout.wg_strip_seg,
            laneRow = R.layout.wg_lane_row,
            appIcon = R.layout.wg_app_icon,
            listLane = R.layout.wg_list_lane,
            listApp = R.layout.wg_list_app,
            listNote = R.layout.wg_list_note,
            switchIcon = R.layout.wg_switch_icon,
            switchWide = R.layout.wg_switch_wide,
            switchButton = R.layout.wg_switch_button,
            sim = R.layout.wg_sim,
            simChip = R.layout.wg_sim_chip,
            smallIcon = R.layout.wg_small_icon,
            btn = R.drawable.wg_btn,
            btnSelected = R.drawable.wg_btn_selected,
            btnWait = R.drawable.wg_btn_wait,
            btnData = R.drawable.wg_btn_data,
            // Same order as Tone: TEXT, MUTED, FAINT, ACCENT, FOCUS, GREEN, RED, AMBER, CYAN, VIOLET, PINK.
            colors = intArrayOf(
                R.color.wg_text, R.color.wg_muted, R.color.wg_faint, R.color.wg_accent, R.color.wg_focus,
                R.color.wg_green, R.color.wg_red, R.color.wg_amber, R.color.wg_cyan, R.color.wg_violet, R.color.wg_pink,
            ),
        )

        /** The look switch. Only the InterMux look exists until the Material You look lands. */
        @Suppress("UNUSED_PARAMETER")
        fun of(context: Context): WidgetSkin = INTERMUX

        fun glyph(g: Glyph): Int = when (g) {
            Glyph.WIFI -> R.drawable.ic_g_wifi
            Glyph.UP -> R.drawable.ic_g_up
            Glyph.BOTH -> R.drawable.ic_g_both
            Glyph.VPN -> R.drawable.ic_g_vpn
            Glyph.HOME -> R.drawable.ic_g_home
        }
    }
}
