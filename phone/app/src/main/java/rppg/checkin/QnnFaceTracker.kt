package rppg.checkin

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Matrix
import android.graphics.Paint
import android.util.Log
import com.qualcomm.qti.QnnDelegate
import org.tensorflow.lite.DataType
import org.tensorflow.lite.Delegate
import org.tensorflow.lite.Interpreter
import org.tensorflow.lite.gpu.GpuDelegate
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.roundToInt

/** Where a Qualcomm model runs: LiteRT on the CPU (XNNPACK), the LiteRT GPU delegate, or the Hexagon NPU (QNN HTP). */
enum class QnnBackend(val label: String) { CPU("cpu"), GPU("gpu"), NPU("npu") }

/** One TFLite model on one backend, with direct buffers for every input and output tensor. */
class TfliteModel(context: Context, assetPath: String, val backend: QnnBackend, htpFp16: Boolean) : AutoCloseable {
    private val delegate: Delegate?
    private val interpreter: Interpreter
    private val inputs: Array<ByteBuffer>
    private val outputs: List<ByteBuffer>
    val inputType: DataType
    val inputShape: IntArray
    val outputShapes: List<IntArray>
    val outputInfo: String
    private val outputTypes: List<DataType>
    private val outputScale: FloatArray
    private val outputZero: IntArray

    init {
        val bytes = context.assets.open(assetPath).use { it.readBytes() }
        val model = ByteBuffer.allocateDirect(bytes.size).order(ByteOrder.nativeOrder()).put(bytes).rewind() as ByteBuffer
        val options = Interpreter.Options()
        delegate = when (backend) {
            QnnBackend.CPU -> {
                options.setNumThreads(4)
                null
            }
            QnnBackend.GPU -> GpuDelegate().also { options.addDelegate(it) }
            QnnBackend.NPU -> {
                val o = QnnDelegate.Options()
                o.setBackendType(QnnDelegate.Options.BackendType.HTP_BACKEND)
                o.setSkelLibraryDir(context.applicationInfo.nativeLibraryDir)
                o.setHtpPrecision(
                    if (htpFp16) QnnDelegate.Options.HtpPrecision.HTP_PRECISION_FP16 else QnnDelegate.Options.HtpPrecision.HTP_PRECISION_QUANTIZED,
                )
                o.setHtpPerformanceMode(QnnDelegate.Options.HtpPerformanceMode.HTP_PERFORMANCE_SUSTAINED_HIGH_PERFORMANCE)
                // The compiled graph is cached, so only the first start of a model pays for compiling it.
                val cache = File(context.filesDir, "qnn-cache").apply { mkdirs() }
                o.setCacheDir(cache.absolutePath)
                o.setModelToken(assetPath.replace('/', '_').removeSuffix(".tflite"))
                QnnDelegate(o).also { options.addDelegate(it) }
            }
        }
        interpreter = Interpreter(model, options)
        val inTensor = interpreter.getInputTensor(0)
        inputType = inTensor.dataType()
        inputShape = inTensor.shape()
        inputs = arrayOf(ByteBuffer.allocateDirect(inTensor.numBytes()).order(ByteOrder.nativeOrder()))
        val n = interpreter.outputTensorCount
        outputs = List(n) { ByteBuffer.allocateDirect(interpreter.getOutputTensor(it).numBytes()).order(ByteOrder.nativeOrder()) }
        outputShapes = List(n) { interpreter.getOutputTensor(it).shape() }
        outputTypes = List(n) { interpreter.getOutputTensor(it).dataType() }
        outputScale = FloatArray(n) { interpreter.getOutputTensor(it).quantizationParams().scale }
        outputZero = IntArray(n) { interpreter.getOutputTensor(it).quantizationParams().zeroPoint }
        outputInfo = (0 until n).joinToString(" ") { "${outputTypes[it]}(s=${outputScale[it]},zp=${outputZero[it]})" }
    }

    val input: ByteBuffer get() = inputs[0]

    /** Milliseconds the interpreter itself took on the last [run] (no pre- or post-processing). */
    var lastRunMs = 0.0
        private set

    /** Runs the model on [input] and returns every output as floats (dequantised if the model is quantised). */
    fun run(): List<FloatArray> {
        inputs[0].rewind()
        outputs.forEach { it.rewind() }
        val t0 = System.nanoTime()
        interpreter.runForMultipleInputsOutputs(inputs, outputs.indices.associateWith { outputs[it] as Any })
        lastRunMs = (System.nanoTime() - t0) / 1e6
        return outputs.indices.map { i ->
            val b = outputs[i].also { it.rewind() }
            when (outputTypes[i]) {
                DataType.FLOAT32 -> FloatArray(b.capacity() / 4).also { b.asFloatBuffer().get(it) }
                DataType.UINT8 -> FloatArray(b.capacity()) { ((b.get(it).toInt() and 0xFF) - outputZero[i]) * outputScale[i] }
                DataType.INT8 -> FloatArray(b.capacity()) { (b.get(it).toInt() - outputZero[i]) * outputScale[i] }
                else -> error("output type ${outputTypes[i]}")
            }
        }
    }

