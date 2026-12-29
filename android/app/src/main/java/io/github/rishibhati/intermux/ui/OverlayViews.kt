package io.github.rishibhati.intermux.ui

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Outline
import android.view.View
import android.view.ViewOutlineProvider
import android.widget.FrameLayout
import android.widget.ScrollView

/** Where a dialog card of the InterMux look goes. Pixels, no views, so the unit tests can check it. */
object DialogPlace {
    /** The space a dialog was placed in. */
    data class Space(val width: Int, val height: Int, val top: Int, val keyboard: Boolean)

    /**
     * Whether [now] is still the same space as [was], so the card should stay where it is.
     * On Android 11+ ([keyboardStep] == 0) the keyboard is reported in [Space.keyboard] and does
     * not resize the window. On Android 10 ([keyboardStep] > 0) the window resizes for the
     * keyboard, so small height changes (suggestions, autofill) stay in the same space while a
     * keyboard opening or closing starts a new one.
     */
    fun sameSpace(was: Space?, now: Space, keyboardStep: Int = 0): Boolean {
        if (was == null || was.width != now.width || was.top != now.top || was.keyboard != now.keyboard) return false
        return if (keyboardStep <= 0) was.height == now.height
        else kotlin.math.abs(now.height - was.height) < keyboardStep
    }

    /**
     * The card's top edge between [from] and [to] (the free space above the keyboard): in the middle,
     * or still at [kept] when only the card's height changed, so it does not move under a finger.
     */
    fun top(from: Int, to: Int, card: Int, kept: Int?): Int =
        (kept ?: (from + (to - from - card) / 2)).coerceAtMost(to - card).coerceAtLeast(from)

    /**
     * How much of the content the keyboard covers. [ime] and [bars] are the window's; [own] is the part of [bars]
     * that the content still has to leave free itself (nothing when Android already keeps it off the bars).
     */
    fun covered(ime: Int, bars: Int, own: Int): Int = maxOf(ime - (bars - own), own)

    /** The height of a card's list: smaller when the card is [over] too tall, but never under [least]. */
    fun list(want: Int, over: Int, least: Int): Int = if (over <= 0) want else maxOf(want - over, minOf(least, want))
}

/** The scrim of an open dialog. Its padding is the space the bars and the keyboard take. */
@SuppressLint("ViewConstructor")
internal class DialogScrim(context: Context, private val keyboardStep: Int = 0) : FrameLayout(context) {
    var keyboard = false
    private var space: DialogPlace.Space? = null
    private var cardTop: Int? = null

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        super.onLayout(changed, left, top, right, bottom)
        val card = getChildAt(0) ?: return
        val margins = card.layoutParams as LayoutParams
        // A keyboard that grows a line (suggestions) is not a new space; one that opens or closes is.
        val now = DialogPlace.Space(width, height, paddingTop, keyboard)
        val same = DialogPlace.sameSpace(space, now, keyboardStep)
        val place = DialogPlace.top(paddingTop + margins.topMargin, height - paddingBottom - margins.bottomMargin,
            card.height, cardTop.takeIf { same })
        if (!same) space = now
        cardTop = place
        card.offsetTopAndBottom(place - card.top)
    }
}

/** Lets a card scroll when it is taller than the space; [list], if any, gets smaller first. */
@SuppressLint("ViewConstructor")
internal class DialogScroll(context: Context, private val card: View, private val list: View?, private val least: Int, corner: Float) :
    ScrollView(context) {
    private val want = list?.layoutParams?.height ?: 0

    init {
        // The card's shadow would be cut off at this view's edge, so this view casts it.
        elevation = card.elevation
        card.elevation = 0f
        outlineProvider = object : ViewOutlineProvider() {
            override fun getOutline(view: View, outline: Outline) = outline.setRoundRect(0, 0, view.width, view.height, corner)
        }
        addView(card)
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        if (list != null) resize(list, want)
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
        if (list == null || MeasureSpec.getMode(heightMeasureSpec) == MeasureSpec.UNSPECIFIED) return
        val fits = DialogPlace.list(want, card.measuredHeight - MeasureSpec.getSize(heightMeasureSpec), least)
        if (fits == want) return
        resize(list, fits)
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    }

    private fun resize(list: View, height: Int) {
        if (list.layoutParams.height == height) return
        list.layoutParams.height = height
        // Its measured size is remembered; without this the new height would not count.
        card.forceLayout()
    }
}
