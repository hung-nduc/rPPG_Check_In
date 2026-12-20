package rppg.checkin

import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.log10
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.sin
import kotlin.math.sqrt

/**
 * The signal chain of docs/SIGNAL.md in plain Kotlin (no Android classes), a step-by-step port
 * of hub/src/signal.rs (and so of analysis/rppg_ref/chain.py): same constants, same order, same
 * edge cases. Colour means are (N, 3) traces, `NaN` where a region is missing.
 */
object Signal {
    const val FS = 30.0
    const val LOW = 0.7
    const val HIGH = 4.0
    const val MAX_GAP_S = 0.5
    const val POS_LEN = 48
    const val CHROM_LEN = 48
    const val CHROM_STEP = 24
    const val WIN = 450
    const val STEP = 30
    const val SEG = 300
    const val NFFT = 4096
    const val HALF_SHARE = 0.3
    const val SNR_HALF_WIDTH = 0.1

    /** scipy.signal.butter(2, [0.7, 4.0], btype="bandpass", fs=30, output="sos") */
    val SOS = arrayOf(
        doubleArrayOf(0.07909371811698926, 0.15818743623397852, 0.07909371811698926, 1.0, -1.0578730338698499, 0.45331893326639167),
        doubleArrayOf(1.0, -2.0, 1.0, 1.0, -1.8104676460327398, 0.8352161615670907),
    )

    fun quality(snrDb: Double?): String = when {
        snrDb != null && snrDb >= 3.0 -> "good"
        snrDb != null && snrDb >= 0.0 -> "fair"
        else -> "weak"
    }

    // ------------------------------------------------------------------ step 2: resampling

    /**
     * Linear interpolation of the (N, 3) `values` at times `tS` (seconds, sorted) onto `grid`; rows
     * with any NaN are dropped first; NaN where the neighbours are more than MAX_GAP_S apart.
     */
    fun resample(tS: DoubleArray, values: Array<DoubleArray>, grid: DoubleArray): Array<DoubleArray> {
        val keep = tS.indices.filter { i -> values[i].none { it.isNaN() } }
        val t = DoubleArray(keep.size) { tS[keep[it]] }
        val v = Array(keep.size) { values[keep[it]] }
        val out = Array(grid.size) { doubleArrayOf(Double.NaN, Double.NaN, Double.NaN) }
        if (t.size < 2) return out
        val last = t[t.size - 1]
        for ((k, g) in grid.withIndex()) {
            if (g == last) {
                out[k] = v[v.size - 1].copyOf()
                continue
            }
            // index of the first t greater than g, so that t[idx - 1] <= g < t[idx]
            var lo = 0
            var hi = t.size
            while (lo < hi) {
                val mid = (lo + hi) ushr 1
                if (t[mid] <= g) lo = mid + 1 else hi = mid
            }
            val idx = lo
            if (idx == 0 || idx >= t.size) continue
            val i0 = idx - 1
            val i1 = idx
            val span = t[i1] - t[i0]
            if (span > MAX_GAP_S || span <= 0.0) continue
            val frac = (g - t[i0]) / span
            for (c in 0 until 3) out[k][c] = v[i0][c] + frac * (v[i1][c] - v[i0][c])
        }
        return out
    }

    /** (start, stop) of each run of present samples. */
    fun runs(missing: BooleanArray): List<Pair<Int, Int>> {
        val out = ArrayList<Pair<Int, Int>>()
        var start = -1
        for (i in missing.indices) {
            if (!missing[i] && start < 0) {
                start = i
            } else if (missing[i] && start >= 0) {
                out.add(start to i)
                start = -1
            }
        }
        if (start >= 0) out.add(start to missing.size)
        return out
    }

    // ------------------------------------------------------------------ step 3: pulse

    private fun mean(x: DoubleArray): Double {
        var s = 0.0
        for (v in x) s += v
        return s / x.size
    }

    /** Population standard deviation; 0 counts as 1e-12. */
    private fun std(x: DoubleArray): Double {
        val m = mean(x)
        var s = 0.0
        for (v in x) s += (v - m) * (v - m)
        val sd = sqrt(s / x.size)
        return if (sd > 0.0) sd else 1e-12
    }

