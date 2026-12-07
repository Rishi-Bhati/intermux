package io.github.rishibhati.intermux.ui

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Outline
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.InsetDrawable
import android.graphics.drawable.RippleDrawable
import android.graphics.fonts.Font
import android.graphics.fonts.FontFamily
import android.text.InputType
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewOutlineProvider
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import com.google.android.material.button.MaterialButton
import com.google.android.material.button.MaterialButtonToggleGroup
import com.google.android.material.card.MaterialCardView
import com.google.android.material.checkbox.MaterialCheckBox
import com.google.android.material.chip.Chip
import com.google.android.material.chip.ChipGroup
import com.google.android.material.divider.MaterialDivider
import com.google.android.material.materialswitch.MaterialSwitch
import com.google.android.material.textfield.TextInputEditText
import com.google.android.material.textfield.TextInputLayout
import io.github.rishibhati.intermux.R
import com.google.android.material.R.attr as M
import com.google.android.material.R.style as MS

/** The desktop's two bundled fonts at any weight (both are variable fonts). */
object Fonts {
    private val cache = HashMap<String, Typeface>()

    fun sans(context: Context, weight: Int): Typeface = load(context, R.font.schibsted_grotesk, "s", weight.coerceIn(400, 900))

    fun mono(context: Context, weight: Int): Typeface = load(context, R.font.jetbrains_mono, "m", weight.coerceIn(100, 800))

    private fun load(context: Context, res: Int, tag: String, weight: Int): Typeface = synchronized(cache) {
        cache.getOrPut("$tag$weight") {
            try {
                val font = Font.Builder(context.resources, res)
                    .setWeight(weight)
                    .setFontVariationSettings("'wght' $weight")
                    .build()
                Typeface.CustomFallbackBuilder(FontFamily.Builder(font).build())
                    .setSystemFallback(if (tag == "m") "monospace" else "sans-serif")
                    .build()
            } catch (e: Exception) {
                Typeface.create(if (tag == "m") Typeface.MONOSPACE else Typeface.SANS_SERIF, weight, false)
            }
        }
    }
}

enum class ButtonKind { PRIMARY, QUIET, DANGER }

/** Corner radius of cards and panels in the Material You look. */
const val CARD_RADIUS = 20f

/**
 * View builders in the desktop's sizes, colours and radii (`ui/mod.rs`). Sizes are pt there, dp/sp here.
 * In the Material You look ([Palette.material]) the same builders return Material components, styled
 * by the Material 3 theme of [context], and text takes the Material 3 type scale and the system font.
 */
class Ui(val context: Context, val p: Palette) {
    private val density = context.resources.displayMetrics.density
    private val material = p.material

    /** The Material 3 type style nearest to a desktop size and weight. */
    private fun type(size: Float, weight: Int): Int = when {
        size >= 34f -> MS.TextAppearance_Material3_HeadlineLarge
        size >= 26f -> MS.TextAppearance_Material3_HeadlineMedium
        size >= 23.5f -> MS.TextAppearance_Material3_HeadlineSmall
        size >= 19f -> MS.TextAppearance_Material3_TitleLarge
        size >= 15f -> MS.TextAppearance_Material3_TitleMedium
        size >= 13f -> if (weight >= 600) MS.TextAppearance_Material3_TitleSmall else MS.TextAppearance_Material3_BodyMedium
        size >= 12f -> if (weight >= 550) MS.TextAppearance_Material3_LabelMedium else MS.TextAppearance_Material3_BodySmall
        else -> if (weight >= 550) MS.TextAppearance_Material3_LabelSmall else MS.TextAppearance_Material3_BodySmall
    }

    fun dp(v: Float): Int = (v * density + 0.5f).toInt()
    fun dp(v: Int): Int = dp(v.toFloat())
    fun dpf(v: Float): Float = v * density

    // ---- text --------------------------------------------------------------------------

