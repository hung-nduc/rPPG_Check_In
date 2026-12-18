package rppg.checkin

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.sin

/** The Kotlin signal chain against the golden files of the Rust hub (hub/tests/golden/synthetic). */
class PhoneChainTest {
    private val repo = File(System.getProperty("rppg.repo") ?: "../..")
    private val names = listOf("forehead", "cheek_right", "cheek_left")

    private class Csv(val header: List<String>, val rows: List<List<String>>) {
        fun text(col: String): List<String> = header.indexOf(col).also { require(it >= 0) { col } }.let { i -> rows.map { it[i] } }
        fun num(col: String): DoubleArray = text(col).map { it.toDoubleOrNull() ?: Double.NaN }.toDoubleArray()
    }

    private fun csv(name: String): Csv {
        val lines = File(repo, "hub/tests/golden/synthetic/$name").readLines().filter { it.isNotEmpty() }
        return Csv(lines[0].split(','), lines.drop(1).map { it.split(',') })
    }

    private fun input(): Pair<LongArray, List<Pair<String, Array<DoubleArray>>>> {
        val m = csv("means.csv")
        val t = m.text("t0_ns").map { it.toLong() }.toLongArray() // does not fit a Double
        val means = names.map { n ->
            val r = m.num("${n}_r")
            val g = m.num("${n}_g")
            val b = m.num("${n}_b")
            n to Array(t.size) { i -> doubleArrayOf(r[i], g[i], b[i]) }
        }
        return t to means
    }

    /** Largest |a - b| / max(|b|, 1) over the samples; NaN must meet NaN. */
    private fun maxRel(name: String, mine: DoubleArray, want: DoubleArray): Double {
        assertEquals("$name length", want.size, mine.size)
        var worst = 0.0
        for (i in want.indices) {
            if (want[i].isNaN()) {
                assertTrue("$name[$i]: ${mine[i]} where the golden file has NaN", mine[i].isNaN())
            } else {
                assertTrue("$name[$i]: NaN", !mine[i].isNaN())
                worst = max(worst, abs(mine[i] - want[i]) / max(abs(want[i]), 1.0))
            }
        }
        return worst
    }

    @Test fun resamplePosAndBandpassMatchGolden() {
        val (tNs, means) = input()
        val g = csv("grid.csv")
        val tS = DoubleArray(tNs.size) { (tNs[it] - tNs[0]) / 1e9 }
        val grid = DoubleArray(g.rows.size) { it / Signal.FS }
        var worstResample = 0.0
        var worstPos = 0.0
        var worstPulse = 0.0
        for ((name, rgb) in means) {
            val rs = Signal.resample(tS, rgb, grid)
            for ((c, ch) in listOf("r", "g", "b").withIndex()) {
                worstResample = max(worstResample, maxRel("${name}_$ch", DoubleArray(rs.size) { rs[it][c] }, g.num("${name}_$ch")))
            }
            val missing = BooleanArray(rs.size) { rs[it][0].isNaN() }
            val raw = DoubleArray(rs.size) { Double.NaN }
            for ((a, b) in Signal.runs(missing)) if (b - a >= Signal.POS_LEN) Signal.pos(rs, a, b).copyInto(raw, a)
            worstPos = max(worstPos, maxRel("${name}_pos", raw, g.num("${name}_pos")))
            worstPulse = max(worstPulse, maxRel("${name}_pulse", Signal.pulseTrace(rs, Algo.POS), g.num("${name}_pulse")))
        }
        println("golden max relative differences: resample $worstResample, pos $worstPos, pulse $worstPulse")
        assertTrue("resample $worstResample", worstResample <= 1e-9)
        assertTrue("pos $worstPos", worstPos <= 1e-7)
        assertTrue("pulse $worstPulse", worstPulse <= 1e-7)
    }

