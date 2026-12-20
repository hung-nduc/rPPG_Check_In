package rppg.checkin.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import kotlin.math.abs

/** The ring with the heart rate in it: a track, an arc coloured by quality, the number and a caption. */
class RingView(context: Context) : View(context) {
    private val track = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        color = Palette.RING_TRACK
    }
    private val arc = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE }
    private val bigPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Palette.TEXT
        textAlign = Paint.Align.CENTER
        typeface = android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL)
    }
    private val capPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Palette.MUTED
        textAlign = Paint.Align.CENTER
    }
    private var big = "--"
    private var caption = ""
    private var tone = HeartTone.WEAK
    private var fraction = 0f

    fun show(v: HeartView) {
        if (v.big == big && v.caption == caption && v.tone == tone && v.fraction == fraction) return
        big = v.big
        caption = v.caption
        tone = v.tone
        fraction = v.fraction
        contentDescription = "$big, $caption"
        invalidate()
    }

    override fun onMeasure(w: Int, h: Int) {
        val s = context.dp(170)
        setMeasuredDimension(s, s)
    }

    override fun onDraw(canvas: Canvas) {
        val d = resources.displayMetrics.density
        val stroke = 12 * d
        track.strokeWidth = stroke
        arc.strokeWidth = stroke
        arc.strokeCap = Paint.Cap.BUTT
        arc.color = when (tone) {
            HeartTone.GOOD -> Palette.DOT_GREEN
            HeartTone.FAIR -> Palette.AMBER
            HeartTone.WEAK -> Palette.DOT_RED
        }
        val inset = stroke / 2 + d
        val box = RectF(inset, inset, width - inset, height - inset)
        canvas.drawOval(box, track)
        if (fraction > 0f) canvas.drawArc(box, -90f, 360f * fraction, false, arc)
        bigPaint.textSize = 58 * d
        capPaint.textSize = 13 * d
        canvas.drawText(big, width / 2f, height / 2f + 8 * d, bigPaint)
        canvas.drawText(caption, width / 2f, height / 2f + 36 * d, capPaint)
    }
}

/** The last seconds of the pulse as a line; empty until the chain has a window. */
class WaveView(context: Context) : View(context) {
    private val line = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        color = Palette.WAVE
        strokeWidth = 2 * context.resources.displayMetrics.density
        strokeJoin = Paint.Join.ROUND
    }
    private val flat = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        color = Palette.RING_TRACK
        strokeWidth = 2 * context.resources.displayMetrics.density
    }
    private var data: DoubleArray? = null

    fun show(d: DoubleArray?) {
        data = d
        invalidate()
    }

    override fun onMeasure(w: Int, h: Int) {
        setMeasuredDimension(resolveSize(context.dp(100), w), context.dp(72))
    }

    override fun onDraw(canvas: Canvas) {
        val d = data
        val mid = height / 2f
        if (d == null || d.size < 2) {
            canvas.drawLine(0f, mid, width.toFloat(), mid, flat)
            return
        }
        var peak = 1e-9
        for (v in d) if (!v.isNaN()) peak = maxOf(peak, abs(v))
        val path = Path()
        var started = false
        for (i in d.indices) {
            if (d[i].isNaN()) {
                started = false
                continue
            }
            val x = i * (width - 1f) / (d.size - 1)
            val y = mid - (d[i] / peak).toFloat() * (height / 2f - 4 * resources.displayMetrics.density)
            if (!started) path.moveTo(x, y) else path.lineTo(x, y)
            started = true
        }
        canvas.drawPath(path, line)
    }
}

/**
 * The Heart rate screen: the phone's own estimate in a ring, its quality, the pulse, a small
 * live picture (the [slot], over which the activity places the camera view) and the hub's number.
 */
class HeartScreen(context: Context, private val onScrolled: () -> Unit) : ScrollView(context) {
    /** The empty rectangle the camera view is laid over; kept transparent. */
    val slot = View(context)

    private val title = label(context, "Heart rate on this phone", 22f, bold = true)
    private val banner = TextView(context).apply {
        textSize = 14f
        setLineSpacing(0f, 1.15f)
        setTextColor(Palette.WARN_TEXT)
        background = roundRect(context, Palette.WARN_BG, 12, Palette.AMBER, 1)
        setPadding(context.dp(12), context.dp(10), context.dp(12), context.dp(10))
        text = android.text.SpannableStringBuilder().apply {
            append("Standalone mode.")
            setSpan(android.text.style.StyleSpan(android.graphics.Typeface.BOLD), 0, length, 0)
            setSpan(android.text.style.ForegroundColorSpan(Palette.AMBER), 0, length, 0)
            append(" The phone measures on its own while this screen is open. Leave it to go back to normal; the hub link stays open.")
        }
    }
    private val ring = RingView(context)
    private val qualityChip = TextView(context)
    private val detail = muted(context)
    private val face = muted(context)
    private val note = label(context, "", 13f, Palette.AMBER)
    private val wave = WaveView(context)
    private val hubValue = label(context, "--", 26f, bold = true)
    private val hubCaption = muted(context)
    private val disclaimer = label(context, "Debugging only, not a medical measurement", 15f, Palette.SOFT_RED).apply { gravity = Gravity.CENTER }