    /** Each channel of rgb[from, from + len) divided by its mean. */
    private fun normalised(rgb: Array<DoubleArray>, from: Int, len: Int): Array<DoubleArray> =
        Array(3) { c ->
            val col = DoubleArray(len) { rgb[from + it][c] }
            val m = mean(col)
            DoubleArray(len) { col[it] / m }
        }

    fun pos(rgb: Array<DoubleArray>, a: Int = 0, b: Int = rgb.size): DoubleArray {
        val n = b - a
        val pulse = DoubleArray(n)
        if (n < POS_LEN) return pulse
        for (s in 0..n - POS_LEN) {
            val (r, g, bl) = normalised(rgb, a + s, POS_LEN)
            val s1 = DoubleArray(POS_LEN) { g[it] - bl[it] }
            val s2 = DoubleArray(POS_LEN) { g[it] + bl[it] - 2.0 * r[it] }
            val alpha = std(s1) / std(s2)
            val h = DoubleArray(POS_LEN) { s1[it] + alpha * s2[it] }
            val hm = mean(h)
            for (i in 0 until POS_LEN) pulse[s + i] += h[i] - hm
        }
        return pulse
    }

    /** numpy.hanning: the symmetric Hann window. */
    fun hann(n: Int): DoubleArray {
        if (n == 1) return doubleArrayOf(1.0)
        return DoubleArray(n) { 0.5 - 0.5 * cos(2.0 * PI * it / (n - 1)) }
    }

    fun chrom(rgb: Array<DoubleArray>, a: Int = 0, b: Int = rgb.size): DoubleArray {
        val n = b - a
        val pulse = DoubleArray(n)
        if (n < CHROM_LEN) return pulse
        val win = hann(CHROM_LEN)
        var s = 0
        while (s <= n - CHROM_LEN) {
            val (r, g, bl) = normalised(rgb, a + s, CHROM_LEN)
            val x = DoubleArray(CHROM_LEN) { 3.0 * r[it] - 2.0 * g[it] }
            val y = DoubleArray(CHROM_LEN) { 1.5 * r[it] + g[it] - 1.5 * bl[it] }
            val alpha = std(x) / std(y)
            val sig = DoubleArray(CHROM_LEN) { x[it] - alpha * y[it] }
            val m = mean(sig)
            for (i in 0 until CHROM_LEN) pulse[s + i] += win[i] * (sig[i] - m)
            s += CHROM_STEP
        }
        return pulse
    }

    // ------------------------------------------------------------------ step 4: band-pass

    /** Second-order sections, direct form II transposed, zero initial state (as scipy's sosfilt). */
    fun sosfilt(x: DoubleArray): DoubleArray {
        val y = x.copyOf()
        for (sec in SOS) {
            val b0 = sec[0]
            val b1 = sec[1]
            val b2 = sec[2]
            val a1 = sec[4]
            val a2 = sec[5]
            var z1 = 0.0
            var z2 = 0.0
            for (i in y.indices) {
                val xi = y[i]
                val yi = b0 * xi + z1
                z1 = b1 * xi - a1 * yi + z2
                z2 = b2 * xi - a2 * yi
                y[i] = yi
            }
        }
        return y
    }

    /** Steps 3 and 4 on a resampled trace: band-passed pulse, NaN where missing. */
    fun pulseTrace(rgb: Array<DoubleArray>, algo: Algo): DoubleArray {
        val missing = BooleanArray(rgb.size) { i -> rgb[i].any { it.isNaN() } }
        val out = DoubleArray(rgb.size) { Double.NaN }
        for ((a, b) in runs(missing)) {
            if (b - a < POS_LEN) continue
            val raw = if (algo == Algo.POS) pos(rgb, a, b) else chrom(rgb, a, b)
            sosfilt(raw).copyInto(out, a)
        }
        return out
    }

    // ------------------------------------------------------------------ the whole chain

    /** One window: heart rate, SNR, the regions used and their weights. */
    data class WindowResult(
        val bpm: Double?,
        val snrDb: Double?,
        val regions: List<String>,
        val weights: List<Double>,
        val halved: Boolean,
    )