    override fun close() {
        interpreter.close()
        (delegate as? AutoCloseable)?.close()
    }
}

/** Result of one landmark pass: 468 points in frame pixels (x, y pairs) and the model's face score. */
class LandmarkResult(val xy: FloatArray, val score: Float)

/**
 * Face landmarks from Qualcomm AI Hub's MediaPipe face models (BlazeFace detector, 468-point
 * landmark model) on LiteRT. Works like MediaPipe's own graph: the detector runs only when no
 * face is being tracked; the landmark model then runs on a rotated crop whose position comes
 * from the previous frame's landmarks, and a low landmark score sends the next frame back to
 * the detector. Returns the same region points as [MediaPipeFaceTracker].
 */
class QnnFaceTracker(
    context: Context,
    val backend: QnnBackend,
    val precision: String,
    private val ids: List<Int>,
) : FaceTracker {
    override val name = "qnn-${backend.label}" + if (precision == "w8a8") "-w8a8" else ""
    private val detector: TfliteModel
    private val landmarker: TfliteModel
    private val anchors = FaceMath.anchors()
    private val quantised: Boolean
    private val detectorBitmap = Bitmap.createBitmap(FaceMath.DETECTOR_SIZE, FaceMath.DETECTOR_SIZE, Bitmap.Config.ARGB_8888)
    private val landmarkBitmap = Bitmap.createBitmap(FaceMath.LANDMARK_SIZE, FaceMath.LANDMARK_SIZE, Bitmap.Config.ARGB_8888)
    private val paint = Paint(Paint.FILTER_BITMAP_FLAG)
    private val pixels = IntArray(FaceMath.DETECTOR_SIZE * FaceMath.DETECTOR_SIZE)
    private val byteStage = ByteArray(FaceMath.DETECTOR_SIZE * FaceMath.DETECTOR_SIZE * 3)
    private val floatStage = FloatArray(FaceMath.DETECTOR_SIZE * FaceMath.DETECTOR_SIZE * 3)
    private var tracked: Roi? = null

    /** Milliseconds of the last detector and landmark runs (0 when that model did not run), for the benchmark. */
    var lastDetectMs = 0.0
        private set
    var lastLandmarkMs = 0.0
        private set

    /** The interpreter's own share of those times, and the best detector score and landmark score seen last. */
    val lastDetectInferMs get() = detector.lastRunMs
    val lastLandmarkInferMs get() = landmarker.lastRunMs
    var lastMaxScore = 0f
        private set
    var lastLandmarkScore = 0f
        private set

    init {
        val dir = "qnn/$precision"
        val fp16 = precision == "float"
        detector = TfliteModel(context, "$dir/face_detector.tflite", backend, fp16)
        try {
            landmarker = TfliteModel(context, "$dir/face_landmark_detector.tflite", backend, fp16)
        } catch (e: Throwable) {
            detector.close()
            throw e
        }
        quantised = detector.inputType != DataType.FLOAT32
        Log.i(
            "rppg.qnn",
            "$name: detector in ${detector.inputShape.toList()} ${detector.inputType} out ${detector.outputShapes.map { it.toList() }}; " +
                "landmark in ${landmarker.inputShape.toList()} out ${landmarker.outputShapes.map { it.toList() }}; " +
                "quantisation detector ${detector.outputInfo} landmark ${landmarker.outputInfo}",
        )
    }

    /** Frame -> RGB tensor of the model's input: the frame drawn through [m] into [bmp], then converted. */
    private fun fill(model: TfliteModel, frame: Bitmap, m: Matrix, bmp: Bitmap) {
        val canvas = Canvas(bmp)
        canvas.drawColor(Color.BLACK)
        canvas.drawBitmap(frame, m, paint)
        val n = bmp.width * bmp.height
        bmp.getPixels(pixels, 0, bmp.width, 0, 0, bmp.width, bmp.height)
        val buf = model.input.also { it.rewind() }
        if (quantised) {
            val bytes = byteStage
            for (i in 0 until n) {
                val p = pixels[i]
                bytes[3 * i] = (p shr 16).toByte()
                bytes[3 * i + 1] = (p shr 8).toByte()
                bytes[3 * i + 2] = p.toByte()
            }
            buf.put(bytes, 0, n * 3)
        } else {
            val floats = floatStage
            val k = 1f / 255f
            for (i in 0 until n) {
                val p = pixels[i]
                floats[3 * i] = ((p shr 16) and 0xFF) * k
                floats[3 * i + 1] = ((p shr 8) and 0xFF) * k
                floats[3 * i + 2] = (p and 0xFF) * k
            }
            buf.asFloatBuffer().put(floats, 0, n * 3)
        }
    }

    /** Best face in the frame, or null. Takes the detector's time into [lastDetectMs]. */
    fun detect(frame: Bitmap): Roi? {
        val t0 = System.nanoTime()
        val box = FaceMath.Letterbox(frame.width, frame.height)
        val m = Matrix().apply {
            setScale(box.scale, box.scale)
            postTranslate(box.padX, box.padY)
        }
        fill(detector, frame, m, detectorBitmap)
        val out = detector.run()
        // Outputs: boxes (512 x 16), boxes (384 x 16), scores (512), scores (384); found by shape.
        fun find(n: Int, width: Int) = out[detector.outputShapes.indexOfFirst { it[1] == n && it[2] == width }]
        val scores = listOf(find(512, 1), find(384, 1))
        val boxes = listOf(find(512, 16), find(384, 16))
        val found = ArrayList<Detection>()
        lastMaxScore = 0f
        var a = 0
        for (g in 0..1) {
            for (i in scores[g].indices) {
                val s = FaceMath.asProbability(scores[g][i])
                if (s > lastMaxScore) lastMaxScore = s
                if (s >= MIN_DETECTION_SCORE) found += FaceMath.decode(boxes[g], i * 16, anchors[a], s)
                a++
            }
        }
        val best = FaceMath.weightedNms(found).firstOrNull()
        lastDetectMs = (System.nanoTime() - t0) / 1e6
        return best?.let { FaceMath.roiFromDetection(it, box) }
    }

    /** Landmark model on [roi]; frame-pixel points with the face score, whatever the score is. Time in [lastLandmarkMs]. */
    fun landmarks(frame: Bitmap, roi: Roi): LandmarkResult {
        val t0 = System.nanoTime()
        val k = FaceMath.frameToCrop(roi, FaceMath.LANDMARK_SIZE)
        val m = Matrix().apply { setValues(floatArrayOf(k[0], k[1], k[2], k[3], k[4], k[5], 0f, 0f, 1f)) }
        fill(landmarker, frame, m, landmarkBitmap)
        val out = landmarker.run()
        val ptsIdx = landmarker.outputShapes.indexOfFirst { it.size == 3 }
        val raw = out[ptsIdx]
        val score = FaceMath.asProbability(out[1 - ptsIdx][0])
        lastLandmarkScore = score
        val xy = FaceMath.landmarksToFrame(
            raw,
            468,
            roi,
            FaceMath.LANDMARK_SIZE,
            FaceMath.looksNormalised(raw, 468),
        )
        lastLandmarkMs = (System.nanoTime() - t0) / 1e6
        return LandmarkResult(xy, score)
    }

    /**
     * Benchmark step without tracking: the detector every frame, the landmark model on its crop
     * or, when it finds nothing, on a fixed centre crop so that its time is still measured.
     * The points are returned only for a real detection with a good landmark score.
     */
    fun benchPoints(frame: Bitmap): List<Pair<Int, Int>>? {
        val roi = detect(frame)
        val r = landmarks(frame, roi ?: FaceMath.centreRoi(frame.width, frame.height))
        return if (roi != null && r.score >= MIN_LANDMARK_SCORE) regionPoints(r.xy, frame) else null
    }

    private fun regionPoints(xy: FloatArray, frame: Bitmap) = ids.map { i ->
        Pair(xy[2 * i].roundToInt().coerceIn(0, frame.width - 1), xy[2 * i + 1].roundToInt().coerceIn(0, frame.height - 1))
    }

    override fun points(frame: Bitmap, timestampMs: Long): List<Pair<Int, Int>>? {
        lastDetectMs = 0.0
        lastLandmarkMs = 0.0
        var roi = tracked
        var result: LandmarkResult? = null
        if (roi != null) {
            result = landmarks(frame, roi)
            if (result.score < MIN_LANDMARK_SCORE) result = null
        }
        if (result == null) {
            roi = detect(frame)
            result = roi?.let { landmarks(frame, it) }?.takeIf { it.score >= MIN_LANDMARK_SCORE }
        }
        if (result == null) {
            tracked = null
            return null
        }
        tracked = FaceMath.roiFromLandmarks(result.xy)
        return regionPoints(result.xy, frame)
    }

    override fun reset() {
        tracked = null
    }

    override fun close() {
        detector.close()
        landmarker.close()
    }

    companion object {
        const val MIN_DETECTION_SCORE = 0.65f
        const val MIN_LANDMARK_SCORE = 0.5f
    }
}