    fun copy(label: CharSequence, size: Float, weight: Int, color: Int): TextView = TextView(context).apply {
        text = label
        if (material) {
            setTextAppearance(type(size, weight))
        } else {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, size)
            typeface = Fonts.sans(context, weight)
        }
        setTextColor(color)
        includeFontPadding = false
    }

    fun copy(label: CharSequence, size: Float, weight: Int, tone: Tone) = copy(label, size, weight, p[tone])

    fun mono(label: CharSequence, size: Float, color: Int): TextView = TextView(context).apply {
        text = label
        if (material) {
            // No mono font in this look: the system font with even-width figures.
            setTextAppearance(MS.TextAppearance_Material3_BodySmall)
            fontFeatureSettings = "tnum"
        } else {
            setTextSize(TypedValue.COMPLEX_UNIT_SP, size)
            typeface = Fonts.mono(context, 500)
        }
        setTextColor(color)
        includeFontPadding = false
    }

    fun mono(label: CharSequence, size: Float, tone: Tone) = mono(label, size, p[tone])

    fun TextView.oneLine(): TextView = apply {
        maxLines = 1
        ellipsize = TextUtils.TruncateAt.END
    }

    fun heading(title: String, detail: String, size: Float): View = col(gap = 5).apply {
        addView(copy(title, size, 700, Tone.TEXT).apply { isAccessibilityHeading = true })
        addView(copy(detail, 14f, 400, Tone.MUTED))
    }

    /** "Interfaces" above the cards, with an optional mono count on the right. */
    fun sectionHead(title: String, meta: String?): View = row(gap = 8).apply {
        addView(copy(title, 17f, 690, Tone.TEXT).apply { isAccessibilityHeading = true }, weighted())
        if (meta != null) addView(mono(meta, 11f, Tone.MUTED))
    }

    // ---- layout ------------------------------------------------------------------------

    fun col(gap: Int = 0): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        if (gap > 0) {
            showDividers = LinearLayout.SHOW_DIVIDER_MIDDLE
            dividerDrawable = spaceDrawable(0, dp(gap))
        }
    }

    fun row(gap: Int = 0): LinearLayout = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        if (gap > 0) {
            showDividers = LinearLayout.SHOW_DIVIDER_MIDDLE
            dividerDrawable = spaceDrawable(dp(gap), 0)
        }
    }

    /** Wraps children onto new lines (for button rows). */
    fun flow(gap: Int = 7): FlowLayout = FlowLayout(context, dp(gap))

    private fun spaceDrawable(w: Int, h: Int) = GradientDrawable().apply {
        setColor(0)
        setSize(w, h)
    }

    fun weighted(w: Float = 1f) = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, w)
    fun wrap() = LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT)
    fun fill() = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
    fun size(w: Int, h: Int) = LinearLayout.LayoutParams(dp(w), dp(h))

    fun rule(): View = if (material) {
        MaterialDivider(context).apply {
            dividerColor = p.line
            layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
        }
    } else View(context).apply {
        setBackgroundColor(p.line)
        layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, maxOf(1, dp(1)))
    }

    fun rect(fill: Int, radius: Float, stroke: Int = 0, strokeWidth: Float = 1f): GradientDrawable = GradientDrawable().apply {
        setColor(fill)
        cornerRadius = dpf(radius)
        if (stroke != 0) setStroke(maxOf(1, dp(strokeWidth)), stroke)
    }

    private fun oval(fill: Int) = GradientDrawable().apply {
        shape = GradientDrawable.OVAL
        setColor(fill)
    }

    /** A surface that shows the hover colour while pressed (the desktop's hover). */
    fun pressedBg(base: Drawable, pressed: Int): Drawable =
        RippleDrawable(ColorStateList.valueOf(pressed), base, null)

    /** The desktop panel: PANEL fill, LINE border, radius 8, children clipped to the corners. */
    fun panel(): LinearLayout = if (material) {
        // A tonal surface with soft corners instead of a hairline edge.
        col().apply {
            background = rect(p.panel, CARD_RADIUS)
            clipRounded(this, CARD_RADIUS)
        }
    } else col().apply {
        background = rect(p.panel, 8f, p.line)
        // Rows inside keep clear of the 1 dp border.
        val edge = maxOf(1, dp(1))
        setPadding(edge, edge, edge, edge)
        clipRounded(this, 8f)
    }

    /** The frame of a network card: a Material card in the Material You look. */
    fun cardFrame(): FrameLayout = if (material) {
        MaterialCardView(context).apply {
            setCardBackgroundColor(p.panel)
            radius = dpf(CARD_RADIUS)
            strokeWidth = 0
            cardElevation = 0f
        }
    } else FrameLayout(context)

    /** A flexible gap in a row that never makes the row taller. */
    fun spacer(): View = View(context).apply {
        layoutParams = LinearLayout.LayoutParams(0, 0, 1f)
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    /** TalkBack reads it as a button. */
    fun asButton(v: View) {
        v.accessibilityDelegate = object : View.AccessibilityDelegate() {
            override fun onInitializeAccessibilityNodeInfo(host: View, info: AccessibilityNodeInfo) {
                super.onInitializeAccessibilityNodeInfo(host, info)
                info.className = "android.widget.Button"
            }
        }
    }

    fun clipRounded(v: View, radius: Float) {
        v.outlineProvider = object : ViewOutlineProvider() {
            override fun getOutline(view: View, outline: Outline) {
                outline.setRoundRect(0, 0, view.width, view.height, dpf(radius))
            }
        }
        v.clipToOutline = true
    }

    fun padded(v: View, all: Int): View = v.apply { setPadding(dp(all), dp(all), dp(all), dp(all)) }

    // ---- controls ----------------------------------------------------------------------

    /** The desktop button: 36 pt tall, radius 5, 13 pt semibold; here inside a 48 dp touch target. */
    fun button(label: String, kind: ButtonKind = ButtonKind.QUIET, enabled: Boolean = true, onClick: () -> Unit): TextView {
        if (material) {
            // Filled for the main action, tonal for the rest, error colours for danger.
            val style = when (kind) {
                ButtonKind.PRIMARY -> M.materialButtonStyle
                ButtonKind.DANGER, ButtonKind.QUIET -> R.attr.imTonalButtonStyle
            }
            return materialButton(label, style, enabled, onClick).apply {
                // Compact so a row keeps room for the app name and its ⋯ button.
                minWidth = 0
                minimumWidth = 0
                setPaddingRelative(dp(16), paddingTop, dp(16), paddingBottom)
                if (kind == ButtonKind.DANGER && enabled) {
                    backgroundTintList = ColorStateList.valueOf(p.dangerFill)
                    setTextColor(p.onDanger)
                }
            }
        }
        val (fill, edge, color, hover) = when {
            !enabled -> listOf(p.panel, p.line, p.faint, p.panel)
            kind == ButtonKind.PRIMARY -> listOf(p.accent, p.primaryEdge, p.onAccent, p.primaryHover)
            kind == ButtonKind.DANGER -> listOf(p.dangerFill, p.dangerEdge, p[Tone.RED], p.dangerEdge)
            else -> listOf(p.panel, p.border, p.text, p.hover)
        }
        return copy(label, 13f, 600, color).apply {
            gravity = Gravity.CENTER
            minHeight = dp(48)
            minWidth = dp(48)
            // The background first: its insets would otherwise replace the padding.
            background = pressedBg(InsetDrawable(rect(fill, 5f, edge), 0, dp(4), 0, dp(4)), hover)
            setPadding(dp(12), 0, dp(12), 0)
            isEnabled = enabled
            contentDescription = label
            asButton(this)
            setOnClickListener { onClick() }
        }
    }

    /** A dialog action: a text button in the Material You look, else the desktop button. */
    fun dialogButton(label: String, kind: ButtonKind = ButtonKind.QUIET, onClick: () -> Unit): TextView {
        if (!material) return button(label, kind, onClick = onClick)
        return materialButton(label, androidx.appcompat.R.attr.borderlessButtonStyle, true, onClick).apply {
            if (kind == ButtonKind.DANGER) setTextColor(p[Tone.RED])
        }
    }

    private fun materialButton(label: String, style: Int, enabled: Boolean, onClick: () -> Unit): MaterialButton =
        MaterialButton(context, null, style).apply {
            val add = label.startsWith("+")
            text = if (add) label.removePrefix("+").trim() else label
            if (add) setIconResource(R.drawable.ic_add)
            isEnabled = enabled
            contentDescription = label
            setOnClickListener { onClick() }
        }

    /** One choice of several (Settings > Look): a segmented button in the Material You look. */
    fun segmented(labels: List<String>, selected: Int, onPick: (Int) -> Unit): View {
        if (!material) {
            return flow().apply {
                labels.forEachIndexed { i, label ->
                    addView(button(label, if (i == selected) ButtonKind.PRIMARY else ButtonKind.QUIET) { if (i != selected) onPick(i) })
                }
            }
        }
        return MaterialButtonToggleGroup(context).apply {
            isSingleSelection = true
            isSelectionRequired = true
            labels.forEachIndexed { i, label ->
                addView(MaterialButton(context, null, M.materialButtonOutlinedStyle).apply {
                    id = View.generateViewId()
                    text = label
                })
            }
            check(getChildAt(selected).id)
            addOnButtonCheckedListener { _, id, checked ->
                val i = (0 until childCount).first { getChildAt(it).id == id }
                if (checked && i != selected) onPick(i)
            }
        }
    }

    /** A row of quick picks (DNS presets): chips in the Material You look, else buttons. */
    fun picks(): ViewGroup = if (material) ChipGroup(context) else flow()

    fun pick(label: String, onClick: () -> Unit): View = if (material) {
        Chip(context, null, R.attr.imChipStyle).apply {
            text = label
            setOnClickListener { onClick() }
        }
    } else button(label) { onClick() }

    /** A square icon button (48 dp) with a tinted vector glyph. */
    fun iconButton(icon: Int, label: String, tint: Int = p.muted, onClick: (View) -> Unit): View = if (material) {
        MaterialButton(context, null, M.materialIconButtonStyle).apply {
            setIconResource(icon)
            iconTint = ColorStateList.valueOf(tint)
            contentDescription = label
            layoutParams = LinearLayout.LayoutParams(dp(48), dp(48))
            setOnClickListener { onClick(it) }
        }
    } else ImageView(context).apply {
        setImageResource(icon)
        imageTintList = ColorStateList.valueOf(tint)
        scaleType = ImageView.ScaleType.CENTER
        contentDescription = label
        background = pressedBg(rect(0, 5f), p.hover)
        asButton(this)
        layoutParams = LinearLayout.LayoutParams(dp(48), dp(48))
        setOnClickListener { onClick(it) }
    }

    /** A status word with a dot on a faint tint of its colour. */
    fun badge(label: String, tone: Tone): View {
        val color = p[tone]
        return row(gap = 6).apply {
            if (material) {
                background = rect(Palette.alpha(color, 0.14f), 12f)
                setPadding(dp(10), 0, dp(10), 0)
                minimumHeight = dp(24)
            } else {
                background = rect(Palette.alpha(color, 0.09f), 4f)
                setPadding(dp(7), 0, dp(7), 0)
                minimumHeight = dp(22)
            }
            addView(View(context).apply { background = rect(color, 3f) }, size(5, 5))
            addView(copy(label, 11f, 700, color).oneLine())
        }
    }

    /** A network's kind in a tinted square (the desktop's `mark`). */
    fun mark(glyph: Glyph, tone: Tone, large: Boolean): View {
        val color = p[tone]
        val side = if (large) 42 else 33
        return FrameLayout(context).apply {
            background = if (material) oval(Palette.alpha(color, 0.16f))
            else rect(Palette.alpha(color, 0.11f), 6f, Palette.alpha(color, 0.17f))
            addView(ImageView(context).apply {
                setImageResource(Glyphs.res(glyph))
                imageTintList = ColorStateList.valueOf(color)
            }, FrameLayout.LayoutParams(dp(if (large) 22 else 18), dp(if (large) 22 else 18), Gravity.CENTER))
            layoutParams = size(side, side)
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }
    }

    /** An app's icon on a faint square of its network's colour, else a plain window outline. */
    fun appIcon(icon: android.graphics.Bitmap?, tone: Tone, side: Int): View {
        val color = p[tone]
        return FrameLayout(context).apply {
            background = if (material) oval(Palette.alpha(color, 0.14f)) else rect(Palette.alpha(color, 0.11f), 5f)
            val image = ImageView(context)
            if (icon != null) {
                image.setImageBitmap(icon)
                addView(image, FrameLayout.LayoutParams(dp(side * 0.8f), dp(side * 0.8f), Gravity.CENTER))
            } else {
                image.setImageResource(R.drawable.ic_app)
                image.imageTintList = ColorStateList.valueOf(Palette.alpha(color, 0.74f))
                addView(image, FrameLayout.LayoutParams(dp(side * 0.8f), dp(side * 0.8f), Gravity.CENTER))
            }
            layoutParams = size(side, side)
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }
    }

    /** The desktop's label/value line in Details. */
    fun dataRow(label: String, value: String, valueColor: Int = p.text): View = row(gap = 8).apply {
        addView(copy(label, 12f, 550, Tone.FAINT))
        addView(spacer())
        addView(mono(value, 11f, valueColor).apply {
            maxLines = 2
            ellipsize = TextUtils.TruncateAt.END
            gravity = Gravity.END
        }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { leftMargin = dp(8) })
    }

    /** The desktop checkbox: an 18 pt box and a 14 pt label, the whole row pressable. */
    fun checkbox(label: String, checked: Boolean, enabled: Boolean = true, onToggle: () -> Unit): View = if (material) {
        MaterialCheckBox(context).apply {
            text = label
            isChecked = checked
            isEnabled = enabled
            minHeight = dp(48)
            setOnClickListener { onToggle() }
        }
    } else row(gap = 8).apply {
        minimumHeight = dp(48)
        val box = FrameLayout(context).apply {
            background = rect(if (checked) p.accent else p.bg, 4f, p.border)
            if (checked) addView(copy("✓", 12f, 700, p.onAccent).apply { gravity = Gravity.CENTER },
                FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        }
        addView(box, size(18, 18))
        addView(copy(label, 14f, 650, if (enabled) p.text else p.faint))
        isEnabled = enabled
        background = pressedBg(rect(0, 5f), p.hover)
        accessibilityDelegate = checkableDelegate("android.widget.CheckBox", checked)
        contentDescription = label
        setOnClickListener { onToggle() }
    }

    /** A whole panel row that flips a setting: title and hint on the left, the track on the right. */
    fun switchRow(title: String, hint: String, on: Boolean, enabled: Boolean, onToggle: () -> Unit): View = row(gap = 14).apply {
        setPadding(dp(14), dp(12), dp(14), dp(12))
        minimumHeight = dp(48)
        addView(caption(title, hint, enabled), weighted())
        if (material) {
            addView(MaterialSwitch(context).apply {
                isChecked = on
                isEnabled = enabled
                // The whole row toggles it, as in the InterMux look.
                isClickable = false
                isFocusable = false
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            }, wrap())
        } else {
            addView(Track(context, this@Ui, on, enabled), size(36, 20))
        }
        isEnabled = enabled
        background = pressedBg(rect(p.panel, 0f), p.hover)
        accessibilityDelegate = checkableDelegate("android.widget.Switch", on)
        contentDescription = title
        setOnClickListener { onToggle() }
    }

    fun caption(title: String, hint: String, enabled: Boolean = true): View = col(gap = 3).apply {
        addView(copy(title, 14f, 630, if (enabled) p.text else p.faint))
        addView(copy(hint, 12f, 450, Tone.FAINT))
    }

    /** A panel row: title and hint on the left, a control on the right. */
    fun settingRow(title: String, hint: String, enabled: Boolean, control: View): View = row(gap = 14).apply {
        setPadding(dp(14), dp(8), dp(14), dp(8))
        addView(caption(title, hint, enabled), weighted())
        addView(control)
    }

    /** A one-line message inside a panel ("No apps routed through this interface"). */
    fun quietRow(message: String, color: Int = p.faint): View = copy(message, 13f, 450, color).apply {
        minHeight = dp(41)
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(14), dp(10), dp(14), dp(10))
    }

    /** The desktop text field: label above, 38 pt box, BG fill, BORDER edge. */
    fun field(label: String, hint: String, value: String, numeric: Boolean = false): Pair<View, EditText> {
        if (material) {
            val box = TextInputLayout(context, null, M.textInputOutlinedStyle).apply {
                this.hint = label
                placeholderText = hint
                val r = dpf(12f)
                setBoxCornerRadii(r, r, r, r)
            }
            val edit = TextInputEditText(box.context).apply {
                setText(value)
                isSingleLine = true
                inputType = if (numeric) InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL else InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            }
            box.addView(edit, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
            return box to edit
        }
        val edit = EditText(context).apply {
            setText(value)
            setHint(hint)
            setHintTextColor(p.faint)
            setTextColor(p.text)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            typeface = Fonts.sans(context, 400)
            isSingleLine = true
            inputType = if (numeric) InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL else InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            background = rect(p.bg, 5f, p.border)
            setPadding(dp(10), 0, dp(10), 0)
            minHeight = dp(48)
            contentDescription = label
        }
        val box = col(gap = 6).apply {
            addView(copy(label, 13f, 600, Tone.TEXT))
            addView(edit, fill())
        }
        return box to edit
    }

    private fun checkableDelegate(className: String, checked: Boolean) = object : View.AccessibilityDelegate() {
        override fun onInitializeAccessibilityNodeInfo(host: View, info: AccessibilityNodeInfo) {
            super.onInitializeAccessibilityNodeInfo(host, info)
            info.className = className
            info.isCheckable = true
            @Suppress("DEPRECATION")
            info.isChecked = checked
        }
    }
}

/** The switch's on/off track, drawn like the desktop's (36 x 20 pt, 13 pt knob). */
@android.annotation.SuppressLint("ViewConstructor") // built in code only
class Track(context: Context, private val ui: Ui, private val on: Boolean, private val enabled: Boolean) : View(context) {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val box = RectF()

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    override fun onDraw(canvas: Canvas) {
        val p = ui.p
        val fill = when {
            on && enabled -> p.accent
            on -> Palette.alpha(p.accent, 0.35f)
            else -> p.bg
        }
        val knob = when {
            !enabled -> p.faint
            on -> p.onAccent
            else -> p.muted
        }
        val r = height / 2f
        box.set(0.5f, 0.5f, width - 0.5f, height - 0.5f)
        paint.style = Paint.Style.FILL
        paint.color = fill
        canvas.drawRoundRect(box, r, r, paint)
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = ui.dpf(1f)
        paint.color = if (on && enabled) p.primaryEdge else p.border
        canvas.drawRoundRect(box, r, r, paint)
        paint.style = Paint.Style.FILL
        paint.color = knob
        val k = ui.dpf(6.5f)
        val cx = if (on) width - ui.dpf(3f) - k else ui.dpf(3f) + k
        canvas.drawCircle(cx, height / 2f, k, paint)
    }
}

/** Lays children left to right and wraps to a new line when the width runs out. */
@android.annotation.SuppressLint("ViewConstructor") // built in code only
class FlowLayout(context: Context, private val gap: Int) : ViewGroup(context) {
    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val max = MeasureSpec.getSize(widthMeasureSpec) - paddingLeft - paddingRight
        val unbounded = MeasureSpec.getMode(widthMeasureSpec) == MeasureSpec.UNSPECIFIED
        var x = 0
        var y = 0
        var line = 0
        var widest = 0
        for (i in 0 until childCount) {
            val c = getChildAt(i)
            if (c.visibility == GONE) continue
            c.measure(MeasureSpec.makeMeasureSpec(max.coerceAtLeast(0), if (unbounded) MeasureSpec.UNSPECIFIED else MeasureSpec.AT_MOST), MeasureSpec.UNSPECIFIED)
            if (!unbounded && x > 0 && x + c.measuredWidth > max) {
                y += line + gap
                x = 0
                line = 0
            }
            x += c.measuredWidth + gap
            widest = maxOf(widest, x - gap)
            line = maxOf(line, c.measuredHeight)
        }
        val w = if (unbounded) widest else MeasureSpec.getSize(widthMeasureSpec)
        setMeasuredDimension(w + if (unbounded) paddingLeft + paddingRight else 0, y + line + paddingTop + paddingBottom)
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        val max = r - l - paddingLeft - paddingRight
        var x = 0
        var y = 0
        var line = 0
        for (i in 0 until childCount) {
            val c = getChildAt(i)
            if (c.visibility == GONE) continue
            if (x > 0 && x + c.measuredWidth > max) {
                y += line + gap
                x = 0
                line = 0
            }
            c.layout(paddingLeft + x, paddingTop + y, paddingLeft + x + c.measuredWidth, paddingTop + y + c.measuredHeight)
            x += c.measuredWidth + gap
            line = maxOf(line, c.measuredHeight)
        }
    }
}

object Glyphs {
    fun res(glyph: Glyph): Int = when (glyph) {
        Glyph.WIFI -> R.drawable.ic_g_wifi
        Glyph.UP -> R.drawable.ic_g_up
        Glyph.BOTH -> R.drawable.ic_g_both
        Glyph.VPN -> R.drawable.ic_g_vpn
        Glyph.HOME -> R.drawable.ic_g_home
    }
}
