package rppg.checkin

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class StandaloneTest {
    @Test
    fun offWhileHubAnswers() {
        val s = StandaloneState(0)
        s.observe(1_000, true, 0)
        s.observe(2_000, true, 1_500)
        assertEquals("off", s.mode(2_000))
        s.observe(7_000, true, 6_500)
        assertEquals("off", s.mode(7_000))
    }

    @Test
    fun autoAfterFiveSecondsWithoutContact() {
        val s = StandaloneState(0)
        s.observe(1_000, false)
        assertEquals("off", s.mode(4_999))
        assertEquals("auto", s.mode(5_000))
    }

    @Test
    fun autoFromTheStartWhenNeverConnected() {
        val s = StandaloneState(10_000)
        s.observe(12_000, false)
        assertEquals("off", s.mode(12_000))
        s.observe(16_000, false)
        assertEquals("auto", s.mode(16_000))
    }

    @Test
    fun linkLostThenBackReturnsToOff() {
        val s = StandaloneState(0)
        s.observe(1_000, true, 900)
        s.observe(2_000, true, 900)
        s.observe(3_000, false) // lost; the last contact was at 2 s
        assertEquals("off", s.mode(6_999))
        assertEquals("auto", s.mode(7_000))
        s.observe(9_000, true, 0) // link open again: contact right away
        assertEquals("off", s.mode(9_000))
    }

    @Test
    fun pongAloneEndsAuto() {
        val s = StandaloneState(0)
        assertEquals("auto", s.mode(20_000))
        s.observe(20_000, false, 19_900)
        assertEquals("off", s.mode(20_000))
    }

    @Test
    fun silentOpenLinkIsLostAfterGrace() {
        val s = StandaloneState(0)
        s.observe(1_000, true, 1_000) // pong at 1 s
        for (t in 2_000L..16_000L step 1_000L) s.observe(t, true, 1_000)
        assertEquals("off", s.mode(16_000))
        for (t in 17_000L..21_000L step 1_000L) s.observe(t, true, 1_000)
        assertEquals("auto", s.mode(21_000))
        s.observe(22_000, true, 21_900) // the hub answers again
        assertEquals("off", s.mode(22_000))
    }

    @Test
    fun forcedWinsAndEndsOnSwitchOff() {
        val s = StandaloneState(0)
        s.observe(1_000, true, 900)
        s.forced = true
        assertEquals("forced", s.mode(1_000))
        s.observe(30_000, false)
        assertEquals("forced", s.mode(30_000))
        s.forced = false
        assertEquals("auto", s.mode(30_000))
        s.observe(31_000, true, 30_900)
        assertEquals("off", s.mode(31_000))
    }

    @Test
    fun labels() {
        assertEquals("Standalone: hub not found", StandaloneState.label("auto"))
        assertEquals("Standalone (forced)", StandaloneState.label("forced"))
        assertEquals("", StandaloneState.label("off"))
    }

    @Test
    fun hubAddressValidation() {
        assertEquals("127.0.0.1", HubAddress.validate(" 127.0.0.1 "))
        assertEquals("192.168.43.1", HubAddress.validate("192.168.43.1"))
        assertEquals("hub.local", HubAddress.validate("hub.local"))
        assertEquals("laptop", HubAddress.validate("laptop"))
        assertNull(HubAddress.validate(""))
        assertNull(HubAddress.validate(null))
        assertNull(HubAddress.validate("ws://192.168.1.2"))
        assertNull(HubAddress.validate("192.168.1.2:8080"))
        assertNull(HubAddress.validate("192.168.1.256"))
        assertNull(HubAddress.validate("192.168.1"))
        assertNull(HubAddress.validate("my hub"))
        assertNull(HubAddress.validate("hub/ingest"))
        assertNull(HubAddress.validate("-bad.example"))
    }
}
