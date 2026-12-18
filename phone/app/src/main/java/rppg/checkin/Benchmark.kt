package rppg.checkin

import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.Bitmap
import android.os.BatteryManager
import android.util.Log
import java.io.File
import org.json.JSONArray
import kotlin.math.hypot

/** Mean and percentiles of a list of timings. */
object Stats {
    fun mean(v: List<Double>) = if (v.isEmpty()) Double.NaN else v.sum() / v.size

    /** Nearest-rank percentile, p in 0..100. */
    fun percentile(v: List<Double>, p: Double): Double {
        if (v.isEmpty()) return Double.NaN
        val s = v.sorted()
        val rank = Math.ceil(p / 100.0 * s.size).toInt().coerceIn(1, s.size)
        return s[rank - 1]
    }
}

/**
 * The NPU test benchmark (docs/SETUP.md "NPU test"): every detector backend on the same frames,
 * timed per frame after a warm-up, with the battery current sampled every 100 ms and the
 * distance of its region points from MediaPipe-GPU's. Started with
 * `adb shell am start -n rppg.checkin/.MainActivity --es bench 1`; logs to logcat (rppg.bench)
 * and writes bench.csv into the app's external files directory.
 */
class Benchmark(
    private val context: Context,
    private val ids: List<Int>,
    private val frames: List<Bitmap>,
    private val iterations: Int = 300,
    private val warmup: Int = 30,
    /** Called after the idle measurement and after each backend: (steps done, steps in all). */
    private val onProgress: (Int, Int) -> Unit = { _, _ -> },
) {
    private class Config(val backend: String, val model: String, val make: () -> FaceTracker)

    private val configs = listOf(
        Config("mediapipe-gpu", "face_landmarker.task (float16)") { MediaPipeFaceTracker(context, true, ids) },
        Config("mediapipe-cpu", "face_landmarker.task (float16)") { MediaPipeFaceTracker(context, false, ids) },
        Config("qnn-cpu", "qai-hub mediapipe_face v0.69.0 float") { QnnFaceTracker(context, QnnBackend.CPU, "float", ids) },
        Config("qnn-gpu", "qai-hub mediapipe_face v0.69.0 float") { QnnFaceTracker(context, QnnBackend.GPU, "float", ids) },
        Config("qnn-npu", "qai-hub mediapipe_face v0.69.0 float") { QnnFaceTracker(context, QnnBackend.NPU, "float", ids) },
        Config("qnn-cpu", "qai-hub mediapipe_face v0.69.0 w8a8") { QnnFaceTracker(context, QnnBackend.CPU, "w8a8", ids) },
        Config("qnn-gpu", "qai-hub mediapipe_face v0.69.0 w8a8") { QnnFaceTracker(context, QnnBackend.GPU, "w8a8", ids) },
        Config("qnn-npu", "qai-hub mediapipe_face v0.69.0 w8a8") { QnnFaceTracker(context, QnnBackend.NPU, "w8a8", ids) },
    )

    private val battery by lazy { context.getSystemService(Context.BATTERY_SERVICE) as BatteryManager }
    private val rows = ArrayList<String>()

    /** The rows as JSON objects with the CSV's column names (filled while running, sent on rppg/phone/bench). */
    val jsonRows = JSONArray()
    private var reference: Array<List<Pair<Int, Int>>?> = arrayOfNulls(frames.size)

    private fun tempC(): Double {
        val i = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        return (i?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 0) ?: 0) / 10.0
    }

    /** Samples BATTERY_PROPERTY_CURRENT_NOW (microamps) every 100 ms until stopped; mean in mA. */
    private inner class CurrentSampler : Thread("bench-current") {
        @Volatile private var running = true
        private val samples = ArrayList<Double>()

        override fun run() {
            while (running) {
                samples += battery.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_NOW) / 1000.0
                try {
                    sleep(100)
                } catch (_: InterruptedException) {
                    return
                }
            }
        }

        fun stopAndMean(): Double {
            running = false
            join()
            return Stats.mean(samples)
        }
    }

    private fun addRow(line: String) {
        val full = "$line,${DeviceInfo.device},${DeviceInfo.soc}"
        rows += full
        jsonRows.put(BenchCsv.toJson(HEADER.split(","), full))
    }

    private fun f(x: Double) = if (x.isNaN()) "" else "%.3f".format(x)

    fun run(): File {
        val log = { s: String -> Log.i(TAG, s) }
        log("benchmark start: ${frames.size} frame(s) ${frames[0].width}x${frames[0].height}, $warmup warm-up + $iterations timed per backend")
        rows += HEADER
        idle()
        onProgress(1, configs.size + 1)
        configs.forEachIndexed { k, c ->
            Thread.sleep(3000) // let the SoC settle between runs
            measure(c)
            onProgress(k + 2, configs.size + 1)
        }
        val dir = context.getExternalFilesDir(null) ?: context.filesDir
        val file = File(dir, "bench.csv")
        file.writeText(rows.joinToString("\n") + "\n")
        log("benchmark done: $file")
        rows.forEach { log("CSV $it") }
        return file
    }

    private fun idle() {
        val s = CurrentSampler().also { it.start() }
        Thread.sleep(8000)
        val ma = s.stopAndMean()
        Log.i(TAG, "idle (nothing running, camera on): mean current ${f(ma)} mA")
        addRow("idle,,,,,,,,,,,,,${f(ma)},,,,${tempC()},,,,,,,nothing running; camera preview on")
    }

    private fun measure(c: Config) {
        val name = "${c.backend} / ${c.model}"
        val initStart = System.nanoTime()
        val tracker = try {
            c.make()
        } catch (e: Throwable) {
            Log.e(TAG, "$name: failed to start", e)
            addRow("${c.backend},\"${c.model}\",,,,,,,,,,,,,,,,,,,,,,,\"FAILED ${e.javaClass.simpleName}: ${e.message?.take(160)?.replace('"', '\'')?.replace('\n', ' ')}\"")
            return
        }
        try {
            val qnn = tracker as? QnnFaceTracker
            var ts = 0L
            fun step(i: Int): List<Pair<Int, Int>>? {
                val frame = frames[i % frames.size]
                return if (qnn != null) qnn.benchPoints(frame) else tracker.points(frame, (ts++) * 33)
            }
            // The first call includes the NPU graph being prepared (or loaded from the cache).
            step(0)
            val initMs = (System.nanoTime() - initStart) / 1e6
            for (i in 0 until warmup) step(i)

            val det = ArrayList<Double>()
            val lmk = ArrayList<Double>()
            val total = ArrayList<Double>()
            val detInfer = ArrayList<Double>()
            val lmkInfer = ArrayList<Double>()
            val detScore = ArrayList<Double>()
            val lmkScore = ArrayList<Double>()
            val dists = ArrayList<Double>()
            var faces = 0
            val sampler = CurrentSampler().also { it.start() }
            for (i in 0 until iterations) {
                val t0 = System.nanoTime()
                val pts = step(i)
                total += (System.nanoTime() - t0) / 1e6
                if (qnn != null) {
                    det += qnn.lastDetectMs
                    lmk += qnn.lastLandmarkMs
                    detInfer += qnn.lastDetectInferMs
                    lmkInfer += qnn.lastLandmarkInferMs
                    detScore += qnn.lastMaxScore.toDouble()
                    lmkScore += qnn.lastLandmarkScore.toDouble()
                }
                if (pts != null) faces++
                if (c.backend == "mediapipe-gpu") reference[i % frames.size] = pts
                val ref = reference[i % frames.size]
                if (pts != null && ref != null && c.backend != "mediapipe-gpu") {
                    dists += pts.indices.map { hypot((pts[it].first - ref[it].first).toDouble(), (pts[it].second - ref[it].second).toDouble()) }.average()
                }
            }
            val ma = sampler.stopAndMean()
            val note = if (qnn == null) "mediapipe: whole pipeline only; with no face it runs the face detector only" else "landmark model also runs on a centre crop when no face is found"
            val dist = if (c.backend == "mediapipe-gpu") "" else f(Stats.mean(dists))
            addRow("${c.backend},\"${c.model}\",${f(initMs)},$iterations," +
                "${f(Stats.mean(det))},${f(Stats.percentile(det, 50.0))},${f(Stats.percentile(det, 95.0))}," +
                "${f(Stats.mean(lmk))},${f(Stats.percentile(lmk, 50.0))},${f(Stats.percentile(lmk, 95.0))}," +
                "${f(Stats.mean(total))},${f(Stats.percentile(total, 50.0))},${f(Stats.percentile(total, 95.0))}," +
                "${f(ma)},$faces,$dist,${dists.size},${tempC()}," +
                "${f(Stats.mean(detInfer))},${f(Stats.percentile(detInfer, 50.0))},${f(Stats.mean(lmkInfer))},${f(Stats.percentile(lmkInfer, 50.0))}," +
                "${f(Stats.mean(detScore))},${f(Stats.mean(lmkScore))},\"$note\"")
            Log.i(TAG, "$name: ${rows.last()}")
        } catch (e: Throwable) {
            Log.e(TAG, "$name: failed while running", e)
            addRow("${c.backend},\"${c.model}\",,,,,,,,,,,,,,,,,,,,,,,\"FAILED while running ${e.javaClass.simpleName}: ${e.message?.take(160)?.replace('"', '\'')?.replace('\n', ' ')}\"")
        } finally {
            tracker.close()
        }
    }

    companion object {
        const val TAG = "rppg.bench"
        const val HEADER = "backend,model,init_ms,frames,detector_mean_ms,detector_p50_ms,detector_p95_ms,landmark_mean_ms,landmark_p50_ms," +
            "landmark_p95_ms,total_mean_ms,total_p50_ms,total_p95_ms,current_mean_ma,face_frames,mean_dist_px_vs_mediapipe_gpu,dist_frames,temp_c_end," +
            "detector_infer_mean_ms,detector_infer_p50_ms,landmark_infer_mean_ms,landmark_infer_p50_ms,detector_max_score_mean,landmark_score_mean,note,device,soc"
    }
}
