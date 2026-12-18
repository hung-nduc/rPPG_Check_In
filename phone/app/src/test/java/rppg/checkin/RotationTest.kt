package rppg.checkin

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class RotationTest {
    @Test
    fun parsesTheFiveValues() {
        for (v in listOf("landscape", "portrait", "reverse_landscape", "reverse_portrait", "auto")) {
            assertEquals(v, ScreenRotation.parse(v)?.value)
        }
    }

    @Test
    fun rejectsEverythingElse() {
        for (v in listOf(null, "", "Portrait", "sideways", "90", " auto")) assertNull(v, ScreenRotation.parse(v))
    }

    @Test
    fun defaultIsLandscape() {
        assertEquals(ScreenRotation.LANDSCAPE, ScreenRotation.DEFAULT)
        assertEquals(0, ScreenRotation.DEFAULT.orientation)
    }

    @Test
    fun orientationConstantsMatchAndroid() {
        assertEquals(1, ScreenRotation.PORTRAIT.orientation)
        assertEquals(8, ScreenRotation.REVERSE_LANDSCAPE.orientation)
        assertEquals(9, ScreenRotation.REVERSE_PORTRAIT.orientation)
        assertEquals(10, ScreenRotation.AUTO.orientation)
    }

    @Test
    fun buttonCyclesThroughAllAndWraps() {
        var r = ScreenRotation.LANDSCAPE
        val seen = ArrayList<ScreenRotation>()
        repeat(5) {
            seen += r
            r = r.next()
        }
        assertEquals(5, seen.toSet().size)
        assertEquals(ScreenRotation.LANDSCAPE, r)
    }

    @Test
    fun targetRotationStaysInRange() {
        assertEquals(0, RotationMath.targetRotation(0))
        assertEquals(3, RotationMath.targetRotation(3))
        assertEquals(0, RotationMath.targetRotation(7))
        assertEquals(0, RotationMath.targetRotation(-1))
    }

    @Test
    fun uprightSizeSwapsOnQuarterTurns() {
        assertEquals(Pair(640, 480), RotationMath.uprightSize(640, 480, 0))
        assertEquals(Pair(480, 640), RotationMath.uprightSize(640, 480, 90))
        assertEquals(Pair(640, 480), RotationMath.uprightSize(640, 480, 180))
        assertEquals(Pair(480, 640), RotationMath.uprightSize(640, 480, 270))
        assertEquals(Pair(480, 640), RotationMath.uprightSize(640, 480, -90))
    }

    @Test
    fun rotationCommandParses() {
        val ok = PhoneCommand.parse(org.json.JSONObject("""{"cmd":"rotation","value":"portrait"}"""))
        assertEquals(PhoneCommand.Rotation(ScreenRotation.PORTRAIT), ok)
        assert(PhoneCommand.parse(org.json.JSONObject("""{"cmd":"rotation","value":"left"}""")) is PhoneCommand.Invalid)
        assert(PhoneCommand.parse(org.json.JSONObject("""{"cmd":"rotation"}""")) is PhoneCommand.Invalid)
    }
}
