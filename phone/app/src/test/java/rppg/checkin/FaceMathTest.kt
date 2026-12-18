package rppg.checkin

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.sin

/** The pure parts of the Qualcomm face pipeline: anchors, decoding, NMS, the crop and the way back. */
class FaceMathTest {
    private fun det(score: Float, cx: Float, cy: Float, w: Float, h: Float, kp: FloatArray = FloatArray(12)) =
        Detection(score, cx, cy, w, h, kp)

    @Test
    fun anchorsHave896CentresInModelOrder() {
        val a = FaceMath.anchors()
        assertEquals(896, a.size)
        // 16x16 grid, 2 anchors per cell: the first two share the first cell's centre
        assertEquals(0.5f / 16, a[0][0], 1e-6f)
        assertEquals(0.5f / 16, a[1][0], 1e-6f)
        assertEquals(1.5f / 16, a[2][0], 1e-6f)
        assertEquals(0.5f / 16, a[2][1], 1e-6f)
        // the first row of 16 cells ends after 32 anchors; the next row starts at y = 1.5 / 16
        assertEquals(1.5f / 16, a[32][1], 1e-6f)
        // 8x8 grid, 6 anchors per cell, from index 512
        assertEquals(0.5f / 8, a[512][0], 1e-6f)
        assertEquals(0.5f / 8, a[517][0], 1e-6f)
        assertEquals(1.5f / 8, a[518][0], 1e-6f)
        assertEquals(7.5f / 8, a[895][0], 1e-6f)
        assertEquals(7.5f / 8, a[895][1], 1e-6f)
    }

    @Test
    fun decodeAddsTheAnchorToCentreAndKeypointsButNotToSize() {
        val raw = FloatArray(16) { it.toFloat() } // cx 0, cy 1, w 2, h 3, keypoints 4..15
        val d = FaceMath.decode(raw, 0, floatArrayOf(0.5f, 0.25f), 0.9f)
        assertEquals(128f, d.cx, 1e-4f)
        assertEquals(65f, d.cy, 1e-4f)
        assertEquals(2f, d.w, 1e-4f)
        assertEquals(3f, d.h, 1e-4f)
        assertEquals(4f + 128f, d.keypoints[0], 1e-4f)
        assertEquals(5f + 64f, d.keypoints[1], 1e-4f)
        assertEquals(15f + 64f, d.keypoints[11], 1e-4f)
    }

    @Test
    fun decodeReadsTheRowAtItsOffset() {
        val raw = FloatArray(32)
        raw[16] = 10f
        raw[18] = 40f
        val d = FaceMath.decode(raw, 16, floatArrayOf(0f, 0f), 1f)
        assertEquals(10f, d.cx, 1e-6f)
        assertEquals(40f, d.w, 1e-6f)
    }

    @Test
    fun scoresAreLogitsOrProbabilities() {
        assertEquals(0f, FaceMath.asProbability(0f), 1e-6f) // 0..1 is taken as a probability already
        assertEquals(0.8175745f, FaceMath.asProbability(1.5f), 1e-6f)
        assertEquals(0.9f, FaceMath.asProbability(0.9f), 1e-6f)
        assertEquals(1f / (1f + Math.exp(3.0).toFloat()), FaceMath.asProbability(-3f), 1e-6f)
        assertEquals(1f, FaceMath.asProbability(1000f), 1e-6f)
    }

    @Test
    fun iouOfIdenticalDisjointAndHalfOverlapping() {
        val a = det(1f, 50f, 50f, 20f, 20f)
        assertEquals(1f, FaceMath.iou(a, a), 1e-6f)
        assertEquals(0f, FaceMath.iou(a, det(1f, 200f, 200f, 20f, 20f)), 1e-6f)
        // shifted by half a width: intersection 200, union 600
        assertEquals(1f / 3f, FaceMath.iou(a, det(1f, 60f, 50f, 20f, 20f)), 1e-6f)
    }

    @Test
    fun nmsKeepsOneBoxPerFaceAndAveragesByScore() {
        val boxes = listOf(
            det(0.9f, 100f, 100f, 40f, 40f),
            det(0.7f, 104f, 100f, 40f, 40f), // same face
            det(0.8f, 200f, 50f, 30f, 30f), // another face
        )
        val out = FaceMath.weightedNms(boxes, 0.3f)
        assertEquals(2, out.size)
        assertEquals(0.9f, out[0].score, 1e-6f)
        assertEquals((100f * 0.9f + 104f * 0.7f) / 1.6f, out[0].cx, 1e-4f)
        assertEquals(200f, out[1].cx, 1e-6f)
    }

    @Test
    fun nmsOfNothingIsNothing() {
        assertTrue(FaceMath.weightedNms(emptyList()).isEmpty())
    }

    @Test
    fun letterboxCentresALandscapeFrame() {
        val box = FaceMath.Letterbox(640, 480)
        assertEquals(0.4f, box.scale, 1e-6f)
        assertEquals(0f, box.padX, 1e-6f)
        assertEquals(32f, box.padY, 1e-6f)
        assertEquals(320f, box.toFrameX(128f), 1e-4f)
        assertEquals(240f, box.toFrameY(128f), 1e-4f)
    }