    private fun checkEstimates(algo: Algo) {
        val (tNs, means) = input()
        val want = csv("estimates_${algo.label}.csv")
        val est = Signal.run(tNs, means, algo)
        assertEquals(want.rows.size, est.size)
        val tEnd = want.text("t_end_ms").map { it.toLong() }
        val bpm = want.num("bpm")
        val snr = want.num("snr_db")
        val quality = want.text("quality")
        val regions = want.text("regions")
        val weights = want.text("weights")
        var worstBpm = 0.0
        var worstSnr = 0.0
        var worstWeight = 0.0
        for ((i, e) in est.withIndex()) {
            assertEquals("window $i time", tEnd[i], e.tEndMs)
            assertEquals("window $i quality", quality[i], Signal.quality(e.result.snrDb))
            val b = e.result.bpm
            if (b == null) {
                assertTrue("window $i: no bpm, golden has ${bpm[i]}", bpm[i].isNaN())
            } else {
                assertTrue("window $i: golden has no bpm", !bpm[i].isNaN())
                worstBpm = max(worstBpm, abs(b - bpm[i]))
                worstSnr = max(worstSnr, abs(e.result.snrDb!! - snr[i]))
                assertEquals("window $i regions", regions[i], e.result.regions.joinToString("+"))
                val ws = weights[i].split('+').map { it.toDouble() }
                for ((k, w) in e.result.weights.withIndex()) worstWeight = max(worstWeight, abs(w - ws[k]))
            }
        }
        println("golden ${algo.label}: ${est.size} windows, max bpm diff $worstBpm, max SNR diff $worstSnr dB, max weight diff $worstWeight")
        assertTrue("bpm $worstBpm", worstBpm <= 0.5)
        assertTrue("snr $worstSnr", worstSnr < 1e-4)
        assertTrue("weights $worstWeight", worstWeight < 1e-5) // the file prints 6 decimals
    }

    @Test fun estimatesPosMatchGolden() = checkEstimates(Algo.POS)

    @Test fun estimatesChromMatchGolden() = checkEstimates(Algo.CHROM)

    @Test fun liveEqualsBatch() {
        val (tNs, means) = input()
        val live = LiveChain(names, Algo.POS)
        val got = ArrayList<Signal.Estimate>()
        for (i in tNs.indices) {
            live.push(tNs[i], means.map { (_, rgb) -> rgb[i].takeUnless { v -> v[0].isNaN() } })
            got.addAll(live.due())
        }
        val (t, m) = live.buffer()
        val batch = Signal.run(t, m, Algo.POS)
        // Live stops DELAY samples short of the end; every window it gave is identical.
        assertTrue("${got.size} vs ${batch.size}", got.isNotEmpty() && got.size >= batch.size - 3)
        for ((a, b) in got.zip(batch)) {
            assertEquals(b.tEndMs, a.tEndMs)
            assertEquals(b.result.bpm, a.result.bpm)
            assertEquals(b.result.snrDb, a.result.snrDb)
            assertEquals(b.result.regions, a.result.regions)
        }
        val want = csv("estimates_pos.csv")
        assertEquals(want.text("t_end_ms")[0].toLong(), got[0].tEndMs)
    }

    @Test fun resetStartsOver() {
        val live = LiveChain(names, Algo.POS)
        val c = doubleArrayOf(190.0, 135.0, 115.0)
        for (i in 0 until 100) live.push(i * 33_333_333L, listOf(c, c, c))
        assertTrue(live.progress() > 0.0)
        live.reset(Algo.CHROM)
        assertEquals(0, live.frames)
        assertEquals(0.0, live.progress(), 0.0)
        assertEquals(Algo.CHROM, live.algo)
    }

    @Test fun fftMatchesDirectDft() {
        val n = 16
        val x = DoubleArray(n) { sin(0.7 * it) + 0.3 * (it % 5) }
        val y = DoubleArray(n) { cos(1.3 * it) - 0.1 * it }
        val re = x.copyOf()
        val im = y.copyOf()
        Fft(n).transform(re, im)
        var worst = 0.0
        for (k in 0 until n) {
            var sr = 0.0
            var si = 0.0
            for (j in 0 until n) {
                val a = -2.0 * PI * k * j / n
                sr += x[j] * cos(a) - y[j] * sin(a)
                si += x[j] * sin(a) + y[j] * cos(a)
            }
            worst = max(worst, max(abs(sr - re[k]), abs(si - im[k])))
        }
        assertTrue("fft vs dft $worst", worst < 1e-12)
    }

    @Test fun hannIsNumpysSymmetricWindow() {
        val w = Signal.hann(5)
        assertEquals(0.0, w[0], 1e-15)
        assertEquals(0.5, w[1], 1e-15)
        assertEquals(1.0, w[2], 1e-15)
        assertEquals(0.0, w[4], 1e-15)
    }
}
