package rppg.checkin

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class IdleStateTest {
    private val min = 60_000L
    private val changes = mutableListOf<Boolean>()
    private val s = IdleState(0, onChange = { changes += it })

    private fun idleAt(nowMs: Long): Boolean {
        s.update(nowMs)
        return s.idle
    }

    @Test
    fun startsAfterTwoMinutes() {
        assertFalse(idleAt(2 * min - 1))
        assertTrue(idleAt(2 * min))
        assertTrue(idleAt(3 * min))
        assertEquals(listOf(true), changes)
    }

    @Test
    fun aFaceTouchOrCommandWakesAndRestartsTheTime() {
        assertTrue(idleAt(2 * min))
        s.wake(3 * min)
        assertFalse(s.idle)
        assertFalse(idleAt(5 * min - 1))
        assertTrue(idleAt(5 * min))
        assertEquals(listOf(true, false, true), changes)
    }

    @Test
    fun neverDuringASession() {
        assertTrue(idleAt(2 * min))
        s.onSession(true, 3 * min)
        assertFalse(s.idle)
        assertFalse(idleAt(13 * min))
        s.onSession(false, 13 * min)
        assertFalse(idleAt(15 * min - 1))
        assertTrue(idleAt(15 * min))
    }

    @Test
    fun aStudyCommandHoldsForThirtyMinutes() {
        assertTrue(idleAt(2 * min))
        s.onStudy(3 * min)
        assertFalse(s.idle)
        assertFalse(idleAt(33 * min - 1))
        assertTrue(idleAt(33 * min))
    }

    @Test
    fun blockedTimeDoesNotCount() {
        s.setBlocked(true, min)
        assertFalse(idleAt(10 * min))
        s.setBlocked(false, 10 * min)
        assertFalse(idleAt(12 * min - 1))
        // Staying unblocked does not restart the time.
        s.setBlocked(false, 12 * min - 1)
        assertTrue(idleAt(12 * min))
        s.setBlocked(true, 13 * min)
        assertFalse(s.idle)
    }

    @Test
    fun twoFramesASecondWhileIdle() {
        assertEquals(0L, s.frameGapNs(30))
        assertEquals(90_000_000L, s.frameGapNs(10))
        assertTrue(idleAt(2 * min))
        assertEquals(IdleState.IDLE_FRAME_GAP_NS, s.frameGapNs(30))
        assertEquals(IdleState.IDLE_FRAME_GAP_NS, s.frameGapNs(10))
        s.wake(3 * min)
        assertEquals(0L, s.frameGapNs(30))
    }
}
