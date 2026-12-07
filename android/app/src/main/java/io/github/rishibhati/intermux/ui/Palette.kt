package io.github.rishibhati.intermux.ui

import android.content.Context
import android.content.res.Configuration
import android.graphics.Color
import android.view.ContextThemeWrapper
import com.google.android.material.color.DynamicColors
import com.google.android.material.color.MaterialColors
import io.github.rishibhati.intermux.R
import androidx.appcompat.R.attr as A
import com.google.android.material.R.attr as M

/** The two looks: the desktop window's (PR #9, the default) and Material You. */
enum class Look(val key: String) {
    INTERMUX("intermux"),
    MATERIAL("material");

    companion object {
        const val PREF = "look"
        fun parse(key: String?): Look = entries.firstOrNull { it.key == key } ?: INTERMUX
    }
}

/**
 * The colour tokens. InterMux: the desktop window's tokens (`rust/intermux-ui/src/ui/mod.rs`); dark is
 * the desktop palette as is, light keeps the same roles with darker accents for contrast on white.
 * Material You: the Material 3 colour roles of [themed] (wallpaper colours on Android 12 and up, the
 * baseline palette on 10 and 11), mapped onto the same token names.
 */
class Palette private constructor(
    val dark: Boolean,
    /** The Material You look; [themed] is its Material 3 context. */
    val material: Boolean,
    val themed: Context?,
    val bg: Int,
    val rail: Int,
    val panel: Int,
    val hover: Int,
    val active: Int,
    val line: Int,
    val border: Int,
    private val tones: IntArray,
    /** Primary button edge and hover, and the danger button colours. */
    val primaryEdge: Int,
    val primaryHover: Int,
    val onAccent: Int,
    val dangerFill: Int,
    val dangerEdge: Int,
    val scrim: Int,
    /** Material You only: dialogs, sheets and menus sit on this. */
    val raised: Int = panel,
    /** Material You only: text on [dangerFill]. */
    val onDanger: Int = tones[Tone.RED.ordinal],
    /** Material You only: the bottom sheet surface. */
    val sheet: Int = panel,
) {
    operator fun get(tone: Tone): Int = tones[tone.ordinal]

    val text get() = this[Tone.TEXT]
    val muted get() = this[Tone.MUTED]
    val faint get() = this[Tone.FAINT]
    val accent get() = this[Tone.ACCENT]
    val focus get() = this[Tone.FOCUS]
    val amber get() = this[Tone.AMBER]

    companion object {
        private val DARK by lazy { interMux(true) }
        private val LIGHT by lazy { interMux(false) }

        private fun interMux(dark: Boolean): Palette = if (dark) {
            Palette(
                dark = true, material = false, themed = null,
                bg = c("#0c0d0e"), rail = c("#101113"), panel = c("#121416"), hover = c("#1b1e22"),
                active = c("#1b2138"), line = c("#282c32"), border = c("#383e48"),
                tones = intArrayOf(
                    c("#e9eaeb"), c("#a8afb9"), c("#89939e"), c("#3a5aff"), c("#a9b7ff"),
                    c("#3fd69a"), c("#ff9898"), c("#ffbc68"), c("#55d4f3"), c("#b299ff"), c("#e7a8d8"),
                ),
                primaryEdge = c("#6278ff"), primaryHover = c("#4966ff"), onAccent = Color.WHITE,
                dangerFill = c("#261719"), dangerEdge = c("#6c393c"),
                scrim = Color.argb(150, 0, 0, 0),
            )
        } else {
            Palette(
                dark = false, material = false, themed = null,
                bg = c("#f4f5f7"), rail = c("#eceef1"), panel = c("#ffffff"), hover = c("#eef0f3"),
                active = c("#e4e9ff"), line = c("#e1e4e8"), border = c("#c6ccd5"),
                tones = intArrayOf(
                    c("#15171a"), c("#4f5763"), c("#69727e"), c("#3a5aff"), c("#2c47d9"),
                    c("#0b8459"), c("#c42b2b"), c("#9a5600"), c("#08799a"), c("#6447d0"), c("#a33f8d"),
                ),
                primaryEdge = c("#2c47d9"), primaryHover = c("#4966ff"), onAccent = Color.WHITE,
                dangerFill = c("#fdeeee"), dangerEdge = c("#e3a6a6"),
                scrim = Color.argb(90, 10, 12, 16),
            )
        }

        /** Material 3 roles from the wallpaper (12+) or the baseline palette (10, 11). */
        private fun material(context: Context, dark: Boolean): Palette {
            val themed = DynamicColors.wrapContextIfAvailable(ContextThemeWrapper(context, R.style.Theme_InterMux_Material))
            fun role(attr: Int) = MaterialColors.getColor(themed, attr, Color.MAGENTA)
            // The status and network hues of the InterMux look, nudged towards the wallpaper's primary.
            val fixed = (if (dark) DARK else LIGHT).tones
            fun hue(t: Tone) = MaterialColors.harmonizeWithPrimary(themed, fixed[t.ordinal])
            val primary = role(A.colorPrimary)
            return Palette(
                dark = dark, material = true, themed = themed,
                bg = role(M.colorSurface),
                rail = role(M.colorSurface),
                panel = role(M.colorSurfaceContainer),
                hover = alpha(role(M.colorOnSurface), 0.10f),
                active = role(M.colorSecondaryContainer),
                line = role(M.colorOutlineVariant),
                border = role(M.colorOutline),
                tones = intArrayOf(
                    role(M.colorOnSurface), role(M.colorOnSurfaceVariant), role(M.colorOutline), primary, primary,
                    hue(Tone.GREEN), role(A.colorError), hue(Tone.AMBER), hue(Tone.CYAN), hue(Tone.VIOLET), hue(Tone.PINK),
                ),
                primaryEdge = primary, primaryHover = primary, onAccent = role(M.colorOnPrimary),
                dangerFill = role(M.colorErrorContainer), dangerEdge = role(M.colorErrorContainer),
                scrim = Color.argb(82, 0, 0, 0),
                raised = role(M.colorSurfaceContainerHigh),
                onDanger = role(M.colorOnErrorContainer),
                sheet = role(M.colorSurfaceContainerLow),
            )
        }

        /** Follows the system's dark theme setting. */
        fun of(context: Context, look: Look = Look.INTERMUX): Palette {
            val night = context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK
            val dark = night == Configuration.UI_MODE_NIGHT_YES
            return if (look == Look.MATERIAL) material(context, dark) else if (dark) DARK else LIGHT
        }

        private fun c(hex: String) = Color.parseColor(hex)

        /** `color` at `alpha` (0..1), as the desktop's `.alpha()`. */
        fun alpha(color: Int, alpha: Float): Int =
            Color.argb((Color.alpha(color) * alpha).toInt().coerceIn(0, 255), Color.red(color), Color.green(color), Color.blue(color))
    }
}
