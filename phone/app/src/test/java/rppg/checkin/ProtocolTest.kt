package rppg.checkin

import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/** The phone must pack the test vectors' fields into exactly the same bytes as fake_phone.py. */
class ProtocolTest {
    private val repo = File(System.getProperty("rppg.repo") ?: "../..")

    private fun vector(level: Int): Pair<ByteArray, JSONObject> {
        val dir = File(repo, "test-vectors")
        return File(dir, "l$level.bin").readBytes() to JSONObject(File(dir, "l$level.json").readText())
    }

    private fun packFromFields(level: Int): Pair<ByteArray, ByteArray> {
        val (bin, j) = vector(level)
        val pts = j.getJSONArray("points")
        val points = (0 until pts.length()).map { pts.getJSONArray(it).getInt(0) to pts.getJSONArray(it).getInt(1) }
        val payloadLen = j.getInt("payload_len")
        val payload = bin.copyOfRange(bin.size - payloadLen, bin.size)
        val msg = FrameMessage(
            level = j.getInt("level"),
            seq = j.getLong("seq"),
            t0CaptureNs = j.getLong("t0_capture_ns"),
            t1PointsNs = j.getLong("t1_points_ns"),
            t2SendNs = j.getLong("t2_send_ns"),
            width = j.getInt("width"),
            height = j.getInt("height"),
            jpegQuality = j.getInt("jpeg_quality"),
            flags = j.getInt("flags"),
            points = points,
            cropX = j.getInt("crop_x"),
            cropY = j.getInt("crop_y"),
            payload = if (level == 3) l3FromJson(j) else payload,
        )
        return msg.pack() to bin
    }

    private fun l3FromJson(j: JSONObject): ByteArray {
        val m = j.getJSONArray("l3_means")
        return Regions.l3Payload(
            (0 until m.length()).map { i ->
                val r = m.getJSONArray(i)
                floatArrayOf(r.getDouble(0).toFloat(), r.getDouble(1).toFloat(), r.getDouble(2).toFloat(), r.getDouble(3).toFloat())
            },
        )
    }

    @Test fun vectorL1() = packFromFields(1).let { (mine, theirs) -> assertArrayEquals(theirs, mine) }

    @Test fun vectorL2() = packFromFields(2).let { (mine, theirs) -> assertArrayEquals(theirs, mine) }

    @Test fun vectorL3() = packFromFields(3).let { (mine, theirs) -> assertArrayEquals(theirs, mine) }

    @Test fun regionsFileHas30Points() {
        val regions = Regions.parse(File(repo, "docs/regions.json").readText())
        assertEquals(listOf("forehead", "cheek_right", "cheek_left"), regions.map { it.name })
        assertEquals(30, regions.flatMap { it.points }.toSet().size)
    }

    @Test fun polygonMaskUsesPixelCentres() {
        val m = Regions.polygonMask(listOf(1f to 1f, 3f to 1f, 3f to 3f, 1f to 3f), 5, 5)
        assertEquals(4, m.count { it })
        assertTrue(m[1 * 5 + 1] && m[1 * 5 + 2] && m[2 * 5 + 1] && m[2 * 5 + 2])
    }

    @Test fun skinRuleMatchesPython() {
        assertTrue(Regions.isSkin(196, 140, 118))
        assertTrue(!Regions.isSkin(40, 60, 200))
    }

    @Test fun regionMeansWithOffsetMatchFullFrame() {
        val w = 80
        val h = 60
        val full = IntArray(w * h) { i -> (0xFF shl 24) or ((196 + i % 3) shl 16) or (140 shl 8) or 118 }
        val outline = listOf(listOf(10f to 10f, 40f to 12f, 30f to 40f))
        val a = Regions.regionMeans(full, w, h, outline)
        val crop = IntArray(52 * 45) { k -> full[(5 + k / 52) * w + 8 + k % 52] }
        val b = Regions.regionMeans(crop, 52, 45, outline, offsetX = 8, offsetY = 5)
        assertArrayEquals(a[0], b[0], 0f)
        assertTrue(a[0][3] > 0)
    }

    @Test fun cropBoxClipsToFrame() {
        assertArrayEquals(intArrayOf(0, 2, 20, 31), Regions.cropBox(listOf(3 to 10, 11 to 22), 20, 40))
    }
}
