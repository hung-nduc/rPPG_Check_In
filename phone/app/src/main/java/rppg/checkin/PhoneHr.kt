package rppg.checkin

import android.graphics.Bitmap
import android.os.Debug
import org.json.JSONObject
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlin.math.roundToLong

/**
 * Phone-only heart rate (proposed, PROTOCOL.md `rppg/phone/hr`): the phone averages the three
 * skin regions on every frame, runs the signal chain of docs/SIGNAL.md (LiveChain) and publishes
 * its own estimate once a second. All work is on one background thread, so the camera loop only
 * hands over the frame.
 */
class PhoneHr(
    private val names: List<String>,
    private val packer: FramePacker,
    private val publish: (JSONObject) -> Unit,
    /** Now on the hub clock, ms. */
    private val hubNowMs: () -> Long,
) {
    private val exec = ScheduledThreadPoolExecutor(1) { Thread(it, "phone-hr").apply { isDaemon = true } }
    private val chain = LiveChain(names)
    val dropped = AtomicInteger(0)

    /** The last message published, for the status line. */
    @Volatile var last: JSONObject? = null
        private set

    /** The last 10 s of the fused pulse at 15 Hz (150 values) from the newest window, or null. */
    @Volatile var wave: DoubleArray? = null
        private set

    @Volatile private var algo = Algo.POS

    // Touched on the worker thread only.
    private var inSession = false
    private var lastEmitNs = System.nanoTime()
    private var lastFrameNs = 0L
    private var cpuNs = 0L
    private var meansNs = 0L
    private var meansN = 0
    private var level = 1
    private var emitted = 0

    init {
        exec.scheduleWithFixedDelay({ runCatching { tick() } }, 1, 1, TimeUnit.SECONDS)
    }

    fun setAlgo(name: String) {
        val a = Algo.parse(name) ?: return
        if (a == algo) return
        algo = a
        exec.execute { chain.reset(a) }
    }

    /** `rppg/ctrl/session`: a start restarts the chain, as the hub does. */
    fun onSession(cmd: String?) {
        exec.execute {
            when (cmd) {
                "start" -> {
                    chain.reset(algo)
                    inSession = true
                }
                "stop" -> inSession = false
            }
        }
    }

    /** Camera thread: hand over one frame (points null = no face). `tHubNs` is capture time plus clock offset. */
    fun submit(bitmap: Bitmap, points: List<Pair<Int, Int>>?, tHubNs: Long, level: Int) {
        if (exec.queue.size > MAX_QUEUE) {
            dropped.incrementAndGet()
            return
        }
        exec.execute { runCatching { process(bitmap, points, tHubNs, level) } }
    }

    private fun process(bitmap: Bitmap, points: List<Pair<Int, Int>>?, tHubNs: Long, lvl: Int) {
        val cpu0 = Debug.threadCpuTimeNanos()
        level = lvl
        lastFrameNs = System.nanoTime()
        if (chain.algo != algo) chain.reset(algo)
        if (!inSession && chain.spanS > LiveChain.KIOSK_MAX_S) chain.reset(algo)
        val m0 = System.nanoTime()
        val means: List<DoubleArray?>? = points?.let {
            val pixels = IntArray(bitmap.width * bitmap.height)
            bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
            Regions.regionMeans(pixels, bitmap.width, bitmap.height, packer.outlines(it)).map { m ->
                if (m[3] > 0f) doubleArrayOf(m[0].toDouble(), m[1].toDouble(), m[2].toDouble()) else null
            }
        }
        meansNs += System.nanoTime() - m0
        meansN++
        chain.push(tHubNs, means)
        val due = chain.due()
        cpuNs += Debug.threadCpuTimeNanos() - cpu0
        if (due.isNotEmpty()) {
            val cpu = cpuNs / 1e6
            val meansMs = meansNs / 1e6 / max1(meansN)
            cpuNs = 0
            meansNs = 0
            meansN = 0
            lastEmitNs = System.nanoTime()
            chain.lastFused?.let { f ->
                val from = maxOf(0, f.size - 300)
                wave = DoubleArray((f.size - from) / 2) { f[from + 2 * it] }
            }
            for ((i, e) in due.withIndex()) {
                emitted++
                send(finalPayload(e, if (i == 0) cpu else 0.0, meansMs))
            }
        }
    }

    private fun max1(n: Int) = if (n < 1) 1 else n

    /** Every second: a "waiting" message if nothing was sent, and the idle restart outside a session. */
    private fun tick() {
        val now = System.nanoTime()
        val cpu0 = Debug.threadCpuTimeNanos()
        if (now - lastEmitNs >= 1_000_000_000L) {
            lastEmitNs = now
            send(waitingPayload())
        }
        if (!inSession && chain.frames > 0 && now - lastFrameNs >= 1_000_000_000L) chain.reset(algo)
        cpuNs += Debug.threadCpuTimeNanos() - cpu0
    }

    private fun r(v: Double, digits: Int): Double {
        val f = Math.pow(10.0, digits.toDouble())
        return (v * f).roundToLong() / f
    }

    private fun finalPayload(e: Signal.Estimate, cpuMs: Double, meansMs: Double): JSONObject {
        val res = e.result
        val weights = JSONObject()
        res.regions.zip(res.weights).forEach { (n, w) -> weights.put(n, r(w, 2)) }
        return JSONObject()
            .put("t", e.tEndMs)
            .put("bpm", res.bpm?.let { r(it, 1) } ?: JSONObject.NULL)
            .put("quality", Signal.quality(res.snrDb))
            .put("snr_db", res.snrDb?.let { r(it, 2) } ?: JSONObject.NULL)
            .put("win_s", Signal.WIN / Signal.FS)
            .put("level", level)
            .put("algo", chain.algo.label)
            .put("progress", if (res.bpm != null) 1.0 else r(chain.progress(), 2))
            .put("regions", weights)
            .put("cpu_ms", r(cpuMs, 2))
            .put("means_ms", r(meansMs, 2))
    }

    private fun waitingPayload(): JSONObject = JSONObject()
        .put("t", hubNowMs())
        .put("bpm", JSONObject.NULL)
        .put("quality", "weak")
        .put("snr_db", JSONObject.NULL)
        .put("win_s", Signal.WIN / Signal.FS)
        .put("level", level)
        .put("algo", chain.algo.label)
        .put("progress", r(if (chain.frames > 0) chain.progress() else 0.0, 2))

    private fun send(j: JSONObject) {
        last = j
        publish(j)
    }

    fun close() {
        exec.shutdownNow()
    }

    companion object {
        /** About half a second of frames; beyond it frames are dropped here (the hub still gets them). */
        const val MAX_QUEUE = 15
    }
}
