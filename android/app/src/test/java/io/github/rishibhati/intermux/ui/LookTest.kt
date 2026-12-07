package io.github.rishibhati.intermux.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The look setting and the Material You palette's Android 10–11 path (the baseline roles). */
class LookTest {
    @Test
    fun parsesTheSavedLookAndDefaultsToInterMux() {
        assertEquals(Look.INTERMUX, Look.parse(null))
        assertEquals(Look.INTERMUX, Look.parse("intermux"))
        assertEquals(Look.MATERIAL, Look.parse("material"))
        assertEquals(Look.INTERMUX, Look.parse("something else"))
        for (look in Look.entries) assertEquals(look, Look.parse(look.key))
    }

    @Test
    fun theLookPreferenceKeyAndValuesAreStable() {
        // Saved preferences survive app updates: never rename these without a migration.
        assertEquals("look", Look.PREF)
        assertEquals(listOf("intermux", "material"), Look.entries.map { it.key })
        assertEquals(Look.INTERMUX, Look.parse(Look.entries.first().key))
        assertEquals(Look.MATERIAL, Look.parse(Look.entries.last().key))
    }

    @Test
    fun wallpaperColoursOnlyFromAndroid12() {
        assertFalse(MaterialRoles.usesWallpaper(29))
        assertFalse(MaterialRoles.usesWallpaper(30))
        assertTrue(MaterialRoles.usesWallpaper(31))
        assertTrue(MaterialRoles.usesWallpaper(37))
    }

    @Test
    fun baselineRolesAreTheMaterial3Baseline() {
        val light = MaterialRoles.baseline(dark = false)
        assertEquals(0xFF6750A4.toInt(), light.primary)
        assertEquals(0xFFFEF7FF.toInt(), light.surface)
        assertEquals(0xFF1D1B20.toInt(), light.onSurface)
        val dark = MaterialRoles.baseline(dark = true)
        assertEquals(0xFFD0BCFF.toInt(), dark.primary)
        assertEquals(0xFF141218.toInt(), dark.surface)
        assertEquals(0xFFE6E0E9.toInt(), dark.onSurface)
    }

    @Test
    fun baselineTextIsReadableOnEverySurface() {
        for (dark in listOf(false, true)) {
            val r = MaterialRoles.baseline(dark)
            for (surface in listOf(r.surface, r.surfaceContainerLow, r.surfaceContainer, r.surfaceContainerHigh)) {
                assertTrue("onSurface on $surface (dark=$dark)", contrast(r.onSurface, surface) >= 7.0)
                assertTrue("onSurfaceVariant on $surface (dark=$dark)", contrast(r.onSurfaceVariant, surface) >= 4.5)
            }
            assertTrue(contrast(r.onPrimary, r.primary) >= 4.5)
            assertTrue(contrast(r.onErrorContainer, r.errorContainer) >= 4.5)
        }
    }

    @Test
    fun baselinePaletteMapsRolesOntoTheScreenTokens() {
        for (dark in listOf(false, true)) {
            val r = MaterialRoles.baseline(dark)
            val p = Palette.fromRoles(r, dark, themed = null)
            assertTrue(p.material)
            assertEquals(dark, p.dark)
            assertEquals(r.surface, p.bg)
            assertEquals(r.surfaceContainer, p.panel)
            assertEquals(r.surfaceContainerHigh, p.raised)
            assertEquals(r.surfaceContainerLow, p.sheet)
            assertEquals(r.secondaryContainer, p.active)
            assertEquals(r.outlineVariant, p.line)
            assertEquals(r.onSurface, p.text)
            assertEquals(r.onSurfaceVariant, p.muted)
            assertEquals(r.outline, p.faint)
            assertEquals(r.primary, p.accent)
            assertEquals(r.primary, p.focus)
            assertEquals(r.error, p[Tone.RED])
            assertEquals(r.onPrimary, p.onAccent)
            assertEquals(r.errorContainer, p.dangerFill)
            assertEquals(r.onErrorContainer, p.onDanger)
            // The pressed colour is the text colour at 10 %.
            assertEquals(r.onSurface and 0xFFFFFF, p.hover and 0xFFFFFF)
            assertEquals(25, p.hover ushr 24)
        }
    }

    @Test
    fun alphaKeepsTheColourAndScalesItsAlpha() {
        assertEquals(0x80123456.toInt(), Palette.alpha(0xFF123456.toInt(), 128f / 255f + 0.001f))
        assertEquals(0x00123456, Palette.alpha(0xFF123456.toInt(), 0f))
        assertEquals(0xFF123456.toInt(), Palette.alpha(0xFF123456.toInt(), 1f))
    }

    private fun luminance(c: Int): Double {
        fun ch(v: Int): Double {
            val s = v / 255.0
            return if (s <= 0.03928) s / 12.92 else Math.pow((s + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * ch((c shr 16) and 0xFF) + 0.7152 * ch((c shr 8) and 0xFF) + 0.0722 * ch(c and 0xFF)
    }

    private fun contrast(a: Int, b: Int): Double {
        val (hi, lo) = listOf(luminance(a), luminance(b)).sortedDescending()
        return (hi + 0.05) / (lo + 0.05)
    }
}
