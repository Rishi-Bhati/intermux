package io.github.rishibhati.intermux.ui

import org.junit.Assert.assertEquals
import org.junit.Test

/** Where the row menu opens: all of it on the screen, or as much as fits (it scrolls then). */
class MenuPlaceTest {
    private fun place(anchorTop: Int, height: Int, top: Int = 100, bottom: Int = 2000) =
        MenuPlace.of(anchorTop, anchorTop + 120, height, top, bottom)

    @Test
    fun opensUnderTheButton() = assertEquals(MenuPlace(620, 700), place(500, 700))

    @Test
    fun opensAboveNearTheBottom() = assertEquals(MenuPlace(1000, 700), place(1700, 700))

    @Test
    fun takesTheLastPixelBelow() {
        assertEquals(MenuPlace(1300, 700), place(1180, 700))
        assertEquals(MenuPlace(481, 700), place(1181, 700))
    }

    @Test
    fun scrollsOnTheLargerSideWhenItFitsNeitherWay() {
        assertEquals("below", MenuPlace(420, 580), place(300, 700, bottom = 1000))
        assertEquals("above", MenuPlace(100, 500), place(600, 700, bottom = 1000))
    }

    @Test
    fun scrollsWhereTheButtonIsHalfHidden() = assertEquals(MenuPlace(100, 850), place(950, 1200, bottom = 1000))
}
