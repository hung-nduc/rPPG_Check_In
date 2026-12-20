package rppg.checkin.ui

import android.graphics.Canvas
import android.graphics.ColorFilter
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.RectF
import android.graphics.drawable.Drawable
import androidx.core.graphics.PathParser

/** The mockup's line icons, drawn from the same 24 x 24 paths. */
class IconDrawable(private val kind: Kind, private var color: Int, private val sizePx: Int, private val strokeW: Float = 2f) : Drawable() {
    enum class Kind { CAMERA, HEART, GEAR, LOCK, DOT }

    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }

    override fun setTint(c: Int) {
        color = c
        invalidateSelf()
    }

    override fun getIntrinsicWidth() = sizePx

    override fun getIntrinsicHeight() = sizePx

    override fun draw(canvas: Canvas) {
        val b = bounds
        paint.color = color
        paint.strokeWidth = strokeW
        paint.style = Paint.Style.STROKE
        canvas.save()
        canvas.translate(b.left.toFloat(), b.top.toFloat())
        val s = b.width() / 24f
        canvas.scale(s, s)
        when (kind) {
            Kind.CAMERA -> {
                canvas.drawPath(path("M4 7h3l2-2h6l2 2h3v12H4z"), paint)
                canvas.drawCircle(12f, 13f, 3.5f, paint)
            }
            Kind.HEART -> canvas.drawPath(path("M12 20s-7-4.4-7-10a4 4 0 0 1 7-2.6A4 4 0 0 1 19 10c0 5.6-7 10-7 10z"), paint)
            Kind.GEAR -> {
                canvas.drawCircle(12f, 12f, 3f, paint)
                canvas.drawPath(path("M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1 7 17M17 7l2.1-2.1"), paint)
            }
            Kind.LOCK -> {
                canvas.drawRoundRect(RectF(5f, 11f, 19f, 21f), 2f, 2f, paint)
                canvas.drawPath(path("M8 11V8a4 4 0 0 1 8 0v3"), paint)
            }
            Kind.DOT -> {
                paint.style = Paint.Style.FILL
                canvas.drawCircle(12f, 12f, 12f, paint)
            }
        }
        canvas.restore()
    }

    private fun path(d: String): Path = PathParser.createPathFromPathData(d)

    override fun setAlpha(alpha: Int) {
        paint.alpha = alpha
    }

    override fun setColorFilter(colorFilter: ColorFilter?) {
        paint.colorFilter = colorFilter
    }

    @Deprecated("Deprecated in Java")
    override fun getOpacity() = PixelFormat.TRANSLUCENT
}
