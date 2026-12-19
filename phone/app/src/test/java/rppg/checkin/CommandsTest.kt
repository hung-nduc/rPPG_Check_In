package rppg.checkin

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CommandsTest {
    private fun parse(s: String) = PhoneCommand.parse(JSONObject(s))

    @Test
    fun lockAndUnlock() {
        assertEquals(PhoneCommand.Lock, parse("""{"cmd":"lock"}"""))
        assertEquals(PhoneCommand.Unlock, parse("""{"cmd":"unlock"}"""))
    }

    @Test
    fun detectorAcceptsKnownValuesOnly() {
        assertEquals(PhoneCommand.Detector("npu"), parse("""{"cmd":"detector","value":"npu"}"""))
        assertTrue(parse("""{"cmd":"detector","value":"tpu"}""") is PhoneCommand.Invalid)
        assertTrue(parse("""{"cmd":"detector"}""") is PhoneCommand.Invalid)
    }

    @Test
    fun benchFramesOptionalAndBounded() {
        assertEquals(PhoneCommand.Bench(null), parse("""{"cmd":"bench"}"""))
        assertEquals(PhoneCommand.Bench(30), parse("""{"cmd":"bench","frames":30}"""))
        assertTrue(parse("""{"cmd":"bench","frames":0}""") is PhoneCommand.Invalid)
        assertTrue(parse("""{"cmd":"bench","frames":9999}""") is PhoneCommand.Invalid)
    }

    @Test
    fun standaloneNeedsABoolean() {
        assertEquals(PhoneCommand.Standalone(true), parse("""{"cmd":"standalone","on":true}"""))
        assertEquals(PhoneCommand.Standalone(false), parse("""{"cmd":"standalone","on":false}"""))
        assertTrue(parse("""{"cmd":"standalone"}""") is PhoneCommand.Invalid)
        assertTrue(parse("""{"cmd":"standalone","on":"yes"}""") is PhoneCommand.Invalid)
        assertTrue(parse("""{"cmd":"standalone","on":1}""") is PhoneCommand.Invalid)
    }

    @Test
    fun torchNeedsABoolean() {
        assertEquals(PhoneCommand.Torch(true), parse("""{"cmd":"torch","on":true}"""))
        assertEquals(PhoneCommand.Torch(false), parse("""{"cmd":"torch","on":false}"""))
        assertTrue(parse("""{"cmd":"torch"}""") is PhoneCommand.Invalid)
        assertTrue(parse("""{"cmd":"torch","on":"yes"}""") is PhoneCommand.Invalid)
        assertTrue(parse("""{"cmd":"torch","on":1}""") is PhoneCommand.Invalid)
    }

    @Test
    fun torchNoFlashAckPayload() {
        val a = PhoneReplies.ack(9L, "torch", false, "no flash on this camera")
        assertEquals("torch", a.getString("cmd"))
        assertFalse(a.getBoolean("ok"))
        assertEquals("no flash on this camera", a.getString("msg"))
    }

    @Test
    fun standaloneAckPayload() {
        val a = PhoneReplies.ack(7L, "standalone", true, "standalone forced")
        assertEquals("standalone", a.getString("cmd"))
        assertTrue(a.getBoolean("ok"))
        assertEquals(7L, a.getLong("t"))
    }

    @Test
    fun detectorRulesNpuIsQualcommOnly() {
        // CPU and GPU run MediaPipe or Qualcomm; the NPU runs Qualcomm only.
        assertEquals(listOf("gpu", "cpu", "npu", "npu-w8a8", "qnn-gpu", "qnn-cpu"), DETECTORS)
    }

    @Test
    fun unknownCommandKeepsItsName() {
        val c = parse("""{"cmd":"reboot"}""") as PhoneCommand.Invalid
        assertEquals("reboot", c.cmd)
    }

    @Test
    fun ackAndBenchPayloads() {
        val a = PhoneReplies.ack(5L, "lock", true, "ok")
        assertEquals("lock", a.getString("cmd"))
        assertTrue(a.getBoolean("ok"))
        val b = PhoneReplies.bench(5L, "running", 1.7)
        assertEquals(1.0, b.getDouble("progress"), 1e-9)
        assertFalse(b.has("rows"))
    }

    @Test
    fun csvRowBecomesJsonWithQuotedCommas() {
        val header = listOf("backend", "model", "init_ms", "mean_dist", "note")
        val o = BenchCsv.toJson(header, """qnn-npu,"float, v1",12.500,,"FAILED x, y"""")
        assertEquals("qnn-npu", o.getString("backend"))
        assertEquals("float, v1", o.getString("model"))
        assertEquals(12.5, o.getDouble("init_ms"), 1e-9)
        assertTrue(o.isNull("mean_dist"))
        assertEquals("FAILED x, y", o.getString("note"))
    }

    @Test
    fun benchHeaderMatchesRowWidth() {
        assertEquals(27, Benchmark.HEADER.split(",").size)
    }

    @Test
    fun benchRowCarriesDeviceAndSoc() {
        val header = Benchmark.HEADER.split(",")
        assertEquals("device", header[header.size - 2])
        assertEquals("soc", header.last())
        val o = BenchCsv.toJson(listOf("backend", "note", "device", "soc"), "gpu,ok,SM-S911U,SM8550")
        assertEquals("SM-S911U", o.getString("device"))
        assertEquals("SM8550", o.getString("soc"))
    }
}
