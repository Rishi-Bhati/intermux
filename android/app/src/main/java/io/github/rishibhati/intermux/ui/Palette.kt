package io.github.rishibhati.intermux.ui

import android.content.Context
import android.content.res.Configuration
import android.graphics.Color
import android.os.Build
import android.view.ContextThemeWrapper
import com.google.android.material.color.DynamicColors
import com.google.android.material.color.MaterialColors
import io.github.rishibhati.intermux.R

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

        /** Material You: wallpaper roles on Android 12+, the Material 3 baseline on 10 and 11. */
        private fun material(context: Context, dark: Boolean): Palette {
            // The Material components read the same roles from this theme (the baseline on 10 and 11).
            val themed = DynamicColors.wrapContextIfAvailable(ContextThemeWrapper(context, R.style.Theme_InterMux_Material))
            val roles = if (MaterialRoles.usesWallpaper(Build.VERSION.SDK_INT)) MaterialRoles.fromTheme(themed) else MaterialRoles.baseline(dark)
            return fromRoles(roles, dark, themed)
        }

        /** Maps Material 3 roles onto the token names the screens use. */
        internal fun fromRoles(r: MaterialRoles, dark: Boolean, themed: Context?): Palette {
            // The status and network hues of the InterMux look, nudged towards the primary.
            val fixed = (if (dark) DARK else LIGHT).tones
            fun hue(t: Tone) = MaterialColors.harmonize(fixed[t.ordinal], r.primary)
            return Palette(
                dark = dark, material = true, themed = themed,
                bg = r.surface,
                rail = r.surface,
                panel = r.surfaceContainer,
                hover = alpha(r.onSurface, 0.10f),
                active = r.secondaryContainer,
                line = r.outlineVariant,
                border = r.outline,
                tones = intArrayOf(
                    r.onSurface, r.onSurfaceVariant, r.outline, r.primary, r.primary,
                    hue(Tone.GREEN), r.error, hue(Tone.AMBER), hue(Tone.CYAN), hue(Tone.VIOLET), hue(Tone.PINK),
                ),
                primaryEdge = r.primary, primaryHover = r.primary, onAccent = r.onPrimary,
                dangerFill = r.errorContainer, dangerEdge = r.errorContainer,
                scrim = 82 shl 24,
                raised = r.surfaceContainerHigh,
                onDanger = r.onErrorContainer,
                sheet = r.surfaceContainerLow,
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
            ((((color ushr 24) * alpha).toInt().coerceIn(0, 255)) shl 24) or (color and 0xFFFFFF)
    }
}

/** The Material 3 colour roles the Material You look uses, as ARGB ints. */
data class MaterialRoles(
    val primary: Int,
    val onPrimary: Int,
    val secondaryContainer: Int,
    val surface: Int,
    val surfaceContainerLow: Int,
    val surfaceContainer: Int,
    val surfaceContainerHigh: Int,
    val onSurface: Int,
    val onSurfaceVariant: Int,
    val outline: Int,
    val outlineVariant: Int,
    val error: Int,
    val errorContainer: Int,
    val onErrorContainer: Int,
) {
    companion object {
        /** Wallpaper colours exist from Android 12 (API 31); 10 and 11 get the baseline palette. */
        fun usesWallpaper(sdk: Int): Boolean = sdk >= 31

        /** The Material 3 baseline roles (the values of the Material library's own baseline theme). */
        fun baseline(dark: Boolean): MaterialRoles = if (dark) {
            MaterialRoles(
                primary = 0xFFD0BCFF.toInt(), onPrimary = 0xFF381E72.toInt(), secondaryContainer = 0xFF4A4458.toInt(),
                surface = 0xFF141218.toInt(), surfaceContainerLow = 0xFF1D1B20.toInt(), surfaceContainer = 0xFF211F26.toInt(),
                surfaceContainerHigh = 0xFF2B2930.toInt(), onSurface = 0xFFE6E0E9.toInt(), onSurfaceVariant = 0xFFCAC4D0.toInt(),
                outline = 0xFF938F99.toInt(), outlineVariant = 0xFF49454F.toInt(),
                error = 0xFFF2B8B5.toInt(), errorContainer = 0xFF8C1D18.toInt(), onErrorContainer = 0xFFF9DEDC.toInt(),
            )
        } else {
            MaterialRoles(
                primary = 0xFF6750A4.toInt(), onPrimary = 0xFFFFFFFF.toInt(), secondaryContainer = 0xFFE8DEF8.toInt(),
                surface = 0xFFFEF7FF.toInt(), surfaceContainerLow = 0xFFF7F2FA.toInt(), surfaceContainer = 0xFFF3EDF7.toInt(),
                surfaceContainerHigh = 0xFFECE6F0.toInt(), onSurface = 0xFF1D1B20.toInt(), onSurfaceVariant = 0xFF49454F.toInt(),
                outline = 0xFF79747E.toInt(), outlineVariant = 0xFFCAC4D0.toInt(),
                error = 0xFFB3261E.toInt(), errorContainer = 0xFFF9DEDC.toInt(), onErrorContainer = 0xFF410E0B.toInt(),
            )
        }

        /** The roles of a Material 3 theme context (with wallpaper colours applied on 12+). */
        fun fromTheme(themed: Context): MaterialRoles {
            fun role(attr: Int) = MaterialColors.getColor(themed, attr, Color.MAGENTA)
            return MaterialRoles(
                primary = role(androidx.appcompat.R.attr.colorPrimary),
                onPrimary = role(com.google.android.material.R.attr.colorOnPrimary),
                secondaryContainer = role(com.google.android.material.R.attr.colorSecondaryContainer),
                surface = role(com.google.android.material.R.attr.colorSurface),
                surfaceContainerLow = role(com.google.android.material.R.attr.colorSurfaceContainerLow),
                surfaceContainer = role(com.google.android.material.R.attr.colorSurfaceContainer),
                surfaceContainerHigh = role(com.google.android.material.R.attr.colorSurfaceContainerHigh),
                onSurface = role(com.google.android.material.R.attr.colorOnSurface),
                onSurfaceVariant = role(com.google.android.material.R.attr.colorOnSurfaceVariant),
                outline = role(com.google.android.material.R.attr.colorOutline),
                outlineVariant = role(com.google.android.material.R.attr.colorOutlineVariant),
                error = role(androidx.appcompat.R.attr.colorError),
                errorContainer = role(com.google.android.material.R.attr.colorErrorContainer),
                onErrorContainer = role(com.google.android.material.R.attr.colorOnErrorContainer),
            )
        }
    }
}
