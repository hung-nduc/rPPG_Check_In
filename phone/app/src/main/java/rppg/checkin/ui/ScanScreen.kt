package rppg.checkin.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import rppg.checkin.FRect
import rppg.checkin.ScanFlow
import rppg.checkin.ScanGeometry
import rppg.checkin.ScanState

/** What the scan screen asks of the activity. */
interface ScanActions {
    fun cancel()

    fun flip()

    fun toggleTorch()

    fun tryAgain()

    fun enterCode()
}

/** The dark scrim with a clear rounded square, the corner brackets and, on success, a green tick. */
private class ScanFrameView(context: Context) : View(context) {
    var square: RectF = RectF()
    var state: ScanState = ScanState.Looking()
        set(v) {
            field = v
            invalidate()
        }

    private val scrim = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xB8000000.toInt() }
    private val bracket = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeWidth = context.dp(4).toFloat()
    }
    private val disc = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Palette.GREEN }
    private val tick = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
        strokeWidth = context.dp(6).toFloat()
        color = 0xFFFFFFFF.toInt()
    }
    private val radius = context.dp(20).toFloat()
    private val arm = context.dp(34).toFloat()

    override fun onDraw(canvas: Canvas) {
        if (square.isEmpty) return
        val hole = Path().apply {
            fillType = Path.FillType.EVEN_ODD
            addRect(0f, 0f, width.toFloat(), height.toFloat(), Path.Direction.CW)
            addRoundRect(square, radius, radius, Path.Direction.CW)
        }
        canvas.drawPath(hole, scrim)
        bracket.color = when (state) {
            is ScanState.Success -> Palette.DOT_GREEN
            is ScanState.Failed -> Palette.DOT_RED
            ScanState.Pairing -> Palette.AMBER
            is ScanState.Looking -> 0xFFFFFFFF.toInt()
        }
        val l = square.left
        val t = square.top
        val r = square.right
        val b = square.bottom
        val d = radius * 2
        val p = Path()
        p.moveTo(l, t + arm); p.lineTo(l, t + radius); p.arcTo(RectF(l, t, l + d, t + d), 180f, 90f); p.lineTo(l + arm, t)
        p.moveTo(r - arm, t); p.lineTo(r - radius, t); p.arcTo(RectF(r - d, t, r, t + d), 270f, 90f); p.lineTo(r, t + arm)
        p.moveTo(r, b - arm); p.lineTo(r, b - radius); p.arcTo(RectF(r - d, b - d, r, b), 0f, 90f); p.lineTo(r - arm, b)
        p.moveTo(l + arm, b); p.lineTo(l + radius, b); p.arcTo(RectF(l, b - d, l + d, b), 90f, 90f); p.lineTo(l, b - arm)
        canvas.drawPath(p, bracket)
        if (state is ScanState.Success) {
            val cx = square.centerX()
            val cy = square.centerY()
            val rad = square.width() * 0.2f
            canvas.drawCircle(cx, cy, rad, disc)
            val tk = Path().apply {
                moveTo(cx - rad * 0.45f, cy + rad * 0.02f)
                lineTo(cx - rad * 0.1f, cy + rad * 0.36f)
                lineTo(cx + rad * 0.48f, cy - rad * 0.34f)
            }
            canvas.drawPath(tk, tick)
        }
    }
}

/**
 * The full-screen QR scan screen: the camera view lies under it (the activity places it on the
 * whole window), this view draws the scrim with the square, the title, hint, status line and the
 * few controls. No exposure, chips or face outlines here.
 */
class ScanScreen(context: Context, private val actions: ScanActions) : ViewGroup(context) {
    private val frameView = ScanFrameView(context)
    private val close = TextView(context).apply {
        text = "✕"
        textSize = 20f
        gravity = Gravity.CENTER
        setTextColor(0xFFFFFFFF.toInt())
        background = roundRect(context, Palette.SCRIM, 22)
        contentDescription = "Cancel"
        setOnClickListener { actions.cancel() }
    }
    private val title = label(context, "Scan the pairing code", 20f, 0xFFFFFFFF.toInt(), bold = true).apply { gravity = Gravity.CENTER }
    private val hint = label(context, "Point the camera at the QR code on the kiosk screen", 14f, 0xFFD6D6D6.toInt()).apply { gravity = Gravity.CENTER }
    private val status = label(context, "", 15f, 0xFFFFFFFF.toInt(), bold = true).apply {
        gravity = Gravity.CENTER
        setPadding(context.dp(16), context.dp(8), context.dp(16), context.dp(8))
    }
    private val tryAgain = mockButton(context, "Try again", Palette.BLUE, 0xFFFFFFFF.toInt()).apply { setOnClickListener { actions.tryAgain() } }
    private val flip = mockButton(context, "Flip camera", Palette.SCRIM, 0xFFFFFFFF.toInt()).apply { setOnClickListener { actions.flip() } }
    private val flash = mockButton(context, "Flash off", Palette.SCRIM, 0xFFFFFFFF.toInt()).apply { setOnClickListener { actions.toggleTorch() } }
    private val enterCode = TextView(context).apply {
        text = "Enter a code instead"
        textSize = 14f
        gravity = Gravity.CENTER
        setTextColor(0xFF8DB8F0.toInt())
        paintFlags = paintFlags or Paint.UNDERLINE_TEXT_FLAG
        minHeight = context.dp(44)
        setPadding(context.dp(12), 0, context.dp(12), 0)
        setOnClickListener { actions.enterCode() }
    }

    private var insets = android.graphics.Rect()
    private var state: ScanState = ScanState.Looking()

    /** The alignment square in this view's coordinates (also the preview's, which lies under it); set on layout. */
    @Volatile var square: FRect? = null
        private set