    data class Estimate(val tEndMs: Long, val result: WindowResult)

    /** Colour means per region over one recording; `tNs` sorted capture times on the hub clock. */
    fun run(tNs: LongArray, means: List<Pair<String, Array<DoubleArray>>>, algo: Algo): List<Estimate> {
        if (tNs.size < 2) return emptyList()
        val tS = DoubleArray(tNs.size) { (tNs[it] - tNs[0]) / 1e9 }
        val nGrid = (tS[tS.size - 1] * FS).toInt() + 1
        val grid = DoubleArray(nGrid) { it / FS }
        val pulses = means.map { (_, rgb) -> pulseTrace(resample(tS, rgb, grid), algo) }
        val spectra = Spectra()
        val out = ArrayList<Estimate>()
        var end = WIN
        while (end <= nGrid) {
            val window = means.indices.map { means[it].first to pulses[it].copyOfRange(end - WIN, end) }
            out.add(Estimate(tEndMs(tNs[0], grid[end - 1]), spectra.estimate(window)))
            end += STEP
        }
        return out
    }

    /** End time of a window, ms on the hub clock: t0 + round(grid * 1e9), floor-divided to ms. */
    fun tEndMs(t0Ns: Long, gridS: Double): Long = Math.floorDiv(t0Ns + Math.round(gridS * 1e9), 1_000_000L)
}

enum class Algo(val label: String) {
    POS("pos"),
    CHROM("chrom"),
    ;

    companion object {
        fun parse(s: String): Algo? = entries.firstOrNull { it.label == s }
    }
}

/** Radix-2 complex FFT of a fixed power-of-two length (decimation in time, in place). */
class Fft(val n: Int) {
    private val cosT = DoubleArray(n / 2) { cos(2.0 * PI * it / n) }
    private val sinT = DoubleArray(n / 2) { -sin(2.0 * PI * it / n) }
    private val rev = IntArray(n)

    init {
        require(n >= 2 && n and (n - 1) == 0) { "length must be a power of two" }
        val bits = Integer.numberOfTrailingZeros(n)
        for (i in 0 until n) rev[i] = Integer.reverse(i) ushr (32 - bits)
    }

    /** Forward transform e^(-2 pi i k j / n) of (re, im), in place. */
    fun transform(re: DoubleArray, im: DoubleArray) {
        for (i in 0 until n) {
            val j = rev[i]
            if (j > i) {
                val tr = re[i]
                re[i] = re[j]
                re[j] = tr
                val ti = im[i]
                im[i] = im[j]
                im[j] = ti
            }
        }
        var size = 2
        while (size <= n) {
            val half = size / 2
            val stride = n / size
            var start = 0
            while (start < n) {
                for (k in 0 until half) {
                    val wr = cosT[k * stride]
                    val wi = sinT[k * stride]
                    val i = start + k
                    val j = i + half
                    val xr = re[j] * wr - im[j] * wi
                    val xi = re[j] * wi + im[j] * wr
                    re[j] = re[i] - xr
                    im[j] = im[i] - xi
                    re[i] += xr
                    im[i] += xi
                }
                start += size
            }
            size *= 2
        }
    }
}

/** Steps 6 to 9 of docs/SIGNAL.md: Welch and periodogram spectra, SNR, peak, fusion. */
class Spectra {
    private val fft = Fft(Signal.NFFT)
    private val hannSeg = Signal.hann(Signal.SEG)
    private val hannWin = Signal.hann(Signal.WIN)
    val freqs = DoubleArray(Signal.NFFT / 2 + 1) { it * Signal.FS / Signal.NFFT }
    private val inBand = BooleanArray(freqs.size) { freqs[it] >= Signal.LOW && freqs[it] <= Signal.HIGH }
    private val re = DoubleArray(Signal.NFFT)
    private val im = DoubleArray(Signal.NFFT)

