package rppg.checkin

import android.graphics.Bitmap
import java.io.ByteArrayOutputStream
import java.time.Instant

fun wallNowNs(): Long {
    val now = Instant.now()
    return now.epochSecond * 1_000_000_000L + now.nano
}

/** Builds the L1, L2 or L3 message for one frame (PROTOCOL.md section 4). */
class FramePacker(private val regions: List<Region>) {
    private val sizes = regions.map { it.points.size }
    private val jpegBuffer = ByteArrayOutputStream(64 * 1024)

    /** Time spent on JPEG encoding or colour averaging for the last frame, in ms. */
    var lastEncodeMs = 0.0
        private set

    fun build(
        level: Int,
        frame: CameraFrame,
        points: List<Pair<Int, Int>>?,
        jpegQuality: Int,
        seq: Long,
        t1PointsNs: Long,
    ): FrameMessage {
        val bmp = frame.bitmap
        val flags = (if (points != null) Protocol.FLAG_FACE else 0) or (if (frame.locked) Protocol.FLAG_LOCKED else 0)
        val base = FrameMessage(
            level = level,
            seq = seq,
            t0CaptureNs = frame.t0WallNs,
            t1PointsNs = t1PointsNs,
            t2SendNs = 0,
            width = bmp.width,
            height = bmp.height,
            jpegQuality = if (level == 3) 0 else jpegQuality,
            flags = flags,
        )
        if (points == null) return base.copy(t2SendNs = wallNowNs())
        val start = System.nanoTime()
        val msg = when (level) {
            1 -> base.copy(points = points, payload = jpeg(bmp, jpegQuality))
            2 -> {
                val (x0, y0, x1, y1) = Regions.cropBox(points, bmp.width, bmp.height).toList()
                val crop = Bitmap.createBitmap(bmp, x0, y0, x1 - x0, y1 - y0)
                base.copy(points = points, cropX = x0, cropY = y0, payload = jpeg(crop, jpegQuality))
            }
            else -> {
                val pixels = IntArray(bmp.width * bmp.height)
                bmp.getPixels(pixels, 0, bmp.width, 0, 0, bmp.width, bmp.height)
                val means = Regions.regionMeans(pixels, bmp.width, bmp.height, outlines(points))
                base.copy(points = points, payload = Regions.l3Payload(means))
            }
        }
        lastEncodeMs = (System.nanoTime() - start) / 1e6
        return msg.copy(t2SendNs = wallNowNs())
    }

    /** The flat point list cut into one outline per region. */
    fun outlines(points: List<Pair<Int, Int>>): List<List<Pair<Float, Float>>> {
        var i = 0
        return sizes.map { n -> points.subList(i, i + n).map { (x, y) -> Pair(x.toFloat(), y.toFloat()) }.also { i += n } }
    }

    private fun jpeg(bmp: Bitmap, quality: Int): ByteArray {
        jpegBuffer.reset()
        bmp.compress(Bitmap.CompressFormat.JPEG, quality, jpegBuffer)
        return jpegBuffer.toByteArray()
    }
}