    @Test
    fun roiFromAnUprightDetection() {
        val box = FaceMath.Letterbox(640, 480)
        // eyes level, the second to the right of the first
        val kp = floatArrayOf(110f, 120f, 146f, 120f, 128f, 140f, 128f, 160f, 100f, 130f, 156f, 130f)
        val roi = FaceMath.roiFromDetection(det(1f, 128f, 128f, 60f, 80f, kp), box)
        assertEquals(0f, roi.theta, 1e-6f)
        assertEquals(320f, roi.cx, 1e-3f)
        assertEquals(240f, roi.cy, 1e-3f)
        assertEquals(80f / 0.4f * 1.5f, roi.size, 1e-3f)
    }

    @Test
    fun roiRotationFollowsTheEyeLine() {
        val box = FaceMath.Letterbox(256, 256)
        // eye line tilted by 30 degrees (image y points down)
        val t = (30 * PI / 180).toFloat()
        val kp = FloatArray(12)
        kp[0] = 100f
        kp[1] = 100f
        kp[2] = 100f + 40f * cos(t)
        kp[3] = 100f + 40f * sin(t)
        val roi = FaceMath.roiFromDetection(det(1f, 128f, 128f, 50f, 50f, kp), box)
        assertEquals(t, roi.theta, 1e-5f)
    }

    @Test
    fun cropCentreAndCornersMapToTheFrame() {
        val roi = Roi(300f, 200f, 100f, 0f)
        val (cx, cy) = FaceMath.cropToFrame(roi, 192, 96f, 96f)
        assertEquals(300f, cx, 1e-4f)
        assertEquals(200f, cy, 1e-4f)
        val (x0, y0) = FaceMath.cropToFrame(roi, 192, 0f, 0f)
        assertEquals(250f, x0, 1e-4f)
        assertEquals(150f, y0, 1e-4f)
        // turned by 90 degrees the crop's right edge points down the frame
        val turned = Roi(300f, 200f, 100f, (PI / 2).toFloat())
        val (x1, y1) = FaceMath.cropToFrame(turned, 192, 192f, 96f)
        assertEquals(300f, x1, 1e-3f)
        assertEquals(250f, y1, 1e-3f)
    }

    @Test
    fun frameToCropIsTheInverseOfCropToFrame() {
        for (theta in listOf(0f, 0.4f, -1.2f, 3.0f)) {
            val roi = Roi(321f, 187f, 140f, theta)
            val m = FaceMath.frameToCrop(roi, 192)
            for ((u, v) in listOf(0f to 0f, 192f to 0f, 50f to 170f, 96f to 96f)) {
                val (x, y) = FaceMath.cropToFrame(roi, 192, u, v)
                assertEquals(u, m[0] * x + m[1] * y + m[2], 1e-3f)
                assertEquals(v, m[3] * x + m[4] * y + m[5], 1e-3f)
            }
        }
    }

    @Test
    fun landmarksMapBackInPixelsAndNormalisedForms() {
        val roi = Roi(300f, 200f, 100f, 0.5f)
        val px = floatArrayOf(10f, 20f, 0f, 150f, 90f, 1f)
        val norm = floatArrayOf(10f / 192, 20f / 192, 0f, 150f / 192, 90f / 192, 1f)
        val a = FaceMath.landmarksToFrame(px, 2, roi, 192, false)
        val b = FaceMath.landmarksToFrame(norm, 2, roi, 192, true)
        for (i in a.indices) assertEquals(a[i], b[i], 1e-3f)
        val (x, y) = FaceMath.cropToFrame(roi, 192, 150f, 90f)
        assertEquals(x, a[2], 1e-3f)
        assertEquals(y, a[3], 1e-3f)
        assertTrue(FaceMath.looksNormalised(norm, 2))
        assertTrue(!FaceMath.looksNormalised(px, 2))
    }

    @Test
    fun roiFromLandmarksFollowsATurnedFace() {
        // A box of points 200 wide and 100 tall, turned by 20 degrees about (400, 300); the eye
        // points 33 and 263 are at its left and right ends.
        val theta = (20 * PI / 180).toFloat()
        val c = cos(theta)
        val s = sin(theta)
        val xy = FloatArray(468 * 2)
        fun put(i: Int, u: Float, v: Float) {
            xy[2 * i] = 400f + u * c - v * s
            xy[2 * i + 1] = 300f + u * s + v * c
        }
        for (i in 0 until 468) put(i, -100f + 200f * (i % 10) / 9f, -50f + 100f * ((i / 10) % 5) / 4f)
        put(33, -100f, 0f)
        put(263, 100f, 0f)
        val roi = FaceMath.roiFromLandmarks(xy)
        assertEquals(theta, roi.theta, 1e-4f)
        assertEquals(400f, roi.cx, 1e-2f)
        assertEquals(300f, roi.cy, 1e-2f)
        assertEquals(200f * 1.5f, roi.size, 1e-2f)
    }

    @Test
    fun centreCropStaysInsideTheFrame() {
        val roi = FaceMath.centreRoi(640, 480)
        assertEquals(320f, roi.cx, 1e-6f)
        assertEquals(240f, roi.cy, 1e-6f)
        assertTrue(roi.size <= 480f)
    }

    @Test
    fun percentilesAreNearestRank() {
        val v = (1..100).map { it.toDouble() }
        assertEquals(50.0, Stats.percentile(v, 50.0), 0.0)
        assertEquals(95.0, Stats.percentile(v, 95.0), 0.0)
        assertEquals(50.5, Stats.mean(v), 1e-9)
        assertTrue(Stats.mean(emptyList()).isNaN())
    }
}