    /** |rfft((x - mean(x)) * win, NFFT)|^2 */
    private fun power(x: DoubleArray, from: Int, len: Int, win: DoubleArray): DoubleArray {
        var m = 0.0
        for (i in 0 until len) m += x[from + i]
        m /= len
        re.fill(0.0)
        im.fill(0.0)
        for (i in 0 until len) re[i] = (x[from + i] - m) * win[i]
        fft.transform(re, im)
        return DoubleArray(Signal.NFFT / 2 + 1) { re[it] * re[it] + im[it] * im[it] }
    }

    fun welch(p: DoubleArray): DoubleArray {
        val acc = DoubleArray(Signal.NFFT / 2 + 1)
        var count = 0
        var s = 0
        while (s <= p.size - Signal.SEG) {
            val pw = power(p, s, Signal.SEG, hannSeg)
            for (k in acc.indices) acc[k] += pw[k]
            count++
            s += Signal.STEP
        }
        for (k in acc.indices) acc[k] /= count
        return acc
    }

    fun periodogram(p: DoubleArray): DoubleArray = power(p, 0, p.size, hannWin)

    fun snrDb(power: DoubleArray, f0: Double): Double {
        var signal = 0.0
        var noise = 0.0
        for ((k, f) in freqs.withIndex()) {
            if (!inBand[k]) continue
            if (abs(f - f0) <= Signal.SNR_HALF_WIDTH || abs(f - 2.0 * f0) <= Signal.SNR_HALF_WIDTH) {
                signal += power[k]
            } else {
                noise += power[k]
            }
        }
        return 10.0 * log10(max(signal, 1e-30) / max(noise, 1e-30))
    }

    /** Index of the strongest bin in the band (first one on ties, as numpy's argmax). */
    fun peak(power: DoubleArray): Int {
        var best = -1
        for (k in inBand.indices) {
            if (inBand[k] && (best < 0 || power[k] > power[best])) best = k
        }
        check(best >= 0) { "band has bins" }
        return best
    }

    /** (bpm, snr, halved) of one fused pulse. */
    fun heartRate(p: DoubleArray): Triple<Double, Double, Boolean> {
        val power = welch(p)
        val best = peak(power)
        val target = freqs[best] / 2.0
        var half = 0
        for (k in freqs.indices) if (abs(freqs[k] - target) < abs(freqs[half] - target)) half = k
        val halved = inBand[half] && half > 0 && half < power.size - 1 &&
            power[half] >= Signal.HALF_SHARE * power[best] &&
            power[half] >= power[half - 1] && power[half] >= power[half + 1]
        val f0 = freqs[if (halved) half else best]
        return Triple(60.0 * f0, snrDb(periodogram(p), f0), halved)
    }

    private fun std(x: DoubleArray): Double {
        var m = 0.0
        for (v in x) m += v
        m /= x.size
        var s = 0.0
        for (v in x) s += (v - m) * (v - m)
        val sd = sqrt(s / x.size)
        return if (sd > 0.0) sd else 1e-12
    }

    /** The fused pulse of the last window [estimate] computed (450 samples at 30 Hz), or null. */
    @Volatile var lastFused: DoubleArray? = null
        private set

    /** Steps 6 to 9 on one window: (region name, 450 band-passed samples with NaN for missing). */
    fun estimate(pulses: List<Pair<String, DoubleArray>>): Signal.WindowResult {
        val usable = pulses.filter { (_, p) -> p.none { it.isNaN() } }.map { (n, p) ->
            val s = std(p)
            n to DoubleArray(p.size) { p[it] / s }
        }
        if (usable.isEmpty()) return Signal.WindowResult(null, null, emptyList(), emptyList(), false)
        val total = DoubleArray(Signal.NFFT / 2 + 1)
        for ((_, p) in usable) {
            val w = welch(p)
            for (k in total.indices) total[k] += w[k]
        }
        val fc = freqs[peak(total)]
        val w = usable.map { (_, p) -> 10.0.pow(snrDb(periodogram(p), fc) / 10.0) }.toDoubleArray()
        val sum = w.sum()
        for (i in w.indices) w[i] /= sum
        val fused = DoubleArray(Signal.WIN)
        for ((i, u) in usable.withIndex()) {
            val p = u.second
            for (k in fused.indices) fused[k] += w[i] * p[k]
        }
        val (bpm, snr, halved) = heartRate(fused)
        lastFused = fused
        return Signal.WindowResult(bpm, snr, usable.map { it.first }, w.toList(), halved)
    }
}