    private val ringRow = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
    }
    private val waveCard = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        background = roundRect(context, Palette.CARD, 14)
        setPadding(context.dp(14), context.dp(12), context.dp(14), context.dp(12))
        addView(muted(context, "Pulse, last 10 s"))
        addView(wave, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = context.dp(6) })
    }
    private val hubCard = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        gravity = Gravity.CENTER_VERTICAL
        background = roundRect(context, Palette.CARD, 14)
        setPadding(context.dp(16), context.dp(14), context.dp(16), context.dp(14))
        addView(muted(context, "Hub says"))
        addView(
            LinearLayout(context).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.BOTTOM
                addView(hubValue)
                addView(label(context, " bpm", 14f, Palette.MUTED))
            },
            LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = context.dp(8) },
        )
        addView(hubCaption, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = context.dp(8) })
    }
    private val bottomRow = LinearLayout(context).apply { orientation = LinearLayout.HORIZONTAL }
    private val root = LinearLayout(context)
    private var landscape: Boolean? = null

    init {
        isFillViewport = true
        isVerticalScrollBarEnabled = false
        setOnScrollChangeListener { _, _, _, _, _ -> onScrolled() }
        buildRing()
        show(HeartModel.build(false, false, null, null, 0.0, 0.0, null, null, null, face = false, locked = false))
        setLandscape(false)
    }

    fun setLandscape(land: Boolean) {
        if (landscape == land) return
        landscape = land
        val c = context
        removeAllViews()
        root.removeAllViews()
        bottomRow.removeAllViews()
        root.setPadding(c.dp(16), c.dp(10), c.dp(16), c.dp(16))
        val slotW = if (land) 176 else 132
        val slotH = if (land) 132 else 176
        bottomRow.addView(slot, LinearLayout.LayoutParams(c.dp(slotW), c.dp(slotH)))
        bottomRow.addView(hubCard, LinearLayout.LayoutParams(0, c.dp(slotH), 1f).apply { marginStart = c.dp(12) })
        fun spaced(top: Int) = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = c.dp(top) }
        listOf(title, banner, ringRow, waveCard, bottomRow, disclaimer).forEach { (it.parent as? android.view.ViewGroup)?.removeView(it) }
        if (!land) {
            root.orientation = LinearLayout.VERTICAL
            root.addView(title, spaced(0))
            root.addView(banner, spaced(12))
            root.addView(ringRow, spaced(12))
            root.addView(waveCard, spaced(12))
            root.addView(bottomRow, spaced(12))
            root.addView(disclaimer, spaced(16))
        } else {
            root.orientation = LinearLayout.HORIZONTAL
            val left = LinearLayout(c).apply {
                orientation = LinearLayout.VERTICAL
                addView(title, spaced(0))
                addView(banner, spaced(12))
                addView(ringRow, spaced(12))
                addView(disclaimer, spaced(16))
            }
            val right = LinearLayout(c).apply {
                orientation = LinearLayout.VERTICAL
                addView(waveCard, spaced(0))
                addView(bottomRow, spaced(12))
            }
            root.addView(left, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            root.addView(right, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = c.dp(16) })
        }
        addView(root, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
    }

    private fun buildRing() {
        val text = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            addView(qualityChip, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
            addView(detail, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = context.dp(8) })
            addView(face, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = context.dp(8) })
            addView(note, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = context.dp(8) })
        }
        ringRow.addView(ring, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
        ringRow.addView(text, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = context.dp(18) })
    }

    fun show(v: HeartView) {
        ring.show(v)
        Chips.apply(qualityChip, ChipSpec(v.qualityText, v.chip))
        note.text = v.note
        note.visibility = if (v.note.isEmpty()) View.GONE else View.VISIBLE
        detail.text = v.detail
        detail.visibility = if (v.detail.isEmpty()) View.GONE else View.VISIBLE
        face.text = v.faceLine
    }

    fun showWave(w: DoubleArray?) = wave.show(w)

    fun showHub(value: String, caption: String) {
        hubValue.text = value
        hubCaption.text = caption
    }
}
