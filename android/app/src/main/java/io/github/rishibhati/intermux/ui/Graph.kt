package io.github.rishibhati.intermux.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Typeface
import android.view.View

/**
 * The Details traffic graph (desktop `graph`): 242 x 88 pt, three gridlines, the download history as
 * a line over a faint area, a dot on the newest sample. At most 42 samples, scaled to the peak.
 */
@android.annotation.SuppressLint("ViewConstructor") // built in code only
class Graph(context: Context, private val ui: Ui, private val tone: Tone) : View(context) {
    private var values: List<Double> = emptyList()
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val path = Path()
    private val box = RectF()

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES
        contentDescription = "Download traffic"
    }

    fun set(series: List<Double>) {
        values = series
        val peak = series.fold(PEAK_FLOOR) { a, b -> maxOf(a, b) }
        contentDescription = "Download traffic. Peak scale ${Words.rate(peak)}."
        invalidate()
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val w = MeasureSpec.getSize(widthMeasureSpec).takeIf { MeasureSpec.getMode(widthMeasureSpec) != MeasureSpec.UNSPECIFIED } ?: ui.dp(242)
        setMeasuredDimension(w, ui.dp(88))
    }

    override fun onDraw(canvas: Canvas) {
        val p = ui.p
        val w = width.toFloat()
        val h = height.toFloat()
        val r = ui.dpf(5f)
        box.set(0.5f, 0.5f, w - 0.5f, h - 0.5f)
        paint.style = Paint.Style.FILL
        paint.color = if (p.material) p.raised else p.bg
        canvas.drawRoundRect(box, r, r, paint)
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = ui.dpf(1f)
        paint.color = p.line
        for (i in 1..3) {
            val y = h / 4f * i
            canvas.drawLine(1f, y, w - 1f, y, paint)
        }
        canvas.drawRoundRect(box, r, r, paint)
        val color = p[tone]
        if (values.size < 2) {
            paint.style = Paint.Style.FILL
            paint.color = p.faint
            paint.textSize = ui.dpf(11f)
            paint.typeface = if (p.material) Typeface.create("sans-serif", Typeface.NORMAL) else Fonts.sans(context, 500)
            paint.textAlign = Paint.Align.CENTER
            canvas.drawText("Waiting for traffic samples", w / 2f, h / 2f + ui.dpf(4f), paint)
            return
        }
        val peak = values.fold(PEAK_FLOOR) { a, b -> maxOf(a, b) }
        val span = (w - ui.dpf(14f)) / (MAX - 1)
        fun x(i: Int) = w - ui.dpf(7f) - span * (values.size - 1 - i)
        fun y(v: Double) = h - ui.dpf(9f) - (v / peak).toFloat() * (h - ui.dpf(19f))
        path.reset()
        path.moveTo(x(0), h - 1f)
        values.forEachIndexed { i, v -> path.lineTo(x(i), y(v)) }
        path.lineTo(x(values.size - 1), h - 1f)
        path.close()
        paint.style = Paint.Style.FILL
        paint.color = Palette.alpha(color, 0.10f)
        canvas.drawPath(path, paint)
        path.reset()
        values.forEachIndexed { i, v -> if (i == 0) path.moveTo(x(i), y(v)) else path.lineTo(x(i), y(v)) }
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = ui.dpf(1.7f)
        paint.strokeJoin = Paint.Join.ROUND
        paint.color = color
        canvas.drawPath(path, paint)
        paint.style = Paint.Style.FILL
        canvas.drawCircle(x(values.size - 1), y(values.last()), ui.dpf(2.5f), paint)
    }

    companion object {
        const val MAX = 42
        const val PEAK_FLOOR = 32_768.0
    }
}
