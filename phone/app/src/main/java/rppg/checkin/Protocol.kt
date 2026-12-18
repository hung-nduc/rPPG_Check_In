package rppg.checkin

import org.json.JSONObject
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min

/**
 * The frame message and the region rules of docs/PROTOCOL.md, in plain Kotlin (no Android
 * classes), so the unit tests can check them against test-vectors/ on the laptop.
 */
object Protocol {
    const val VERSION = 1
    const val HEADER_LEN = 40
    const val FLAG_FACE = 0x01
    const val FLAG_LOCKED = 0x02
    const val L2_MARGIN = 8
    const val L3_PAYLOAD_LEN = 48
    const val MIN_SKIN_SHARE = 0.30
}

data class FrameMessage(
    val level: Int,
    val seq: Long,
    val t0CaptureNs: Long,
    val t1PointsNs: Long,
    val t2SendNs: Long,
    val width: Int,
    val height: Int,
    val jpegQuality: Int,
    val flags: Int,
    val points: List<Pair<Int, Int>> = emptyList(),
    val cropX: Int = 0,
    val cropY: Int = 0,
    val payload: ByteArray = ByteArray(0),
) {
    /** The binary message, little-endian, exactly as PROTOCOL.md section 3. */
    fun pack(): ByteArray {
        val buf = ByteBuffer.allocate(Protocol.HEADER_LEN + 4 * points.size + 4 + payload.size)
            .order(ByteOrder.LITTLE_ENDIAN)
        buf.put('R'.code.toByte()).put('P'.code.toByte())
        buf.put(Protocol.VERSION.toByte()).put(level.toByte())
        buf.putInt(seq.toInt()) // u32: wraps after 4 billion frames
        buf.putLong(t0CaptureNs).putLong(t1PointsNs).putLong(t2SendNs)
        buf.putShort(width.toShort()).putShort(height.toShort())
        buf.put(jpegQuality.toByte()).put(flags.toByte())
        buf.putShort(points.size.toShort())
        for ((x, y) in points) buf.putShort(x.toShort()).putShort(y.toShort())
        buf.putShort(cropX.toShort()).putShort(cropY.toShort())
        buf.put(payload)
        return buf.array()
    }

    override fun equals(other: Any?): Boolean = other is FrameMessage && other.pack().contentEquals(pack())

    override fun hashCode(): Int = pack().contentHashCode()
}

/** One region outline: its name and MediaPipe face mesh point numbers. */
data class Region(val name: String, val points: List<Int>)

object Regions {
    fun parse(json: String): List<Region> {
        val arr = JSONObject(json).getJSONArray("regions")
        return (0 until arr.length()).map { i ->
            val r = arr.getJSONObject(i)
            val p = r.getJSONArray("points")
            Region(r.getString("name"), (0 until p.length()).map { p.getInt(it) })
        }
    }

    /** Pixels whose centre (x + 0.5, y + 0.5) lies inside the outline, even-odd rule. */
    fun polygonMask(points: List<Pair<Float, Float>>, width: Int, height: Int): BooleanArray {
        val mask = BooleanArray(width * height)
        val n = points.size
        if (n < 3) return mask
        val yLo = max(0, floor(points.minOf { it.second }).toInt())
        val yHi = min(height - 1, ceil(points.maxOf { it.second }).toInt())
        val xs = ArrayList<Double>(8)
        for (y in yLo..yHi) {
            val yc = y + 0.5
            xs.clear()
            for (i in 0 until n) {
                val (x1, y1) = points[i]
                val (x2, y2) = points[(i + 1) % n]
                if ((y1 <= yc) != (y2 <= yc)) xs.add(x1 + (yc - y1) * (x2 - x1) / (y2 - y1))
            }
            xs.sort()
            var k = 0
            while (k + 1 < xs.size) {
                val start = max(0, ceil(xs[k] - 0.5).toInt())
                val stop = min(width, ceil(xs[k + 1] - 0.5).toInt())
                for (x in start until stop) mask[y * width + x] = true
                k += 2
            }
        }
        return mask
    }

    /** YCrCb skin rule (Chai and Ngan 1999), PROTOCOL.md section 7. */
    fun isSkin(r: Int, g: Int, b: Int): Boolean {
        val y = 0.299f * r + 0.587f * g + 0.114f * b
        val cr = 0.713f * (r - y) + 128f
        val cb = 0.564f * (b - y) + 128f
        return cr >= 133f && cr <= 173f && cb >= 77f && cb <= 127f
    }

    /**
     * Mean R, G, B and pixel count per region, from ARGB pixels (Android's Bitmap.getPixels
     * layout). `offsetX`/`offsetY` place the pixels in the full frame. A region with under 30 %
     * skin pixels gives zeros.
     */
    fun regionMeans(
        argb: IntArray,
        width: Int,
        height: Int,
        outlines: List<List<Pair<Float, Float>>>,
        offsetX: Int = 0,
        offsetY: Int = 0,
    ): List<FloatArray> = outlines.map { outline ->
        val local = outline.map { (x, y) -> Pair(x - offsetX, y - offsetY) }
        val inside = polygonMask(local, width, height)
        var total = 0
        var count = 0
        var sr = 0.0
        var sg = 0.0
        var sb = 0.0
        for (i in inside.indices) {
            if (!inside[i]) continue
            total++
            val p = argb[i]
            val r = (p shr 16) and 0xFF
            val g = (p shr 8) and 0xFF
            val b = p and 0xFF
            if (isSkin(r, g, b)) {
                count++
                sr += r
                sg += g
                sb += b
            }
        }
        if (count == 0 || count < Protocol.MIN_SKIN_SHARE * total) {
            floatArrayOf(0f, 0f, 0f, 0f)
        } else {
            floatArrayOf((sr / count).toFloat(), (sg / count).toFloat(), (sb / count).toFloat(), count.toFloat())
        }
    }

    /** The 48-byte L3 payload: R, G, B as f32 and the count as u32, per region. */
    fun l3Payload(means: List<FloatArray>): ByteArray {
        val buf = ByteBuffer.allocate(Protocol.L3_PAYLOAD_LEN).order(ByteOrder.LITTLE_ENDIAN)
        for (m in means) buf.putFloat(m[0]).putFloat(m[1]).putFloat(m[2]).putInt(m[3].toInt())
        return buf.array()
    }

    /** The L2 crop: the box around all points plus the margin, clipped (x0, y0, x1, y1). */
    fun cropBox(points: List<Pair<Int, Int>>, width: Int, height: Int): IntArray {
        val m = Protocol.L2_MARGIN
        return intArrayOf(
            max(0, points.minOf { it.first } - m),
            max(0, points.minOf { it.second } - m),
            min(width, points.maxOf { it.first } + m + 1),
            min(height, points.maxOf { it.second } + m + 1),
        )
    }
}
