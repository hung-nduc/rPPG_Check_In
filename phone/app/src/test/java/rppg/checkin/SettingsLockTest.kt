package rppg.checkin

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Base64

class SettingsLockTest {
    @Test
    fun neverLockedWhileNotPaired() {
        val l = SettingsLock()
        assertFalse(l.locked(0))
        assertNull(l.unlockedUntil(0))
        l.paired = true
        assertTrue(l.locked(0))
        l.paired = false
        assertFalse(l.locked(1))
    }

    @Test
    fun pairedIsLockedUntilUnlockedAndRelocksAtExpiry() {
        val l = SettingsLock().apply { paired = true }
        l.unlockFor(1_000, 300)
        assertFalse(l.locked(1_000))
        assertFalse(l.locked(300_999))
        assertEquals(301_000L, l.unlockedUntil(2_000))
        assertTrue(l.locked(301_000))
        assertNull(l.unlockedUntil(301_000))
        assertTrue("stays locked later", l.locked(400_000))
    }

    @Test
    fun unlockIsCappedAtAnHourAndZeroLocksNow() {
        val l = SettingsLock().apply { paired = true }
        l.unlockFor(0, 99_999)
        assertEquals(3_600_000L, l.unlockedUntil(0))
        l.unlockFor(10, 0)
        assertTrue(l.locked(10))
        l.unlockFor(0, 60)
        l.lockNow()
        assertTrue(l.locked(1))
        l.unlockFor(0, -5)
        assertTrue(l.locked(1))
    }

    @Test
    fun unpairingEndsTheLockAtOnce() {
        val l = SettingsLock().apply { paired = true }
        assertTrue(l.locked(0))
        l.paired = false
        assertFalse(l.locked(0))
    }

    @Test
    fun holdRingShowsAfterTwoSecondsAndFinishesAtFifteen() {
        assertNull(HoldProgress.ring(0))
        assertNull(HoldProgress.ring(1_999))
        assertEquals(0f, HoldProgress.ring(2_000)!!, 1e-6f)
        assertEquals(0.5f, HoldProgress.ring(8_500)!!, 1e-6f)
        assertEquals(1f, HoldProgress.ring(20_000)!!, 1e-6f)
        assertFalse(HoldProgress.done(14_999))
        assertTrue(HoldProgress.done(15_000))
    }

    @Test
    fun fiveWrongPinsBlockForFiveMinutesThenDouble() {
        var l = PinLockout()
        val t = 1_000_000L
        for (n in 1..4) {
            l = l.afterWrong(t)
            assertEquals(0L, l.blockedForMs(t))
            assertEquals(5 - n, l.triesLeft())
        }
        l = l.afterWrong(t) // the fifth
        assertEquals(5 * 60_000L, l.blockedForMs(t))
        assertEquals(60_000L, l.blockedForMs(t + 4 * 60_000))
        assertEquals(0L, l.blockedForMs(t + 5 * 60_000))
        // one more wrong try after the wait: ten minutes, then twenty, forty
        val t2 = t + 6 * 60_000
        l = l.afterWrong(t2)
        assertEquals(10 * 60_000L, l.blockedForMs(t2))
        l = l.afterWrong(t2 + 10 * 60_000)
        assertEquals(20 * 60_000L, l.blockedForMs(t2 + 10 * 60_000))
        l = l.afterWrong(0)
        assertEquals(40 * 60_000L, l.blockedForMs(0))
    }

    @Test
    fun theBlockStopsGrowingAtADay() {
        var l = PinLockout(failures = 40)
        l = l.afterWrong(0)
        assertEquals(24 * 3600_000L, l.blockedForMs(0))
    }

    @Test
    fun aRightPinClearsTheCountersViaANewObject() {
        val l = PinLockout().afterWrong(0).afterWrong(0)
        assertEquals(2, l.failures)
        assertEquals(PinLockout(), PinLockout())
    }

    // ---- the PIN hash: the same vector as hub/src/techpin.rs

    private val salt = "AAECAwQFBgcICQoLDA0ODw=="
    private val hash = "hp5sg1DFvrCsw5n7qsO2DSIEM4lrJqZHc00NjxWG4fo="

    private fun record(): TechPin =
        TechPin.fromJson(JSONObject().put("salt", salt).put("iter", 100_000).put("hash", hash))!!

    @Test
    fun pbkdf2MatchesTheHubsVector() {
        assertEquals(hash, Base64.getEncoder().encodeToString(TechPin.derive("1234", Base64.getDecoder().decode(salt), 100_000, 32)))
        val p = record()
        assertTrue(p.verify("1234"))
        assertFalse(p.verify("1235"))
        assertFalse(p.verify(""))
        assertFalse(p.verify("123"))
        assertFalse(p.verify("12345678901"))
        assertFalse(p.verify("12a4"))
    }

    @Test
    fun jsonRoundTripAndBadRecords() {
        val p = record()
        assertTrue(TechPin.parse(p.toJson().toString())!!.verify("1234"))
        assertNull(TechPin.fromJson(null))
        assertNull(TechPin.parse(null))
        assertNull(TechPin.parse("not json"))
        assertNull(TechPin.fromJson(JSONObject().put("salt", salt).put("iter", 5).put("hash", hash)))
        assertNull(TechPin.fromJson(JSONObject().put("salt", salt).put("iter", 100_000_000).put("hash", hash)))
        assertNull(TechPin.fromJson(JSONObject().put("salt", "!!").put("iter", 100_000).put("hash", hash)))
        assertNull(TechPin.fromJson(JSONObject().put("iter", 100_000).put("hash", hash)))
        assertNotNull(TechPin.fromJson(JSONObject().put("salt", salt).put("iter", 1000).put("hash", hash)))
    }

    @Test
    fun pinShape() {
        assertTrue(TechPin.validShape("1234"))
        assertTrue(TechPin.validShape("12345678"))
        assertFalse(TechPin.validShape("123"))
        assertFalse(TechPin.validShape("123456789"))
        assertFalse(TechPin.validShape("12 4"))
    }

    @Test
    fun unlockCommandParsing() {
        fun p(s: String) = PhoneCommand.parse(JSONObject(s))
        assertEquals(PhoneCommand.SettingsUnlock(300), p("""{"unlock_s":300}"""))
        assertEquals(PhoneCommand.SettingsUnlock(0), p("""{"unlock_s":0}"""))
        assertEquals(PhoneCommand.SettingsUnlock(3600), p("""{"unlock_s":999999}"""))
        assertTrue(p("""{"unlock_s":-1}""") is PhoneCommand.Invalid)
        assertTrue(p("""{"unlock_s":"300"}""") is PhoneCommand.Invalid)
        assertTrue(p("""{"unlock_s":1.5}""") is PhoneCommand.Invalid)
        // the exposure commands are untouched
        assertEquals(PhoneCommand.Unlock, p("""{"cmd":"unlock"}"""))
    }
}