    init {
        setBackgroundColor(0)
        for (v in listOf(frameView, close, title, hint, status, tryAgain, flip, flash, enterCode)) addView(v)
        show(ScanState.Looking())
    }

    /** The system bars and camera cut-out the controls keep clear of. */
    fun setInsets(l: Int, t: Int, r: Int, b: Int) {
        insets = android.graphics.Rect(l, t, r, b)
        requestLayout()
    }

    fun show(s: ScanState) {
        state = s
        frameView.state = s
        status.text = ScanFlow.status(s)
        val color = when (s) {
            is ScanState.Success -> Palette.GREEN
            is ScanState.Failed -> Palette.RED
            ScanState.Pairing -> Palette.AMBER
            is ScanState.Looking -> if (s.note.isEmpty()) Palette.SCRIM else Palette.ORANGE
        }
        status.setTextColor(if (s == ScanState.Pairing) Palette.DARK_TEXT else 0xFFFFFFFF.toInt())
        status.background = roundRect(context, color, 20)
        tryAgain.visibility = if (ScanFlow.showsTryAgain(s)) View.VISIBLE else View.GONE
        val busy = s is ScanState.Success
        flip.isEnabled = !busy
        flash.isEnabled = !busy
        enterCode.isEnabled = !busy
        requestLayout()
    }

    /** The Flash button follows the real torch state; hidden if the camera has no flash. */
    fun showTorch(on: Boolean, available: Boolean) {
        flash.text = if (on) "Flash on" else "Flash off"
        flash.visibility = if (available) View.VISIBLE else View.GONE
    }

    private fun measureKid(v: View, maxW: Int) {
        v.measure(MeasureSpec.makeMeasureSpec(maxW, MeasureSpec.AT_MOST), MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED))
    }

    override fun onMeasure(widthSpec: Int, heightSpec: Int) {
        setMeasuredDimension(MeasureSpec.getSize(widthSpec), MeasureSpec.getSize(heightSpec))
    }

    private fun place(v: View, cx: Int, top: Int): Int {
        val x = cx - v.measuredWidth / 2
        v.layout(x, top, x + v.measuredWidth, top + v.measuredHeight)
        return top + v.measuredHeight
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        val w = r - l
        val h = b - t
        frameView.layout(0, 0, w, h)
        val sq = ScanGeometry.square(w.toFloat(), h.toFloat())
        square = sq
        frameView.square = RectF(sq.left, sq.top, sq.right, sq.bottom)
        val gap = dp(12)
        val land = w > h
        val closeSize = dp(44)
        close.measure(MeasureSpec.makeMeasureSpec(closeSize, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(closeSize, MeasureSpec.EXACTLY))
        close.layout(insets.left + gap, insets.top + gap, insets.left + gap + closeSize, insets.top + gap + closeSize)
        val buttonsW = dp(150)
        for (v in listOf(flip, flash)) v.measure(MeasureSpec.makeMeasureSpec(buttonsW, MeasureSpec.AT_MOST), MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED))
        val bw = maxOf(flip.measuredWidth, flash.measuredWidth)
        for (v in listOf(flip, flash)) v.measure(MeasureSpec.makeMeasureSpec(bw, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED))
        if (!land) {
            val maxW = w - insets.left - insets.right - dp(48)
            val cx = (insets.left + w - insets.right) / 2
            for (v in listOf(title, hint, status, tryAgain, enterCode)) measureKid(v, maxW)
            val hintTop = sq.top.toInt() - gap - hint.measuredHeight
            place(hint, cx, hintTop)
            place(title, cx, hintTop - dp(6) - title.measuredHeight)
            var y = place(status, cx, sq.bottom.toInt() + dp(16))
            if (tryAgain.visibility == View.VISIBLE) y = place(tryAgain, cx, y + gap)
            val bottom = h - insets.bottom - gap
            val rowTop = bottom - flip.measuredHeight
            val rowW = if (flash.visibility == View.VISIBLE) bw * 2 + gap else bw
            var x = cx - rowW / 2
            flip.layout(x, rowTop, x + bw, rowTop + flip.measuredHeight)
            if (flash.visibility == View.VISIBLE) {
                x += bw + gap
                flash.layout(x, rowTop, x + bw, rowTop + flash.measuredHeight)
            }
            place(enterCode, cx, maxOf(y + gap, rowTop - gap - enterCode.measuredHeight))
        } else {
            val colLeft = sq.right.toInt() + dp(32)
            val colRight = w - insets.right - dp(24)
            val maxW = colRight - colLeft
            val cx = (colLeft + colRight) / 2
            for (v in listOf(title, hint, status, tryAgain, enterCode)) measureKid(v, maxW)
            var total = title.measuredHeight + hint.measuredHeight + status.measuredHeight + enterCode.measuredHeight + flip.measuredHeight + dp(6) + dp(16) * 3
            if (tryAgain.visibility == View.VISIBLE) total += tryAgain.measuredHeight + gap
            var y = maxOf(insets.top + gap, (h - total) / 2)
            y = place(title, cx, y)
            y = place(hint, cx, y + dp(6))
            y = place(status, cx, y + dp(16))
            if (tryAgain.visibility == View.VISIBLE) y = place(tryAgain, cx, y + gap)
            y = place(enterCode, cx, y + dp(16))
            val rowTop = y + dp(16)
            val rowW = if (flash.visibility == View.VISIBLE) bw * 2 + gap else bw
            var x = cx - rowW / 2
            flip.layout(x, rowTop, x + bw, rowTop + flip.measuredHeight)
            if (flash.visibility == View.VISIBLE) {
                x += bw + gap
                flash.layout(x, rowTop, x + bw, rowTop + flash.measuredHeight)
            }
        }
    }
}
