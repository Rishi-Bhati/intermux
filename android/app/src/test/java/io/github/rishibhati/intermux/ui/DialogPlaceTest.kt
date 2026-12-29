package io.github.rishibhati.intermux.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Where the dialogs of the InterMux look sit. Sizes in dp of a phone 780 high, bars 24 and 48. */
class DialogPlaceTest {
    @Test
    fun aDialogSitsInTheMiddleBelowTheHeader() {
        val top = DialogPlace.top(from = 40, to = 716, card = 352, kept = null)
        assertEquals(202, top)
        assertTrue("covers the header", top > 24 + 64)
    }

    @Test
    fun theKeyboardMovesItUpAndNeverCoversIt() {
        val to = 780 - DialogPlace.covered(ime = 300, bars = 48, own = 48) - 16
        assertEquals(464, to)
        val top = DialogPlace.top(40, to, 352, null)
        assertEquals(76, top)
        assertTrue(top + 352 <= to)
    }

    @Test
    fun aChangedHeightKeepsTheTopWhereItIs() {
        // The error line comes and goes while an address is typed.
        assertEquals(76, DialogPlace.top(40, 464, 376, kept = 76))
        assertEquals(76, DialogPlace.top(40, 464, 352, kept = 76))
        // Only as far up as it must to stay above the keyboard.
        assertEquals(64, DialogPlace.top(40, 464, 400, kept = 76))
    }

    @Test
    fun aCardAsTallAsTheSpaceStartsAtItsTop() {
        assertEquals(40, DialogPlace.top(40, 240, 200, null))
        assertEquals(40, DialogPlace.top(40, 240, 200, kept = 100))
        // No room at all: never above the status bar.
        assertEquals(40, DialogPlace.top(40, 30, 0, null))
    }

    @Test
    fun theBottomBarCountsOnce() {
        // The content reaches under the bar (Android 15 and newer).
        assertEquals(300, DialogPlace.covered(ime = 300, bars = 48, own = 48))
        // Android already keeps the content off the bar.
        assertEquals(252, DialogPlace.covered(ime = 300, bars = 48, own = 0))
        assertEquals(48, DialogPlace.covered(ime = 0, bars = 48, own = 48))
        assertEquals(0, DialogPlace.covered(ime = 0, bars = 48, own = 0))
    }

    @Test
    fun theAppListShrinksBeforeTheCardScrolls() {
        assertEquals(350, DialogPlace.list(want = 350, over = -20, least = 120))
        assertEquals(250, DialogPlace.list(want = 350, over = 100, least = 120))
        assertEquals(120, DialogPlace.list(want = 350, over = 300, least = 120))
    }

    @Test
    fun android10KeepsTheCardStillWhenTheKeyboardGrowsALine() {
        val full = DialogPlace.Space(width = 360, height = 780, top = 24, keyboard = false)
        val typing = DialogPlace.Space(width = 360, height = 480, top = 24, keyboard = false)
        val suggestions = DialogPlace.Space(width = 360, height = 440, top = 24, keyboard = false)
        val step = 100

        // Opening the keyboard resizes the window sharply: a new space, so the card re-centres.
        assertFalse(DialogPlace.sameSpace(full, typing, keyboardStep = step))
        val centered = DialogPlace.top(40, 480 - 16, card = 300, kept = null)
        assertEquals(102, centered)

        // While typing, a suggestion bar shrinks the window by 40 dp: still the same space, so the card stays put.
        assertTrue(DialogPlace.sameSpace(typing, suggestions, keyboardStep = step))
        val kept = DialogPlace.top(40, 440 - 16, card = 300, kept = centered)
        assertEquals(102, kept)

        // Closing the keyboard restores the full window: a new space, so the card re-centres.
        assertFalse(DialogPlace.sameSpace(typing, full, keyboardStep = step))

        // Android 11+ (keyboardStep == 0) keeps exact height comparison; keyboard state drives re-centring.
        assertFalse(DialogPlace.sameSpace(typing, suggestions, keyboardStep = 0))
        assertTrue(DialogPlace.sameSpace(typing.copy(keyboard = true), typing.copy(keyboard = true), keyboardStep = 0))
        assertFalse(DialogPlace.sameSpace(full, full.copy(keyboard = true), keyboardStep = 0))
    }
}
