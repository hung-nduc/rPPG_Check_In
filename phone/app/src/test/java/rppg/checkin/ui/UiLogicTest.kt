package rppg.checkin.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import rppg.checkin.DETECTORS
import rppg.checkin.StandaloneState

class UiLogicTest {
    private val base = CameraStatus(paired = true, hubName = "kiosk", host = "10.0.0.2", frameConnected = true, rttMs = 110.4)

    @Test
    fun hubChipStates() {
        assertEquals(ChipSpec("kiosk", ChipStyle.GREEN, ChipIcon.LOCK), StatusChips.hub(base))
        assertEquals(ChipSpec("Hub not found", ChipStyle.AMBER), StatusChips.hub(base.copy(frameConnected = false)))
        assertEquals("kiosk · connecting", StatusChips.hub(base.copy(frameConnected = false, hubFound = true)).text)
        assertEquals(ChipSpec("Not paired · 10.0.0.2", ChipStyle.GREY), StatusChips.hub(base.copy(paired = false, frameConnected = false)))
        assertEquals(ChipSpec("App too old", ChipStyle.AMBER), StatusChips.hub(base.copy(frameConnected = false, outdated = true)))
    }

    @Test
    fun delayText() {
        assertEquals("TLS · 110 ms", StatusChips.delay(base))
        assertEquals("TLS", StatusChips.delay(base.copy(rttMs = null)))
        assertEquals("plain · 110 ms", StatusChips.delay(base.copy(paired = false)))
        assertNull(StatusChips.delay(base.copy(frameConnected = false)))
    }

    @Test
    fun processorChip() {
        assertEquals(ChipSpec("NPU 2.7 ms", ChipStyle.BLUE), StatusChips.processor("npu", 2.7))
        assertEquals(ChipStyle.BLUE, StatusChips.processor("npu-w8a8", 0.0).style)
        assertEquals(ChipStyle.ORANGE, StatusChips.processor("gpu", 12.0).style)
        assertEquals(ChipStyle.ORANGE, StatusChips.processor("qnn-gpu", 12.0).style)
        assertEquals(ChipSpec("CPU", ChipStyle.GREY), StatusChips.processor("qnn-cpu", 0.0))
    }

    @Test
    fun stripChips() {
        val chips = StatusChips.strip(base.copy(fps = 31, face = true, locked = true, detector = "npu", detectMs = 2.7, torchOn = false))
        assertEquals(listOf("31 fps", "Face found", "Exposure locked", "NPU 2.7 ms", "Flash off", "L1"), chips.map { it.text })
        val warn = StatusChips.strip(base.copy(torchOn = true, standalone = "auto"))
        assertEquals("Exposure unlocked", warn[2].text)
        assertEquals(ChipStyle.AMBER, warn[2].style)
        assertEquals(ChipSpec("Flash on", ChipStyle.AMBER), warn[4])
        assertEquals(ChipSpec("Standalone · hub lost", ChipStyle.AMBER), warn.last())
        assertEquals("Standalone · forced", StatusChips.strip(base.copy(standalone = "forced")).last().text)
    }

    @Test
    fun idleChipAndTag() {
        val idle = base.copy(fps = 2, idle = true)
        assertEquals(ChipSpec("Idle", ChipStyle.NEUTRAL, ChipIcon.DOT_GREY), StatusChips.strip(idle).first())
        assertEquals("Idle, waiting for a face" to false, StatusChips.tag(idle))
        assertEquals("Not connected" to false, StatusChips.tag(idle.copy(frameConnected = false)))
    }

    @Test
    fun tag() {
        assertEquals("Sending to the hub" to true, StatusChips.tag(base))
        assertEquals("Not connected" to false, StatusChips.tag(base.copy(frameConnected = false)))
    }

    @Test
    fun detectorMappingRoundTripsAllValues() {
        for (d in DETECTORS) {
            val c = DetectorChoice.parse(d)
            assertTrue(d, c.valid)
            assertEquals(d, c.detector)
        }
        assertEquals(DetectorChoice(Processor.NPU, DetectorModel.QUALCOMM_8BIT), DetectorChoice.parse("npu-w8a8"))
        assertEquals(DetectorChoice(Processor.GPU, DetectorModel.MEDIAPIPE), DetectorChoice.parse("gpu"))
        assertEquals(DetectorChoice(Processor.CPU, DetectorModel.QUALCOMM_FLOAT), DetectorChoice.parse("qnn-cpu"))
    }

