package rppg.checkin

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ScanLogicTest {
    @Test
    fun squareIsSixtyFivePercentOfShorterSide() {
        val p = ScanGeometry.square(1000f, 2000f)
        assertEquals(650f, p.width, 0.01f)
        assertEquals(650f, p.height, 0.01f)
        assertEquals(500f, (p.left + p.right) / 2, 0.01f)
        val l = ScanGeometry.square(2000f, 1000f)
        assertEquals(650f, l.width, 0.01f)
        assertTrue(l.right < 0.6f * 2000f) // on the left, text on the right
    }

    @Test
    fun fillMappingCropsAndScales() {
        // 480x640 frame on a 1000x2000 view, fill: scale 3.125, frame 1500x2000, 250 px cut off each side.
        val sq = FRect(175f, 700f, 825f, 1350f)
        val r = ScanGeometry.mapToFrame(sq, 1000f, 2000f, 480, 640, fill = true, mirrored = false)!!
        assertEquals(IRect(136, 224, 344, 432), r)
    }

    @Test
    fun fitMappingKeepsLetterbox() {
        // 400x400 frame in a 800x1000 view, fit: scale 2, frame 800x800 at y 100.
        val r = ScanGeometry.mapToFrame(FRect(100f, 300f, 500f, 700f), 800f, 1000f, 400, 400, fill = false, mirrored = false)!!
        assertEquals(IRect(50, 100, 250, 300), r)
    }

    @Test
    fun mirroredFlipsLeftRight() {
        val sq = FRect(0f, 0f, 200f, 200f)
        val n = ScanGeometry.mapToFrame(sq, 400f, 400f, 400, 400, fill = true, mirrored = false)!!
        val m = ScanGeometry.mapToFrame(sq, 400f, 400f, 400, 400, fill = true, mirrored = true)!!
        assertEquals(IRect(0, 0, 200, 200), n)
        assertEquals(IRect(200, 0, 400, 200), m)
    }

    @Test
    fun squareOutsideFrameIsClampedOrNull() {
        val r = ScanGeometry.mapToFrame(FRect(-100f, 0f, 100f, 200f), 400f, 400f, 400, 400, fill = true, mirrored = false)!!
        assertEquals(IRect(0, 0, 100, 200), r)
        assertNull(ScanGeometry.mapToFrame(FRect(0f, 0f, 100f, 100f), 0f, 400f, 400, 400, fill = true, mirrored = false))
        assertNull(ScanGeometry.mapToFrame(FRect(0f, 0f, 100f, 100f), 400f, 400f, 0, 0, fill = true, mirrored = false))
        // fit with a square entirely in the letterbox
        assertNull(ScanGeometry.mapToFrame(FRect(0f, 0f, 100f, 50f), 800f, 1000f, 400, 400, fill = false, mirrored = false))
    }

    @Test
    fun validCodeStartsPairing() {
        val s = ScanFlow.next(ScanState.Looking(), ScanEvent.CodeRead(true))
        assertEquals(ScanState.Pairing, s)
        assertFalse(ScanFlow.accepting(s))
        assertEquals("Code found, pairing…", ScanFlow.status(s))
    }

    @Test
    fun foreignCodeKeepsLookingWithNote() {
        val s = ScanFlow.next(ScanState.Looking(), ScanEvent.CodeRead(false))
        assertEquals(ScanState.Looking(ScanFlow.NOT_KIOSK), s)
        assertTrue(ScanFlow.accepting(s))
        assertEquals(ScanFlow.NOT_KIOSK, ScanFlow.status(s))
        assertEquals("Looking for a code…", ScanFlow.status(ScanState.Looking()))
    }

    @Test
    fun successAndFailure() {
        assertEquals(ScanState.Success("kiosk"), ScanFlow.next(ScanState.Pairing, ScanEvent.PairOk("kiosk")))
        assertEquals("Paired with kiosk", ScanFlow.status(ScanState.Success("kiosk")))
        val f = ScanFlow.next(ScanState.Pairing, ScanEvent.PairFailed("Wrong code"))
        assertEquals(ScanState.Failed("Wrong code"), f)
        assertTrue(ScanFlow.showsTryAgain(f))
        assertFalse(ScanFlow.accepting(f))
        assertEquals(ScanState.Looking(), ScanFlow.next(f, ScanEvent.TryAgain))
    }

    @Test
    fun eventsThatDoNotFitChangeNothing() {
        assertEquals(ScanState.Pairing, ScanFlow.next(ScanState.Pairing, ScanEvent.CodeRead(true)))
        assertEquals(ScanState.Looking(), ScanFlow.next(ScanState.Looking(), ScanEvent.PairOk("x")))
        assertEquals(ScanState.Looking(), ScanFlow.next(ScanState.Looking(), ScanEvent.PairFailed("x")))
        assertEquals(ScanState.Looking(), ScanFlow.next(ScanState.Looking(), ScanEvent.TryAgain))
        val ok = ScanState.Success("k")
        assertEquals(ok, ScanFlow.next(ok, ScanEvent.PairFailed("late")))
        assertNotNull(ScanFlow.status(ok))
    }
}
