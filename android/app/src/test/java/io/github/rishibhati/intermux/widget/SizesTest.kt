package io.github.rishibhati.intermux.widget

import org.junit.Assert.assertEquals
import org.junit.Test

/** Which layout each widget size gets (Android 10 and 11 pick it the way Android 12 does). */
class SizesTest {
    private fun board(w: Float, h: Float) = Sizes.pick(Sizes.BOARD, w, h)

    @Test
    fun boardSizes() {
        assertEquals(BoardSpec.Kind.STATUS, board(180f, 90f).kind)
        assertEquals(BoardSpec.Kind.STRIP, board(360f, 90f).kind)
        assertEquals(BoardSpec(BoardSpec.Kind.LANES, rows = 2, icons = true), board(360f, 180f))
        assertEquals(BoardSpec(BoardSpec.Kind.LANES, rows = 3, icons = true), board(360f, 220f))
        assertEquals(BoardSpec.Kind.LIST, board(360f, 320f).kind)
        // Narrow and tall: lanes without icons.
        assertEquals(BoardSpec(BoardSpec.Kind.LANES, rows = 3), board(180f, 220f))
        // Smaller than every entry: the smallest.
        assertEquals(BoardSpec.Kind.STATUS, board(20f, 20f).kind)
    }

    @Test
    fun switchSizes() {
        assertEquals(SwitchSpec(0, false), Sizes.pick(Sizes.SWITCH, 90f, 90f))
        assertEquals(SwitchSpec(2, false), Sizes.pick(Sizes.SWITCH, 180f, 90f))
        assertEquals(SwitchSpec(2, true), Sizes.pick(Sizes.SWITCH, 270f, 90f))
        assertEquals(SwitchSpec(3, true), Sizes.pick(Sizes.SWITCH, 300f, 90f))
        assertEquals(SwitchSpec(4, true), Sizes.pick(Sizes.SWITCH, 400f, 90f))
    }

    @Test
    fun simSizes() {
        assertEquals(false, Sizes.pick(Sizes.SIM, 180f, 90f))
        assertEquals(true, Sizes.pick(Sizes.SIM, 270f, 90f))
    }
}
