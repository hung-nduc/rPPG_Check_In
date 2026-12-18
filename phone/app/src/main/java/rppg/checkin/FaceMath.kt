package rppg.checkin

import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin

/*
 * The pure geometry of the Qualcomm/BlazeFace pipeline (no Android classes, so it is unit-tested
 * on the JVM): anchors, decoding, non-maximum suppression, the rotated face crop and the way
 * back from crop pixels to frame pixels. Models: docs/SETUP.md "NPU test".
 */

/** One face from the detector, in the detector's 256x256 letterboxed pixels. */
class Detection(
    val score: Float,
    val cx: Float,
    val cy: Float,
    val w: Float,
    val h: Float,
    /** Six keypoints (x0, y0, x1, y1, ...): eye, eye, nose, mouth, ear, ear. */
    val keypoints: FloatArray,
)

/** A square, possibly rotated crop in frame pixels: centre, side length and rotation (radians). */
class Roi(val cx: Float, val cy: Float, val size: Float, val theta: Float)

object FaceMath {
    const val DETECTOR_SIZE = 256
    const val LANDMARK_SIZE = 192
    const val ROI_SCALE = 1.5f

    /** Anchor centres (x, y in 0..1) in the order of the model outputs: 16x16x2, then 8x8x6. */
    fun anchors(): Array<FloatArray> {
        val out = ArrayList<FloatArray>(896)
        for ((cells, perCell) in listOf(16 to 2, 8 to 6)) {
            for (y in 0 until cells) {
                for (x in 0 until cells) {
                    repeat(perCell) { out += floatArrayOf((x + 0.5f) / cells, (y + 0.5f) / cells) }
                }
            }
        }
        return out.toTypedArray()
    }

    fun sigmoid(x: Float): Float = 1f / (1f + exp(-x.coerceIn(-100f, 100f)))

    /** Scores may come out as logits or as probabilities; logits leave 0..1 almost always. */
    fun asProbability(x: Float): Float = if (x < 0f || x > 1f) sigmoid(x) else x

    /**
     * Decodes one output row: raw is 16 numbers in 256-pixel units (box centre offset x, y,
     * width, height, then six keypoint offsets), anchor is the cell centre in 0..1.
     */
    fun decode(raw: FloatArray, offset: Int, anchor: FloatArray, score: Float): Detection {
        val ax = anchor[0] * DETECTOR_SIZE
        val ay = anchor[1] * DETECTOR_SIZE
        val kp = FloatArray(12) { i -> raw[offset + 4 + i] + if (i % 2 == 0) ax else ay }
        return Detection(score, raw[offset] + ax, raw[offset + 1] + ay, raw[offset + 2], raw[offset + 3], kp)
    }

    fun iou(a: Detection, b: Detection): Float {
        val ix = max(0f, min(a.cx + a.w / 2, b.cx + b.w / 2) - max(a.cx - a.w / 2, b.cx - b.w / 2))
        val iy = max(0f, min(a.cy + a.h / 2, b.cy + b.h / 2) - max(a.cy - a.h / 2, b.cy - b.h / 2))
        val inter = ix * iy
        val union = a.w * a.h + b.w * b.h - inter
        return if (union <= 0f) 0f else inter / union
    }

    /**
     * MediaPipe's weighted NMS: the best box of each overlapping group, averaged with the
     * others in the group, weighted by score. Returns the groups' results, best first.
     */
    fun weightedNms(detections: List<Detection>, iouThreshold: Float = 0.3f): List<Detection> {
        val left = detections.sortedByDescending { it.score }.toMutableList()
        val out = ArrayList<Detection>()
        while (left.isNotEmpty()) {
            val best = left.removeAt(0)
            val group = arrayListOf(best)
            val it = left.iterator()
            while (it.hasNext()) {
                val d = it.next()
                if (iou(best, d) > iouThreshold) {
                    group += d
                    it.remove()
                }
            }
            if (group.size == 1) {
                out += best
                continue
            }
            val total = group.sumOf { it.score.toDouble() }.toFloat()
            fun avg(f: (Detection) -> Float) = group.sumOf { (f(it) * it.score).toDouble() }.toFloat() / total
            out += Detection(
                best.score,
                avg { it.cx },
                avg { it.cy },
                avg { it.w },
                avg { it.h },
                FloatArray(12) { i -> avg { d -> d.keypoints[i] } },
            )
        }
        return out
    }

    /** Frame pixel to 256x256 letterbox pixel: the frame is scaled to fit and centred. */
    class Letterbox(frameW: Int, frameH: Int, val side: Int = DETECTOR_SIZE) {
        val scale = side.toFloat() / max(frameW, frameH)
        val padX = (side - frameW * scale) / 2f
        val padY = (side - frameH * scale) / 2f

