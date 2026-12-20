package rppg.checkin.ui

import android.content.Context
import android.content.res.ColorStateList
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.Switch
import android.widget.TextView

/** A button as in the mockup: filled, or transparent with a coloured outline. At least 44 dp high. */
fun mockButton(context: Context, text: String, bg: Int = Palette.BTN, fg: Int = Palette.TEXT, outline: Int = 0): Button =
    Button(context).apply {
        this.text = text
        isAllCaps = false
        textSize = 14f
        setTypeface(typeface, android.graphics.Typeface.BOLD)
        setTextColor(fg)
        stateListAnimator = null
        minHeight = context.dp(44)
        minimumHeight = context.dp(44)
        minWidth = 0
        minimumWidth = 0
        setPadding(context.dp(14), 0, context.dp(14), 0)
        background = if (outline != 0) rippleRect(context, 0, 10, outline, 1) else rippleRect(context, bg, 10)
    }

/** A card with a small capital heading; add content with [add]. */
class Card(context: Context, heading: String) : LinearLayout(context) {
    init {
        orientation = VERTICAL
        background = roundRect(context, Palette.CARD, 14)
        setPadding(context.dp(16), context.dp(14), context.dp(16), context.dp(14))
        addView(label(context, heading, 12f, Palette.MUTED, bold = true).apply { letterSpacing = 0.08f })
    }

    /** Adds a view with [topDp] space above it. */
    fun <T : View> add(v: T, topDp: Int = 12): T {
        addView(v, LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = context.dp(topDp) })
        return v
    }
}

/** A row of options of which one is selected; single options can be disabled. Rows are at least 44 dp high. */
class Segmented(context: Context, private val labels: List<String>, private val onPick: (Int) -> Unit) : LinearLayout(context) {
    private val views = ArrayList<TextView>()
    private var selected = -1
    private var selectedColor = Palette.BLUE
    private val enabledAt = BooleanArray(labels.size) { true }

    init {
        orientation = HORIZONTAL
        background = roundRect(context, Palette.CHIP, 10)
        setPadding(context.dp(3), context.dp(3), context.dp(3), context.dp(3))
        labels.forEachIndexed { i, text ->
            val v = TextView(context).apply {
                this.text = text
                textSize = 13f
                gravity = Gravity.CENTER
                maxLines = 2
                minHeight = context.dp(44)
                setPadding(context.dp(2), 0, context.dp(2), 0)
                setOnClickListener { if (enabledAt[i]) onPick(i) }
            }
            views += v
            addView(v, LayoutParams(0, WRAP_CONTENT, 1f).apply { if (i > 0) marginStart = context.dp(3) })
        }
        refresh()
    }

    /** Marks option [index] as the selected one (colour [color]) without calling the callback. */
    fun select(index: Int, color: Int = Palette.BLUE) {
        if (index == selected && color == selectedColor) return
        selected = index
        selectedColor = color
        refresh()
    }

    fun setOptionEnabled(index: Int, enabled: Boolean) {
        if (enabledAt[index] == enabled) return
        enabledAt[index] = enabled
        refresh()
    }

    private fun refresh() {
        views.forEachIndexed { i, v ->
            val on = i == selected
            v.background = if (on) roundRect(context, selectedColor, 8) else null
            v.setTextColor(if (!enabledAt[i]) 0xFF5A5A5A.toInt() else if (on) 0xFFFFFFFF.toInt() else 0xFFC9C9C9.toInt())
            v.setTypeface(null, if (on) android.graphics.Typeface.BOLD else android.graphics.Typeface.NORMAL)
            v.isEnabled = enabledAt[i]
        }
    }
}

/** A titled switch with a one-line explanation. [set] changes it without calling the listener. */
class SwitchRow(context: Context, title: String, subtitle: String, private val onChange: (Boolean) -> Unit) : LinearLayout(context) {
    private var quiet = false
    private val sw = Switch(context).apply {
        thumbTintList = ColorStateList(
            arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf()),
            intArrayOf(0xFFFFFFFF.toInt(), Palette.MUTED),
        )
        trackTintList = ColorStateList(
            arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf()),
            intArrayOf(Palette.GREEN, Palette.GREY),
        )
        minHeight = context.dp(44)
    }

    init {
        orientation = HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        minimumHeight = context.dp(44)
        val texts = LinearLayout(context).apply {
            orientation = VERTICAL
            addView(label(context, title, 15f))
            addView(muted(context, subtitle))
        }
        addView(texts, LayoutParams(0, WRAP_CONTENT, 1f))
        addView(sw, LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = context.dp(10) })
        sw.setOnCheckedChangeListener { _, on -> if (!quiet) onChange(on) }
        setOnClickListener { sw.toggle() }
    }

    fun set(on: Boolean) {
        if (sw.isChecked == on) return
        quiet = true
        sw.isChecked = on
        quiet = false
    }

    override fun setEnabled(enabled: Boolean) {
        super.setEnabled(enabled)
        sw.isEnabled = enabled
        alpha = if (enabled) 1f else 0.5f
    }
}

/** A small caption over an underlined text field. */
class LabeledField(context: Context, caption: String, hint: String, password: Boolean = false) : LinearLayout(context) {
    val edit = EditText(context).apply {
        this.hint = hint
        setHintTextColor(0xFF6B6B6B.toInt())
        setTextColor(Palette.TEXT)
        textSize = 15f
        setSingleLine()
        minHeight = context.dp(44)
        inputType = InputType.TYPE_CLASS_TEXT or
            if (password) InputType.TYPE_TEXT_VARIATION_PASSWORD else InputType.TYPE_TEXT_VARIATION_URI
        backgroundTintList = ColorStateList.valueOf(0xFF5A5A5A.toInt())
    }

    init {
        orientation = VERTICAL
        addView(muted(context, caption))
        addView(edit, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
    }
}

/** The thin line between parts of a card. */
fun divider(context: Context): View = View(context).apply { setBackgroundColor(Palette.DIVIDER) }