/**
 * The incremental version (hub/src/live.rs): frames kept in capture order, a window is computed
 * only once DELAY more grid samples exist, so it equals the batch result. Not thread safe.
 */
class LiveChain(val names: List<String>, var algo: Algo = Algo.POS) {
    private val t = ArrayList<Long>()
    private val means = names.map { ArrayList<DoubleArray>() }
    private var nextEnd = Signal.WIN
    private val spectra = Spectra()
    private var faceSince: Long? = null
    private var lastFace: Long? = null

    val frames: Int get() = t.size

    val spanS: Double get() = if (t.isEmpty()) 0.0 else (t.last() - t.first()) / 1e9

    /** Start again from nothing (a session started, or the algorithm changed). */
    fun reset(newAlgo: Algo = algo) {
        t.clear()
        means.forEach { it.clear() }
        nextEnd = Signal.WIN
        faceSince = null
        lastFace = null
        algo = newAlgo
    }

    /** Adds one frame's region means (null without a face; a null region is missing), kept in capture order. */
    fun push(tNs: Long, regionMeans: List<DoubleArray?>?) {
        var at = t.size
        while (at > 0 && t[at - 1] > tNs) at--
        t.add(at, tNs)
        for ((k, col) in means.withIndex()) {
            col.add(at, regionMeans?.getOrNull(k) ?: doubleArrayOf(Double.NaN, Double.NaN, Double.NaN))
        }
        if (regionMeans != null && regionMeans.any { it != null }) {
            val gap = lastFace?.let { (tNs - it) / 1e9 > Signal.MAX_GAP_S } ?: true
            if (gap) faceSince = tNs
            lastFace = lastFace?.let { max(it, tNs) } ?: tNs
        }
    }

    /** Share of a window (plus the wait) covered by the current run of face frames, 0 to 1. */
    fun progress(): Double {
        val since = faceSince ?: return 0.0
        val last = lastFace ?: return 0.0
        val now = t.last()
        if ((now - last) / 1e9 > Signal.MAX_GAP_S) return 0.0
        return min((last - since) / 1e9 / ((Signal.WIN + DELAY) / Signal.FS), 1.0)
    }

    private fun nGrid(): Int = if (t.size < 2) 0 else ((t.last() - t.first()) / 1e9 * Signal.FS).toInt() + 1

    /** Windows that have become final since the last call, as `Signal.run` would give them. */
    fun due(): List<Signal.Estimate> {
        val nGrid = nGrid()
        if (nextEnd + DELAY > nGrid) return emptyList()
        val t0 = t[0]
        val tS = DoubleArray(t.size) { (t[it] - t0) / 1e9 }
        val grid = DoubleArray(nGrid) { it / Signal.FS }
        val pulses = means.map { col -> Signal.pulseTrace(Signal.resample(tS, col.toTypedArray(), grid), algo) }
        val out = ArrayList<Signal.Estimate>()
        while (nextEnd + DELAY <= nGrid) {
            val end = nextEnd
            val window = names.indices.map { names[it] to pulses[it].copyOfRange(end - Signal.WIN, end) }
            out.add(Signal.Estimate(Signal.tEndMs(t0, grid[end - 1]), spectra.estimate(window)))
            nextEnd += Signal.STEP
        }
        return out
    }

    /** The fused pulse of the newest window, 30 Hz, or null before the first one. */
    val lastFused: DoubleArray? get() = spectra.lastFused

    /** For a comparison with the batch chain: the buffer as it is. */
    fun buffer(): Pair<LongArray, List<Pair<String, Array<DoubleArray>>>> =
        t.toLongArray() to names.indices.map { names[it] to means[it].toTypedArray() }

    companion object {
        /** Grid samples a window must wait for before it is final: POS_LEN + MAX_GAP_S * FS + 1. */
        const val DELAY = Signal.POS_LEN + 15 + 1

        /** Without a session, the buffer restarts after this long, so the work per second stays small. */
        const val KIOSK_MAX_S = 300.0
    }
}
