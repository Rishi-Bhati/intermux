package io.github.rishibhati.intermux.debug

import android.graphics.Rect
import android.os.Build
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.inspector.WindowInspector
import android.widget.AbsListView
import android.widget.ScrollView
import android.widget.TextView
import androidx.core.widget.NestedScrollView
import org.json.JSONArray
import org.json.JSONObject

/**
 * Debug builds only, for `android/screens/screens.py`: every text InterMux shows now, in every window
 * (page, dialog, sheet, menu, widgets on [WidgetStageActivity]), and what is wrong with it.
 *
 * - `cut`: part of a line is outside its view or a parent that does not scroll.
 * - `bar`: it is under the status bar or the navigation bar, or off the screen.
 * - `ellipsis`: it ends in "…" although the text is longer. Wanted for long names, so only listed.
 */
object LayoutCheck {
    private const val SLACK = 2

    fun report(): JSONObject {
        val texts = JSONArray()
        val problems = JSONArray()
        val roots = WindowInspector.getGlobalWindowViews().filter { it.windowVisibility == View.VISIBLE && it.isShown && it.width > 0 }
        val safe = safeArea(roots)
        for (root in roots) walk(root) { v -> check(v, root, safe, texts, problems) }
        return JSONObject().put("windows", roots.size).put("texts", texts).put("problems", problems)
    }

    private fun walk(v: View, visit: (TextView) -> Unit) {
        if (v.visibility != View.VISIBLE || v.alpha == 0f) return
        if (v is TextView) visit(v)
        if (v is ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i), visit)
    }

    /** The screen without its bars, in screen pixels. */
    private fun safeArea(roots: List<View>): Rect? {
        val view = roots.maxByOrNull { it.width * it.height } ?: return null
        val metrics = view.resources.displayMetrics
        val insets = view.rootWindowInsets ?: return null
        val at = IntArray(2).also(view::getLocationOnScreen)
        val area = Rect(at[0], at[1], at[0] + view.width, at[1] + view.height)
        if (Build.VERSION.SDK_INT >= 30) {
            val bars = insets.getInsets(WindowInsets.Type.systemBars())
            area.left += bars.left; area.top += bars.top; area.right -= bars.right; area.bottom -= bars.bottom
        } else {
            @Suppress("DEPRECATION")
            area.set(
                area.left + insets.stableInsetLeft, area.top + insets.stableInsetTop,
                area.right - insets.stableInsetRight, area.bottom - insets.stableInsetBottom,
            )
        }
        return area.takeIf { it.width() > metrics.density }
    }

    private fun scrolls(v: View) = v is ScrollView || v is NestedScrollView || v is AbsListView

    private fun check(v: TextView, root: View, safe: Rect?, texts: JSONArray, problems: JSONArray) {
        val text = v.text?.toString().orEmpty()
        val layout = v.layout ?: return
        if (text.isBlank() || v.width == 0 || v.height == 0) return
        val lines = layout.lineCount.coerceAtMost(if (v.maxLines > 0) v.maxLines else Int.MAX_VALUE)
        if (lines == 0) return

        // The drawn lines, in the view's own pixels.
        val left = v.totalPaddingLeft - v.scrollX
        val top = v.totalPaddingTop - v.scrollY
        val box = Rect(Int.MAX_VALUE, top, Int.MIN_VALUE, top + layout.getLineBottom(lines - 1))
        for (i in 0 until lines) {
            box.left = minOf(box.left, left + layout.getLineLeft(i).toInt())
            box.right = maxOf(box.right, left + layout.getLineRight(i).toInt())
        }

        var cut = 0
        var scrolled = false
        var at: View = v
        while (true) {
            val sideways = maxOf(-box.left, box.right - at.width)
            val upDown = maxOf(-box.top, box.bottom - at.height)
            if (scrolls(at)) {
                // The rest is a scroll away; what is left is checked further up.
                if (!box.intersect(0, 0, at.width, at.height)) return
                scrolled = true
                cut = maxOf(cut, sideways)
            } else {
                cut = maxOf(cut, sideways, upDown)
            }
            if (at === root) break
            box.offset(at.left + at.translationX.toInt(), at.top + at.translationY.toInt())
            val parent = at.parent as? View ?: break
            box.offset(-parent.scrollX, -parent.scrollY)
            at = parent
        }
        val origin = IntArray(2).also(root::getLocationOnScreen)
        box.offset(origin[0], origin[1])

        texts.put(JSONObject().put("text", text).put("at", bounds(box)))
        fun problem(kind: String, by: Int) = problems.put(
            JSONObject().put("kind", kind).put("text", text).put("by", by).put("at", bounds(box)).put("window", windowName(root)),
        )
        if (cut > SLACK) problem("cut", cut)
        val hidden = safe?.let { maxOf(it.left - box.left, box.right - it.right, maxOf(it.top - box.top, box.bottom - it.bottom)) } ?: 0
        if (hidden > SLACK && !scrolled) problem("bar", hidden)
        val dots = (0 until lines).sumOf { layout.getEllipsisCount(it) }
        if (dots > 0) problem("ellipsis", dots)
    }

    private fun bounds(r: Rect) = JSONArray(listOf(r.left, r.top, r.right, r.bottom))

    private fun windowName(root: View): String =
        (root.layoutParams as? android.view.WindowManager.LayoutParams)?.title?.toString().orEmpty().substringAfterLast('.')
}
