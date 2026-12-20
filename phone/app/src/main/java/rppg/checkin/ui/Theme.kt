package rppg.checkin.ui

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.view.View
import android.widget.TextView

/** The colours of the approved mockup (dark theme, Roboto from the system). */
object Palette {
    val BG = 0xFF0B0B0B.toInt()
    val CARD = 0xFF191919.toInt()
    val CHIP = 0xFF232323.toInt()
    val GREEN = 0xFF0B7D1C.toInt()
    val AMBER = 0xFFFBB315.toInt()
    val BLUE = 0xFF1F6FC2.toInt()
    val ORANGE = 0xFFC2521A.toInt()
    val RED = 0xFFB83233.toInt()
    val TEAL = 0xFF00806A.toInt()
    val GREY = 0xFF3A3A3A.toInt()
    val TEXT = 0xFFEFEFEF.toInt()
    val MUTED = 0xFF9C9C9C.toInt()
    val DARK_TEXT = 0xFF111111.toInt()
    val NAV = 0xFF151515.toInt()
    val NAV_LINE = 0xFF262626.toInt()
    val PILL = 0xFF1F3A5C.toInt()
    val BTN = 0xFF2A2A2A.toInt()
    val DIVIDER = 0xFF2A2A2A.toInt()
    val DOT_GREEN = 0xFF0AAC23.toInt()
    val DOT_RED = 0xFFDC3C3D.toInt()
    val RING_TRACK = 0xFF2A2A2A.toInt()
    val WARN_BG = 0xFF3A2E0A.toInt()
    val WARN_TEXT = 0xFFFBE3A6.toInt()
    val SOFT_RED = 0xFFF0A0A0.toInt()
    val WAVE = 0xFF338CED.toInt()
    val SCRIM = 0x99000000.toInt()
}

/** Density-independent pixels to pixels. */
fun Context.dp(v: Number): Int = (v.toFloat() * resources.displayMetrics.density + 0.5f).toInt()

fun View.dp(v: Number): Int = context.dp(v)

/** A rounded rectangle, optionally with an outline. */
fun roundRect(context: Context, color: Int, radiusDp: Number, strokeColor: Int = 0, strokeDp: Number = 0): GradientDrawable =
    GradientDrawable().apply {
        shape = GradientDrawable.RECTANGLE
        cornerRadius = context.dp(radiusDp).toFloat()
        setColor(color)
        if (strokeDp.toInt() > 0) setStroke(context.dp(strokeDp), strokeColor)
    }

/** The same with a light ripple, for tappable things. */
fun rippleRect(context: Context, color: Int, radiusDp: Number, strokeColor: Int = 0, strokeDp: Number = 0): RippleDrawable =
    RippleDrawable(ColorStateList.valueOf(0x33FFFFFF), roundRect(context, color, radiusDp, strokeColor, strokeDp), null)

/** A text view in the mockup's style: colour and size in sp. */
fun label(context: Context, text: CharSequence, sizeSp: Float = 14f, color: Int = Palette.TEXT, bold: Boolean = false): TextView =
    TextView(context).apply {
        this.text = text
        textSize = sizeSp
        setTextColor(color)
        if (bold) setTypeface(typeface, android.graphics.Typeface.BOLD)
    }

/** The grey explanatory text under a heading. */
fun muted(context: Context, text: CharSequence = ""): TextView =
    label(context, text, 13f, Palette.MUTED).apply { setLineSpacing(0f, 1.15f) }