    @Test
    fun detectorAllowedCombinations() {
        assertFalse(DetectorChoice.isValid(Processor.NPU, DetectorModel.MEDIAPIPE))
        assertFalse(DetectorChoice.isValid(Processor.GPU, DetectorModel.QUALCOMM_8BIT))
        assertFalse(DetectorChoice.isValid(Processor.CPU, DetectorModel.QUALCOMM_8BIT))
        assertTrue(DetectorChoice.isValid(Processor.NPU, DetectorModel.QUALCOMM_8BIT))
        val npu8 = DetectorChoice.parse("npu-w8a8")
        // 8-bit does not exist on the GPU: the model falls back to Qualcomm float.
        assertEquals("qnn-gpu", npu8.withProcessor(Processor.GPU).detector)
        // MediaPipe does not exist on the NPU.
        assertEquals("npu", DetectorChoice.parse("gpu").withProcessor(Processor.NPU).detector)
        assertEquals("cpu", DetectorChoice.parse("qnn-cpu").withModel(DetectorModel.MEDIAPIPE).detector)
        // An invalid model choice changes nothing.
        assertEquals(npu8, npu8.withModel(DetectorModel.MEDIAPIPE))
        assertEquals("gpu", DetectorChoice.parse("nonsense").detector)
    }

    private fun heart(
        has: Boolean = true,
        final: Boolean = false,
        bpm: Double? = null,
        q: String? = "weak",
        progress: Double = 0.0,
        prev: Double = 0.0,
    ) = HeartModel.build(has, final, bpm, q, progress, prev, 4.1, "pos", 15.0, true, true)

    @Test
    fun heartNoEstimateYet() {
        assertEquals("Starting", heart(has = false).qualityText)
    }

    @Test
    fun heartMeasuringShowsProgress() {
        val v = heart(progress = 0.45)
        assertEquals("Measuring… 45 %", v.qualityText)
        assertEquals("--", v.big)
        assertEquals(0.45f, v.fraction, 1e-6f)
    }

    @Test
    fun heartFaceLostWhenProgressFallsToZero() {
        val v = heart(progress = 0.0, prev = 0.3)
        assertEquals("Face lost, starting again", v.qualityText)
        assertEquals("Measuring… 0 %", heart(progress = 0.0, prev = 0.0).qualityText)
    }

    @Test
    fun heartFinalWithoutBpmIsNotWaiting() {
        val v = heart(final = true, bpm = null, progress = 1.0)
        assertEquals("No reading", v.qualityText)
        assertEquals("No reading: the face was lost too often in the last 15 s", v.note)
        assertEquals(ChipStyle.AMBER, v.chip)
        assertEquals("--", v.big)
        assertFalse(v.caption.contains("waiting"))
    }

    @Test
    fun heartFinalWithoutBpmMidRunShowsMeasuring() {
        // The face came back 6 s ago: the chain's estimate has no number and reports the face run.
        val v = heart(final = true, bpm = null, progress = 0.27, prev = 0.2)
        assertEquals("Measuring… 27 %", v.qualityText)
        assertEquals("--", v.big)
    }

    @Test
    fun heartWeakAndGood() {
        val weak = heart(final = true, bpm = 71.0, q = "weak", progress = 1.0)
        assertEquals("71", weak.big)
        assertEquals("weak, not reliable", weak.caption)
        assertEquals("Weak signal", weak.qualityText)
        assertEquals(HeartTone.WEAK, weak.tone)
        val good = heart(final = true, bpm = 71.6, q = "good", progress = 1.0)
        assertEquals("72", good.big)
        assertEquals(HeartTone.GOOD, good.tone)
        assertEquals("SNR 4.1 dB · POS · 15 s window", good.detail)
        assertEquals(HeartTone.FAIR, heart(final = true, bpm = 60.0, q = "fair", progress = 1.0).tone)
        assertEquals("Face found, exposure locked", good.faceLine)
    }

    @Test
    fun hubNumber() {
        assertEquals("71.8" to "for comparison", HeartModel.hub(true, 71.84, "good", 900))
        assertEquals("--" to "hub not connected", HeartModel.hub(false, 71.0, "good", 0))
        assertEquals("--" to "no reading yet", HeartModel.hub(true, 71.0, "good", 9_000))
        assertEquals("--" to "no reading yet", HeartModel.hub(true, null, null, 0))
        assertEquals("--", HeartModel.hub(true, 71.0, "weak", 0).first)
    }

    @Test
    fun screenForcesStandaloneUntilLeft() {
        val s = StandaloneState(0)
        s.observe(1_000, true, 900)
        assertEquals("off", s.mode(1_000))
        s.screenOpen = true
        assertEquals("forced", s.mode(1_000))
        s.screenOpen = false
        assertEquals("off", s.mode(1_000))
    }

    @Test
    fun hubCommandAndScreenAreIndependent() {
        val s = StandaloneState(0)
        s.observe(1_000, true, 900)
        s.forced = true // hub command
        s.screenOpen = true
        s.screenOpen = false // leaving the screen must not cancel the hub's command
        assertEquals("forced", s.mode(1_000))
        s.screenOpen = true
        s.forced = false // the hub's "off" does not end it while the screen is open
        assertEquals("forced", s.mode(1_000))
        s.screenOpen = false
        assertEquals("off", s.mode(1_000))
    }

    @Test
    fun autoStillShowsWhenNothingForces() {
        val s = StandaloneState(0)
        assertEquals("auto", s.mode(6_000))
    }
}
