package rppg.checkin.ui

import android.content.Context
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.TextView

/** Builds chip views from [ChipSpec]. */
object Chips {
    private fun bg(style: ChipStyle) = when (style) {
        ChipStyle.NEUTRAL -> Palette.CHIP
        ChipStyle.GREEN -> Palette.GREEN
        ChipStyle.AMBER -> Palette.AMBER
        ChipStyle.BLUE -> Palette.BLUE
        ChipStyle.ORANGE -> Palette.ORANGE
        ChipStyle.RED -> Palette.RED
        ChipStyle.TEAL -> Palette.TEAL
        ChipStyle.GREY -> Palette.GREY
    }

    private fun fg(style: ChipStyle) = if (style == ChipStyle.AMBER) Palette.DARK_TEXT else if (style == ChipStyle.NEUTRAL || style == ChipStyle.GREY) Palette.TEXT else 0xFFFFFFFF.toInt()

    fun make(context: Context, spec: ChipSpec): TextView = TextView(context).also { apply(it, spec) }

    fun apply(v: TextView, spec: ChipSpec, background: Int? = null) {
        val c = v.context
        v.text = spec.text
        v.textSize = 13f
        v.setTextColor(fg(spec.style))
        v.setSingleLine()
        v.ellipsize = android.text.TextUtils.TruncateAt.END
        v.gravity = Gravity.CENTER_VERTICAL
        v.background = roundRect(c, background ?: bg(spec.style), 999)
        v.setPadding(c.dp(10), c.dp(5), c.dp(10), c.dp(5))
        val icon = when (spec.icon) {
            ChipIcon.NONE -> null
            ChipIcon.LOCK -> IconDrawable(IconDrawable.Kind.LOCK, fg(spec.style), c.dp(14), 2.4f)
            ChipIcon.DOT_GREEN -> IconDrawable(IconDrawable.Kind.DOT, Palette.DOT_GREEN, c.dp(8))
            ChipIcon.DOT_AMBER -> IconDrawable(IconDrawable.Kind.DOT, Palette.AMBER, c.dp(8))
            ChipIcon.DOT_RED -> IconDrawable(IconDrawable.Kind.DOT, Palette.DOT_RED, c.dp(8))
            ChipIcon.DOT_GREY -> IconDrawable(IconDrawable.Kind.DOT, Palette.MUTED, c.dp(8))
        }
        icon?.setBounds(0, 0, icon.intrinsicWidth, icon.intrinsicHeight)
        v.setCompoundDrawablesRelative(icon, null, null, null)
        v.compoundDrawablePadding = c.dp(6)
    }
}

/** Children left to right, wrapping onto new rows; with [stacked] one child per row (the landscape column). */
class FlowLayout(context: Context, private val hGapDp: Int = 6, private val vGapDp: Int = 6) : ViewGroup(context) {
    var stacked = false
        set(value) {
            if (field != value) {
                field = value
                requestLayout()
            }
        }

    override fun onMeasure(widthSpec: Int, heightSpec: Int) {
        val maxW = MeasureSpec.getSize(widthSpec) - paddingLeft - paddingRight
        val hg = context.dp(hGapDp)
        val vg = context.dp(vGapDp)
        var x = 0
        var y = 0
        var rowH = 0
        var widest = 0
        for (i in 0 until childCount) {
            val c = getChildAt(i)
            if (c.visibility == View.GONE) continue
            c.measure(MeasureSpec.makeMeasureSpec(maxW, MeasureSpec.AT_MOST), MeasureSpec.UNSPECIFIED)
            val w = c.measuredWidth
            if (x > 0 && (stacked || x + hg + w > maxW)) {
                y += rowH + vg
                x = 0
                rowH = 0
            }
            if (x > 0) x += hg
            x += w
            rowH = maxOf(rowH, c.measuredHeight)
            widest = maxOf(widest, x)
        }
        val h = y + rowH + paddingTop + paddingBottom
        setMeasuredDimension(resolveSize(widest + paddingLeft + paddingRight, widthSpec), h)
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        val maxW = r - l - paddingLeft - paddingRight
        val hg = context.dp(hGapDp)
        val vg = context.dp(vGapDp)
        var x = 0
        var y = 0
        var rowH = 0
        for (i in 0 until childCount) {
            val c = getChildAt(i)
            if (c.visibility == View.GONE) continue
            val w = c.measuredWidth
            if (x > 0 && (stacked || x + hg + w > maxW)) {
                y += rowH + vg
                x = 0
                rowH = 0
            }
            if (x > 0) x += hg
            c.layout(paddingLeft + x, paddingTop + y, paddingLeft + x + w, paddingTop + y + c.measuredHeight)
            x += w
            rowH = maxOf(rowH, c.measuredHeight)
        }
    }
}
