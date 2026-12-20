package rppg.checkin

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Matrix
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.CaptureResult
import android.hardware.camera2.TotalCaptureResult
import android.os.SystemClock
import android.util.Log
import android.util.Range
import android.util.Size
import androidx.camera.camera2.interop.Camera2CameraControl
import androidx.camera.camera2.interop.Camera2CameraInfo
import androidx.camera.camera2.interop.Camera2Interop
import androidx.camera.camera2.interop.CaptureRequestOptions
import androidx.camera.camera2.interop.ExperimentalCamera2Interop
import androidx.camera.core.Camera
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.core.resolutionselector.AspectRatioStrategy
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleOwner
import java.time.Instant
import java.util.concurrent.ExecutorService
import java.util.concurrent.atomic.AtomicBoolean

/** One camera frame, upright and not mirrored, with its capture time on the phone wall clock. */
class CameraFrame(val bitmap: Bitmap, val t0WallNs: Long, val sensorNs: Long, val locked: Boolean)

/**
 * CameraX at a fixed size and frame rate. Exposure and white balance run automatically for a
 * warm-up, then are locked (Camera2 AE and AWB lock) so the phone stops changing brightness
 * and colour gain between frames. The lock state is read back from every capture result.
 */
@OptIn(ExperimentalCamera2Interop::class)
class CameraController(
    private val context: Context,
    private val owner: LifecycleOwner,
    private val previewView: PreviewView,
    private val analysisExecutor: ExecutorService,
    private val onFrame: (CameraFrame) -> Unit,
    /** Called on the main thread whenever the wanted lock state changes. */
    private val onLockChange: (Boolean) -> Unit = {},
    /** Called on the main thread whenever CameraX reports a new torch (flash LED) state. */
    private val onTorchChange: (Boolean) -> Unit = {},
) {
    private val mainHandler = android.os.Handler(android.os.Looper.getMainLooper())
    private val autoLock = Runnable {
        autoLockPending = false
        setLock(true)
    }
    private val relock = Runnable {
        relockPending = false
        setLock(true)
    }
    private var autoLockPending = false
    private var relockPending = false

    /** True while the QR scan screen holds exposure and white balance free (see [holdUnlocked]). */
    private var held = false
    private var lockBeforeHold = false
    private var torchSource: androidx.lifecycle.LiveData<Int>? = null
    private val torchObserver = androidx.lifecycle.Observer<Int> { state ->
        val on = state == androidx.camera.core.TorchState.ON
        torchOnFlag = on
        onTorchChange(on)
    }

    /** The real torch state as CameraX reports it (false after every bind). */
    @Volatile private var torchOnFlag = false
    val torchOn: Boolean get() = torchOnFlag
    var camera: Camera? = null
        private set
    var useFront = false
    var size = Size(640, 480)
    private var preview: Preview? = null
    private var analysis: ImageAnalysis? = null

    /** Surface.ROTATION_* of the screen; both use cases follow it so frames stay upright as the screen shows them. */
    @Volatile var targetRotation = RotationMath.targetRotation(previewView.display?.rotation ?: 0)
        private set
    private var fps = 30
    var lockWanted = false
        private set
    private val locked = AtomicBoolean(false)

    @Volatile var exposureNs: Long = 0
        private set

    @Volatile var iso: Int = 0
        private set

    /** True when the sensor stamps frames on elapsedRealtime (the case this conversion assumes). */
    var realtimeStamps = true
        private set

    val isLocked: Boolean get() = locked.get()

    private val captureCallback = object : CameraCaptureSession.CaptureCallback() {
        override fun onCaptureCompleted(s: CameraCaptureSession, r: CaptureRequest, result: TotalCaptureResult) {
            val ae = result.get(CaptureResult.CONTROL_AE_STATE)
            val awb = result.get(CaptureResult.CONTROL_AWB_STATE)
            locked.set(ae == CaptureResult.CONTROL_AE_STATE_LOCKED && awb == CaptureResult.CONTROL_AWB_STATE_LOCKED)
            exposureNs = result.get(CaptureResult.SENSOR_EXPOSURE_TIME) ?: 0
            iso = result.get(CaptureResult.SENSOR_SENSITIVITY) ?: 0
        }
    }

    fun start() {
        val future = ProcessCameraProvider.getInstance(context)
        future.addListener({ bind(future.get()) }, ContextCompat.getMainExecutor(context))
    }

    @SuppressLint("RestrictedApi")
    private fun bind(provider: ProcessCameraProvider) {
        provider.unbindAll()
        val selector = ResolutionSelector.Builder()
            .setAspectRatioStrategy(AspectRatioStrategy.RATIO_4_3_FALLBACK_AUTO_STRATEGY)
            .setResolutionStrategy(ResolutionStrategy(size, ResolutionStrategy.FALLBACK_RULE_CLOSEST_LOWER_THEN_HIGHER))
            .build()
        val previewBuilder = Preview.Builder().setResolutionSelector(selector)
        Camera2Interop.Extender(previewBuilder)
            .setCaptureRequestOption(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, Range(fps, fps))
            .setSessionCaptureCallback(captureCallback)
        previewBuilder.setTargetRotation(targetRotation)
        val preview = previewBuilder.build().also { it.surfaceProvider = previewView.surfaceProvider }
        this.preview = preview

        val analysisBuilder = ImageAnalysis.Builder()
            .setResolutionSelector(selector)
            .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
            .setOutputImageFormat(ImageAnalysis.OUTPUT_IMAGE_FORMAT_RGBA_8888)
        Camera2Interop.Extender(analysisBuilder)
            .setCaptureRequestOption(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, Range(fps, fps))
        analysisBuilder.setTargetRotation(targetRotation)
        val analysis = analysisBuilder.build()
        this.analysis = analysis
        analysis.setAnalyzer(analysisExecutor, ::analyze)

        val cameraSelector = if (useFront) CameraSelector.DEFAULT_FRONT_CAMERA else CameraSelector.DEFAULT_BACK_CAMERA
        val cam = provider.bindToLifecycle(owner, cameraSelector, preview, analysis)
        camera = cam
        // A new binding starts with the torch off; follow the new camera's torch state.
        mainHandler.removeCallbacks(relock)
        torchSource?.removeObserver(torchObserver)
        torchOnFlag = false
        onTorchChange(false)
        torchSource = cam.cameraInfo.torchState.also { it.observeForever(torchObserver) }
        val source = Camera2CameraInfo.from(cam.cameraInfo)
            .getCameraCharacteristic(CameraCharacteristics.SENSOR_INFO_TIMESTAMP_SOURCE)
        realtimeStamps = source == CameraCharacteristics.SENSOR_INFO_TIMESTAMP_SOURCE_REALTIME
        Log.i(TAG, "camera bound: front=$useFront size=$size fps=$fps realtime stamps=$realtimeStamps")
        // Exposure and white balance settle for 2 s after the camera starts, then lock.
        mainHandler.removeCallbacks(autoLock)
        applyLock(false) // a new binding starts unlocked, also while the scan screen holds it
        if (!held) {
            autoLockPending = true
            mainHandler.postDelayed(autoLock, AUTO_LOCK_MS)
        }
    }

    /**
     * The screen turned: tell both use cases (main thread). The camera keeps running; from the
     * next frame on `rotationDegrees` yields an image that is upright for the new orientation.
     */
    fun setTargetRotation(surfaceRotation: Int) {
        val r = RotationMath.targetRotation(surfaceRotation)
        targetRotation = r
        preview?.targetRotation = r
        analysis?.targetRotation = r
    }

    /** Lock (true) or release (false) exposure and white balance at their current values. */
    fun setLock(lock: Boolean) {
        if (held) {
            // The scan screen has the exposure free; remember what to do when it leaves.
            lockBeforeHold = lock
            return
        }
        applyLock(lock)
    }

    private fun applyLock(lock: Boolean) {
        mainHandler.removeCallbacks(relock)
        relockPending = false
        if (!lock) {
            mainHandler.removeCallbacks(autoLock)
            autoLockPending = false
        }
        lockWanted = lock
        applyOptions()
        onLockChange(lock)
    }

    /**
     * Release exposure and white balance and keep them released (the automatic lock after a start
     * or a torch change is suppressed) so auto exposure and autofocus can follow a bright screen.
     * `holdUnlocked(false)` locks again if it was locked, or was about to be, before. Main thread.
     */
    fun holdUnlocked(hold: Boolean) {
        if (hold == held) return
        if (hold) {
            lockBeforeHold = lockWanted || autoLockPending || relockPending
            held = true
            applyLock(false)
        } else {
            held = false
            if (lockBeforeHold) applyLock(true)
        }
    }

    /** True if the active camera has a flash LED. */
    val hasFlash: Boolean get() = camera?.cameraInfo?.hasFlashUnit() == true

    /**
     * Switch the torch (main thread); false if the active camera has no flash. When exposure is
     * locked it is released now and locked again 1 s after the light changes, so the new
     * brightness is not clipped.
     */
    fun setTorch(on: Boolean): Boolean {
        val cam = camera ?: return false
        if (!cam.cameraInfo.hasFlashUnit()) return false
        cam.cameraControl.enableTorch(on)
        if (lockWanted) {
            setLock(false)
            relockPending = true
            mainHandler.postDelayed(relock, RELOCK_MS)
        }
        return true
    }

    fun setFrameRate(newFps: Int) {
        fps = newFps
        applyOptions()
    }

    fun rebind(front: Boolean = useFront, newSize: Size = size) {
        useFront = front
        size = newSize
        val future = ProcessCameraProvider.getInstance(context)
        future.addListener({ bind(future.get()) }, ContextCompat.getMainExecutor(context))
    }

    private fun applyOptions() {
        val cam = camera ?: return
        Camera2CameraControl.from(cam.cameraControl).setCaptureRequestOptions(
            CaptureRequestOptions.Builder()
            .setCaptureRequestOption(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, Range(fps, fps))
            .setCaptureRequestOption(CaptureRequest.CONTROL_AE_LOCK, lockWanted)
            .setCaptureRequestOption(CaptureRequest.CONTROL_AWB_LOCK, lockWanted)
            .setCaptureRequestOption(CaptureRequest.CONTROL_VIDEO_STABILIZATION_MODE, CaptureRequest.CONTROL_VIDEO_STABILIZATION_MODE_OFF)
            .build(),
        )
    }

    private fun analyze(image: ImageProxy) {
        try {
            val sensorNs = image.imageInfo.timestamp
            // wall time = wall clock now - (time since boot now - frame stamp), read together
            val bootNow = SystemClock.elapsedRealtimeNanos()
            val now = Instant.now()
            val wallNow = now.epochSecond * 1_000_000_000L + now.nano
            val t0 = wallNow - (bootNow - sensorNs)
            val raw = image.toBitmap()
            val rotation = image.imageInfo.rotationDegrees
            val upright = if (rotation == 0) {
                raw
            } else {
                Bitmap.createBitmap(raw, 0, 0, raw.width, raw.height, Matrix().apply { postRotate(rotation.toFloat()) }, false)
            }
            onFrame(CameraFrame(upright, t0, sensorNs, locked.get()))
        } catch (e: Exception) {
            Log.e(TAG, "frame failed", e)
        } finally {
            image.close()
        }
    }

    companion object {
        const val TAG = "rppg.camera"
        const val AUTO_LOCK_MS = 2000L
        const val RELOCK_MS = 1000L
    }
}
