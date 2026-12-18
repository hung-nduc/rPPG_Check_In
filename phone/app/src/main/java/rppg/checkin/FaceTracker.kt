package rppg.checkin

import android.content.Context
import android.graphics.Bitmap
import com.google.mediapipe.framework.image.BitmapImageBuilder
import com.google.mediapipe.tasks.core.BaseOptions
import com.google.mediapipe.tasks.core.Delegate
import com.google.mediapipe.tasks.vision.core.RunningMode
import com.google.mediapipe.tasks.vision.facelandmarker.FaceLandmarker
import kotlin.math.roundToInt

/** "Face points for this frame": the region outline points in pixels, or null with no face. */
interface FaceTracker : AutoCloseable {
    val name: String

    fun points(frame: Bitmap, timestampMs: Long): List<Pair<Int, Int>>?

    /** Forget any tracked face (the frame's shape changed, e.g. the screen turned); the next frame detects afresh. */
    fun reset() {}
}

/**
 * MediaPipe Face Landmarker (478 points) in video mode, on the GPU or the CPU. It runs on the
 * camera's analysis thread; CameraX keeps only the latest frame, so a slow frame drops the ones
 * behind it instead of building a queue.
 */
class MediaPipeFaceTracker(context: Context, gpu: Boolean, private val ids: List<Int>) : FaceTracker {
    override val name = if (gpu) "gpu" else "cpu"
    private var lastMs = -1L
    private val landmarker: FaceLandmarker = FaceLandmarker.createFromOptions(
        context,
        FaceLandmarker.FaceLandmarkerOptions.builder()
            .setBaseOptions(
                BaseOptions.builder()
                    .setModelAssetPath("face_landmarker.task")
                    .setDelegate(if (gpu) Delegate.GPU else Delegate.CPU)
                    .build(),
            )
            .setRunningMode(RunningMode.VIDEO)
            .setNumFaces(1)
            .build(),
    )

    override fun points(frame: Bitmap, timestampMs: Long): List<Pair<Int, Int>>? {
        val ms = maxOf(lastMs + 1, timestampMs) // video mode needs strictly increasing times
        lastMs = ms
        val result = landmarker.detectForVideo(BitmapImageBuilder(frame).build(), ms)
        val face = result.faceLandmarks().firstOrNull() ?: return null
        val w = frame.width
        val h = frame.height
        return ids.map { i ->
            val p = face[i]
            Pair((p.x() * w).roundToInt().coerceIn(0, w - 1), (p.y() * h).roundToInt().coerceIn(0, h - 1))
        }
    }

    override fun close() = landmarker.close()
}

object Trackers {
    /**
     * `gpu`/`cpu`: MediaPipe Tasks (the main path). `npu`: the Qualcomm models on the Hexagon NPU
     * through the QNN delegate (`npu-w8a8`: the 8-bit variant). `qnn-gpu`/`qnn-cpu`: the same
     * Qualcomm models on the LiteRT GPU delegate or XNNPACK, for a like-for-like comparison.
     */
    fun create(context: Context, detector: String, ids: List<Int>): FaceTracker = when (detector) {
        "cpu" -> MediaPipeFaceTracker(context, false, ids)
        "npu" -> QnnFaceTracker(context, QnnBackend.NPU, "float", ids)
        "npu-w8a8" -> QnnFaceTracker(context, QnnBackend.NPU, "w8a8", ids)
        "qnn-gpu" -> QnnFaceTracker(context, QnnBackend.GPU, "float", ids)
        "qnn-cpu" -> QnnFaceTracker(context, QnnBackend.CPU, "float", ids)
        else -> MediaPipeFaceTracker(context, true, ids)
    }
}
