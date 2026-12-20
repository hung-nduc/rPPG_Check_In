package rppg.checkin.ui

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import rppg.checkin.HoldProgress

/**
 * The small lock icon in a corner of the Camera screen. Press and hold it for 15 s to ask for the
 * technician PIN pad; after about 2 s a ring starts to fill so the technician sees it working.
 * Letting go early cancels ([onRelease] is called with how long it was held).
 */
@SuppressLint("ViewConstructor")
class LockButton(context: Context) : View(context) {
    /** The hold reached the end. */
    var onHoldComplete: () -> Unit = {}

    /** The finger left before the end; the argument is how long it was down, in ms. */
    var onRelease: (Long) -> Unit = {}

    private val icon = IconDrawable(IconDrawable.Kind.LOCK, 0xFFFFFFFF.toInt(), context.dp(22))
    private val disc = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Palette.SCRIM }
    private val track = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = context.dp(3).toFloat()
        color = 0x55FFFFFF
    }
    private val arc = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = context.dp(3).toFloat()
        strokeCap = Paint.Cap.ROUND
        color = Palette.AMBER
    }
    private val oval = RectF()
    private var downAt = 0L
    private var holding = false

    private val tick = object : Runnable {
        override fun run() {
            if (!holding) return
            if (HoldProgress.done(SystemClock.elapsedRealtime() - downAt)) {
                holding = false
                invalidate()
                onHoldComplete()
                return
            }
            invalidate()
            postOnAnimation(this)
        }
    }

    init {
        contentDescription = "Settings are locked. Press and hold for technician access"
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(e: MotionEvent): Boolean {
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                holding = true
                downAt = SystemClock.elapsedRealtime()
                parent?.requestDisallowInterceptTouchEvent(true)
                postOnAnimation(tick)
                invalidate()
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> if (holding) {
                holding = false
                removeCallbacks(tick)
                invalidate()
                onRelease(SystemClock.elapsedRealtime() - downAt)
            }
        }
        return true
    }

    override fun onDetachedFromWindow() {
        holding = false
        removeCallbacks(tick)
        super.onDetachedFromWindow()
    }

    override fun onDraw(canvas: Canvas) {
        val w = width.toFloat()
        val h = height.toFloat()
        canvas.drawCircle(w / 2, h / 2, minOf(w, h) / 2, disc)
        val s = icon.intrinsicWidth
        icon.setBounds(((w - s) / 2).toInt(), ((h - s) / 2).toInt(), ((w + s) / 2).toInt(), ((h + s) / 2).toInt())
        icon.draw(canvas)
        val ring = if (holding) HoldProgress.ring(SystemClock.elapsedRealtime() - downAt) else null
        if (ring != null) {
            val pad = track.strokeWidth / 2
            oval.set(pad, pad, w - pad, h - pad)
            canvas.drawArc(oval, 0f, 360f, false, track)
            canvas.drawArc(oval, -90f, 360f * ring, false, arc)
        }
    }
}