        fun toFrameX(x: Float) = (x - padX) / scale

        fun toFrameY(y: Float) = (y - padY) / scale
    }

    /**
     * Crop around a detection: centred on the box, square with the box's long side times
     * [scale], turned so that the line from keypoint 0 to keypoint 1 (the eyes) is horizontal.
     */
    fun roiFromDetection(d: Detection, box: Letterbox, scale: Float = ROI_SCALE): Roi {
        val k = d.keypoints
        val theta = atan2(k[3] - k[1], k[2] - k[0])
        return Roi(box.toFrameX(d.cx), box.toFrameY(d.cy), max(d.w, d.h) / box.scale * scale, theta)
    }

    /**
     * The crop for the next frame from this frame's landmarks (x0, y0, x1, y1, ... in frame
     * pixels), as MediaPipe tracks: turned by the line between two eye points, around the
     * bounding box of all points measured in that turned frame, times [scale].
     */
    fun roiFromLandmarks(xy: FloatArray, eyeA: Int = 33, eyeB: Int = 263, scale: Float = ROI_SCALE): Roi {
        val theta = atan2(xy[2 * eyeB + 1] - xy[2 * eyeA + 1], xy[2 * eyeB] - xy[2 * eyeA])
        val c = cos(theta)
        val s = sin(theta)
        var minU = Float.MAX_VALUE
        var maxU = -Float.MAX_VALUE
        var minV = Float.MAX_VALUE
        var maxV = -Float.MAX_VALUE
        for (i in 0 until xy.size / 2) {
            val u = xy[2 * i] * c + xy[2 * i + 1] * s // coordinates along the face's own axes
            val v = -xy[2 * i] * s + xy[2 * i + 1] * c
            minU = min(minU, u)
            maxU = max(maxU, u)
            minV = min(minV, v)
            maxV = max(maxV, v)
        }
        val mu = (minU + maxU) / 2
        val mv = (minV + maxV) / 2
        return Roi(mu * c - mv * s, mu * s + mv * c, max(maxU - minU, maxV - minV) * scale, theta)
    }

    /** A crop of the frame centre, for timing the landmark model when no face is found. */
    fun centreRoi(frameW: Int, frameH: Int): Roi = Roi(frameW / 2f, frameH / 2f, min(frameW, frameH) * 0.8f, 0f)

    /** Crop pixel (u, v) in 0..out to frame pixels: p = c + R(theta) * ((u / out - 0.5) * size, ...). */
    fun cropToFrame(roi: Roi, out: Int, u: Float, v: Float): Pair<Float, Float> {
        val a = (u / out - 0.5f) * roi.size
        val b = (v / out - 0.5f) * roi.size
        val c = cos(roi.theta)
        val s = sin(roi.theta)
        return Pair(roi.cx + a * c - b * s, roi.cy + a * s + b * c)
    }

    /** The 2x3 matrix (a, b, tx, c, d, ty) that maps frame pixels to crop pixels: the inverse of [cropToFrame]. */
    fun frameToCrop(roi: Roi, out: Int): FloatArray {
        val k = out / roi.size
        val c = cos(roi.theta)
        val s = sin(roi.theta)
        // crop = k * R(-theta) * (p - centre) + out / 2
        val a = k * c
        val b = k * s
        val tx = out / 2f - (a * roi.cx + b * roi.cy)
        val cc = -k * s
        val d = k * c
        val ty = out / 2f - (cc * roi.cx + d * roi.cy)
        return floatArrayOf(a, b, tx, cc, d, ty)
    }

    /**
     * Landmark model output (x, y, z per point) back to frame pixels. The model's x and y are
     * in crop pixels, or in 0..1 of the crop (the Qualcomm export): [normalised] says which.
     */
    fun landmarksToFrame(raw: FloatArray, count: Int, roi: Roi, out: Int, normalised: Boolean): FloatArray {
        val xy = FloatArray(count * 2)
        val unit = if (normalised) out.toFloat() else 1f
        for (i in 0 until count) {
            val (x, y) = cropToFrame(roi, out, raw[3 * i] * unit, raw[3 * i + 1] * unit)
            xy[2 * i] = x
            xy[2 * i + 1] = y
        }
        return xy
    }

    /** True when the coordinates are 0..1 fractions of the crop rather than crop pixels. */
    fun looksNormalised(raw: FloatArray, count: Int): Boolean {
        var m = 0f
        for (i in 0 until count) m = max(m, max(kotlin.math.abs(raw[3 * i]), kotlin.math.abs(raw[3 * i + 1])))
        return m <= 4f
    }
}
