package io.github.rishibhati.intermux.ui

import android.content.Context
import android.content.res.Configuration
import android.graphics.Color

/**
 * The desktop window's colour tokens (`rust/intermux-ui/src/ui/mod.rs`). Dark is the desktop palette
 * as is; light keeps the same roles and accent with darker accents for contrast on white.
 */
class Palette private constructor(val dark: Boolean) {
    val bg: Int
    val rail: Int
    val panel: Int
    val hover: Int
    val active: Int
    val line: Int
    val border: Int
    private val tones: IntArray

    /** Primary button edge and hover, and the danger button colours. */
    val primaryEdge: Int
    val primaryHover: Int
    val onAccent: Int = Color.WHITE
    val dangerFill: Int
    val dangerEdge: Int
    val scrim: Int

    init {
        if (dark) {
            bg = c("#0c0d0e"); rail = c("#101113"); panel = c("#121416"); hover = c("#1b1e22")
            active = c("#1b2138"); line = c("#282c32"); border = c("#383e48")
            tones = intArrayOf(
                c("#e9eaeb"), c("#a8afb9"), c("#89939e"), c("#3a5aff"), c("#a9b7ff"),
                c("#3fd69a"), c("#ff9898"), c("#ffbc68"), c("#55d4f3"), c("#b299ff"), c("#e7a8d8"),
            )
            primaryEdge = c("#6278ff"); primaryHover = c("#4966ff")
            dangerFill = c("#261719"); dangerEdge = c("#6c393c")
            scrim = Color.argb(150, 0, 0, 0)
        } else {
            bg = c("#f4f5f7"); rail = c("#eceef1"); panel = c("#ffffff"); hover = c("#eef0f3")
            active = c("#e4e9ff"); line = c("#e1e4e8"); border = c("#c6ccd5")
            tones = intArrayOf(
                c("#15171a"), c("#4f5763"), c("#69727e"), c("#3a5aff"), c("#2c47d9"),
                c("#0b8459"), c("#c42b2b"), c("#9a5600"), c("#08799a"), c("#6447d0"), c("#a33f8d"),
            )
            primaryEdge = c("#2c47d9"); primaryHover = c("#4966ff")
            dangerFill = c("#fdeeee"); dangerEdge = c("#e3a6a6")
            scrim = Color.argb(90, 10, 12, 16)
        }
    }

    operator fun get(tone: Tone): Int = tones[tone.ordinal]

    val text get() = this[Tone.TEXT]
    val muted get() = this[Tone.MUTED]
    val faint get() = this[Tone.FAINT]
    val accent get() = this[Tone.ACCENT]
    val focus get() = this[Tone.FOCUS]
    val amber get() = this[Tone.AMBER]

    companion object {
        private val DARK by lazy { Palette(true) }
        private val LIGHT by lazy { Palette(false) }

        /** Follows the system's dark theme setting. */
        fun of(context: Context): Palette {
            val night = context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK
            return if (night == Configuration.UI_MODE_NIGHT_YES) DARK else LIGHT
        }

        private fun c(hex: String) = Color.parseColor(hex)

        /** `color` at `alpha` (0..1), as the desktop's `.alpha()`. */
        fun alpha(color: Int, alpha: Float): Int =
            Color.argb((Color.alpha(color) * alpha).toInt().coerceIn(0, 255), Color.red(color), Color.green(color), Color.blue(color))
    }
}
