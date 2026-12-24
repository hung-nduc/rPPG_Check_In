package rppg.checkin

import android.Manifest
import android.app.AlertDialog
import android.app.Dialog
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.hardware.display.DisplayManager
import android.os.BatteryManager
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.util.Log
import android.util.Size
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.WindowManager
import android.widget.ArrayAdapter
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.Spinner
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.view.PreviewView
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import org.json.JSONArray
import org.json.JSONObject
import rppg.checkin.ui.AppFrame
import rppg.checkin.ui.CameraScreen
import rppg.checkin.ui.CameraStatus
import rppg.checkin.ui.DetectorChoice
import rppg.checkin.ui.HeartModel
import rppg.checkin.ui.HeartScreen
import rppg.checkin.ui.HubCardState
import rppg.checkin.ui.NavBar
import rppg.checkin.ui.PinAttempt
import rppg.checkin.ui.PinHost
import rppg.checkin.ui.PinPad
import rppg.checkin.ui.PinPadState
import rppg.checkin.ui.Screen
import rppg.checkin.ui.ScanActions
import rppg.checkin.ui.ScanScreen
import rppg.checkin.ui.SetupActions
import rppg.checkin.ui.SetupScreen
import java.util.concurrent.Executors

/**
 * The coordinator. The UI is in ui/: three screens (Camera, Heart rate, Setup) behind a bottom
 * navigation bar (a rail in landscape), with one camera view that keeps running on every screen.
 * Each camera frame: face points, pack at the current level, send.
 */
class MainActivity : ComponentActivity() {
    private val analysis = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    private lateinit var regions: List<Region>
    private lateinit var packer: FramePacker
    private lateinit var camera: CameraController
    private lateinit var regionOverlay: RegionOverlay
    private lateinit var previewView: PreviewView
    private lateinit var scanScreen: ScanScreen
    private lateinit var stage: FrameLayout
    private lateinit var frame: AppFrame
    private lateinit var cameraScreen: CameraScreen
    private lateinit var heartScreen: HeartScreen
    private lateinit var setupScreen: SetupScreen
    private val hostField get() = setupScreen.hostEdit
    private val passwordField get() = setupScreen.passwordEdit

    /** The hub's last rppg/hub/hr (for the comparison on the Heart rate screen) and when it came (monotonic ms). */
    @Volatile private var hubHr: JSONObject? = null

    @Volatile private var hubHrAtMs = 0L
    private var lastHeartJson: JSONObject? = null
    private var prevProgress = 0.0

    /** The long status text for the Setup screen's developer card, and its device line. */
    private var detailText = ""
    private var infoText = ""
    private var lastHealth = ""
    private var screenNow = Screen.CAMERA

    /** PROTOCOL.md section 12: off, auto (hub lost) or forced. */
    private val standaloneState = StandaloneState(monoMs())

    @Volatile private var standaloneMode = "off"

    /** Idle mode (IdleState): about 2 frames a second and a dim screen while nobody is there. */
    private val idleState = IdleState(monoMs()) { main.post { applyIdle() } }

    /** What the screen and the log last showed of it; main thread. */
    private var idleShown = false

    // Touched on the analysis thread only, except where marked @Volatile.
    private var tracker: FaceTracker? = null
    private var seq = 0L
    private var lastKeptSensorNs = 0L

    @Volatile private var settings = Settings()

    /** The screen orientation setting; changed on the main thread only. */
    @Volatile private var screenRotation = ScreenRotation.DEFAULT

    /** Keeps the camera's target rotation in step with the display (rotation by the sensor or by the setting). */
    private val displayListener = object : DisplayManager.DisplayListener {
        override fun onDisplayAdded(displayId: Int) {}

        override fun onDisplayRemoved(displayId: Int) {}

        override fun onDisplayChanged(displayId: Int) {
            if (::camera.isInitialized) camera.setTargetRotation(currentDisplayRotation())
        }
    }

    /** The paired hub (PROTOCOL.md section 15), or null: then the plain development links are used. */
    @Volatile private var pairing: HubPairing? = null

    /** The settings lock (PROTOCOL.md section 15.7) and what it needs: the PIN hash and the wrong-PIN counters. */
    private val settingsLock = SettingsLock()
    private var lockedNow = false
    @Volatile private var techPin: TechPin? = null
    private var pinLockout = PinLockout()
    private var pinDialog: Dialog? = null

    /** How long neither link has been connected (hub lost); counted from the app start. Updated in refreshUi. */
    private val hubLost = HubLostTracker(System.nanoTime() / 1_000_000)

    /** Hubs found by mDNS, newest list from [HubDiscovery]. */
    @Volatile private var foundHubs: List<FoundHub> = emptyList()
    private lateinit var discovery: HubDiscovery

    /** The scan screen is open: camera frames are searched for the kiosk's pairing QR code and go nowhere else. */
    @Volatile private var scanning = false
    private var lastScanMs = 0L
    @Volatile private var scanState: ScanState = ScanState.Looking()
    private var scanSavedTorch = false
    private var scanSavedFront = false

    /** The last pairing message (scan hint, error, result), shown first in the status line. */
    @Volatile private var pairNote = ""

    @Volatile private var frameLink: FrameLink? = null

    @Volatile private var control: ControlLink? = null

    /** Phone-only heart rate (settings.phoneHr); created and closed in applyConfig. */
    @Volatile private var phoneHr: PhoneHr? = null

    @Volatile private var detectMs = 0.0

    @Volatile private var frameW = 0

    @Volatile private var frameH = 0

    @Volatile private var faceFound = false

    // NPU test benchmark (Benchmark.kt): 0 off, 1 collecting frames, 2 running.
    @Volatile private var benchState = 0
    private val benchFrames = ArrayList<Bitmap>()
    private var benchSkip = 0

    @Volatile private var benchNote = ""
    private var benchTarget = BENCH_FRAMES
    private var framesThisSecond = 0
    private var fps = 0
    private var linkState = "not connected"
    private var mqttState = "not connected"
    private var lastSentBytes = 0L

    /** This build's card (BuildInfo.kt): sent to the hub and shown on the Setup screen. */
    private val buildInfo by lazy { BuildInfo.load(assets) }

    private val prefs by lazy { getSharedPreferences("rppg", Context.MODE_PRIVATE) }

    private val askCamera = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) camera.start() else { pairNote = "Camera permission refused"; refreshUi() }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        regions = Regions.parse(assets.open("regions.json").bufferedReader().readText())
        packer = FramePacker(regions)

        val preview = PreviewView(this).apply {
            scaleType = PreviewView.ScaleType.FIT_CENTER
            implementationMode = PreviewView.ImplementationMode.COMPATIBLE
        }
        previewView = preview
        regionOverlay = RegionOverlay(this)
        stage = FrameLayout(this).apply {
            addView(preview, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            addView(regionOverlay, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        }
        pairing = HubPairing.fromJson(prefs.getString(HubPairing.PREF_KEY, null))
        techPin = TechPin.parse(prefs.getString(PREF_PIN, null))
        pinLockout = PinLockout(prefs.getInt(PREF_PIN_FAILURES, 0), prefs.getLong(PREF_PIN_BLOCKED_UNTIL, 0L))
        discovery = HubDiscovery(this) { list ->
            foundHubs = list
            main.post {
                useFoundAddress()
                refreshUi()
            }
        }
        cameraScreen = CameraScreen(this)
        scanScreen = ScanScreen(this, scanActions)
        heartScreen = HeartScreen(this) { frame.positionStage() }
        setupScreen = SetupScreen(this, setupActions)
        cameraScreen.lockButton.onHoldComplete = { onLockHoldComplete() }
        val nav = NavBar(this) { showScreen(it) }
        frame = AppFrame(this, stage, cameraScreen, heartScreen, setupScreen, nav, scanScreen)
        // Edge to edge on new Android: keep the content clear of the system bars and the camera cut-out.
        ViewCompat.setOnApplyWindowInsetsListener(frame) { v, insets ->
            val i = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
            v.setPadding(i.left, i.top, i.right, i.bottom)
            WindowInsetsCompat.CONSUMED
        }
        setContentView(frame)
        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    when {
                        lockedNow -> Unit // locked: Back does nothing, the kiosk stays on the Camera screen
                        scanning -> stopScan()
                        screenNow != Screen.CAMERA -> showScreen(Screen.CAMERA)
                        else -> {
                            isEnabled = false
                            onBackPressedDispatcher.onBackPressed()
                            isEnabled = true
                        }
                    }
                }
            },
        )
        infoText = deviceLine(null, 0.0)

        camera = CameraController(
            this, this, preview, analysis, ::onFrame,
            onLockChange = { refreshUi() },
            onTorchChange = { refreshUi() },
        )
        // `--es detector npu` on the adb start command picks the detector until the hub's config replaces it.
        // The last choice of the GPU/NPU button comes from the preferences; the intent extra beats it.
        prefs.getString("detector", null)?.takeIf { it in DETECTORS }?.let { settings = settings.copy(detector = it) }
        intent.getStringExtra("detector")?.takeIf { it in DETECTORS }?.let { settings = settings.copy(detector = it) }
        analysis.execute { tracker = createTracker(settings.detector) }
        // Saved choice first, then the adb extra; requestedOrientation turns the screen without recreating the activity (configChanges).
        ScreenRotation.parse(prefs.getString("rotation", null))?.let { screenRotation = it }
        applyRotationExtra(intent)
        setRotation(screenRotation, "start-up", save = false)
        (getSystemService(Context.DISPLAY_SERVICE) as DisplayManager).registerDisplayListener(displayListener, main)
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            camera.start()
        } else {
            askCamera.launch(Manifest.permission.CAMERA)
        }
        val hubExtra = applyHubExtra(intent)
        if (hubExtra || prefs.getBoolean("autoconnect", false)) connectLinks()
        refreshUi()
        main.post(everySecond)
        startBenchmark(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (applyHubExtra(intent)) connectLinks()
        if (applyRotationExtra(intent)) setRotation(screenRotation, "adb")
        startBenchmark(intent)
    }

    /** `--es rotation portrait` on the adb start command; true if it was valid (the choice is then in [screenRotation]). */
    private fun applyRotationExtra(intent: Intent): Boolean {
        if (!intent.hasExtra("rotation")) return false
        val r = ScreenRotation.parse(intent.getStringExtra("rotation"))
        if (r == null) {
            Log.w(TAG, "ignored invalid rotation extra '${intent.getStringExtra("rotation")}'")
            return false
        }
        screenRotation = r
        return true
    }

    @Suppress("DEPRECATION")
    private fun currentDisplayRotation(): Int = windowManager.defaultDisplay.rotation

    /** Main thread: apply, show and (unless it is the start-up replay) remember the orientation setting. */
    private fun setRotation(next: ScreenRotation, by: String, save: Boolean = true) {
        screenRotation = next
        if (save) prefs.edit().putString("rotation", next.value).apply()
        requestedOrientation = next.orientation
        if (save) control?.log("info", "phone rotation set to ${next.value} by $by")
        if (::camera.isInitialized) camera.setTargetRotation(currentDisplayRotation())
        if (::setupScreen.isInitialized) refreshUi()
    }

    /** `--es hub 192.168.1.10` on the adb start command sets the hub address (host or IPv4); true if it was valid and used. */
    private fun applyHubExtra(intent: Intent): Boolean {
        if (!intent.hasExtra("hub")) return false
        val hub = HubAddress.validate(intent.getStringExtra("hub"))
        if (hub == null) {
            Log.w(TAG, "ignored invalid hub extra '${intent.getStringExtra("hub")}'")
            return false
        }
        hostField.setText(hub)
        return true
    }

    private fun monoMs() = System.nanoTime() / 1_000_000

    /** A touch or a key: stay awake. */
    override fun onUserInteraction() {
        super.onUserInteraction()
        idleState.wake(monoMs())
    }

    /** Main thread: tells idle mode what blocks it now and lets it start when its time has come. */
    private fun checkIdle() {
        val blocked = screenNow != Screen.CAMERA || scanning || benchState != 0 || standaloneMode == "forced"
        idleState.setBlocked(blocked, monoMs())
        idleState.update(monoMs())
    }

    /** Main thread: dims or restores the screen after a change of idle mode. */
    private fun applyIdle() {
        val idle = idleState.idle
        if (idle == idleShown) return
        idleShown = idle
        window.attributes = window.attributes.apply {
            screenBrightness = if (idle) IDLE_BRIGHTNESS else WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
        }
        val msg = if (idle) "phone idle: about 2 frames a second, screen dimmed" else "phone awake"
        Log.i(TAG, msg)
        control?.log("info", msg)
        refreshUi()
    }

    /** The `standalone` command: force standalone mode on or off (the Heart rate screen forces it separately, see StandaloneState). */
    private fun setForcedStandalone(on: Boolean) {
        standaloneState.forced = on
        updateStandalone()
    }

    /** Recomputes the mode; creates or closes the on-phone chain and refreshes the screen. Any thread. */
    private fun updateStandalone() {
        val link = frameLink
        standaloneState.observe(monoMs(), link?.connected ?: false, link?.lastPongMs ?: 0L)
        val mode = standaloneState.mode(monoMs())
        standaloneMode = mode
        ensurePhoneHr()
        main.post { refreshUi() }
    }

    /** The on-phone chain runs when `phone_hr` is on or the phone is standalone. */
    @Synchronized
    private fun ensurePhoneHr() {
        val want = settings.phoneHr || standaloneMode != "off"
        if (want && phoneHr == null) {
            phoneHr = PhoneHr(
                regions.map { it.name },
                packer,
                { j -> control?.publish("rppg/phone/hr", j) },
                { System.currentTimeMillis() + (frameLink?.clock?.best()?.first ?: 0L) / 1_000_000 },
            ).also { it.setAlgo(settings.algo) }
        } else if (!want) {
            phoneHr?.close()
            phoneHr = null
        }
    }

    /** The Heart rate screen from the phone chain's last message and the hub's number. */
    private fun showHeart() {
        val j = phoneHr?.last
        val bpm = if (j == null || j.isNull("bpm")) null else j.getDouble("bpm")
        val progress = j?.optDouble("progress", 0.0) ?: 0.0
        val view = HeartModel.build(
            hasEstimate = j != null,
            isFinal = j?.has("cpu_ms") == true,
            bpm = bpm,
            quality = j?.optString("quality"),
            progress = progress,
            prevProgress = prevProgress,
            snrDb = if (j == null || j.isNull("snr_db")) null else j.getDouble("snr_db"),
            algo = j?.optString("algo"),
            winS = j?.optDouble("win_s"),
            face = faceFound,
            locked = camera.isLocked,
        )
        if (j !== lastHeartJson) {
            lastHeartJson = j
            prevProgress = progress
        }
        heartScreen.show(view)
        heartScreen.showWave(if (bpm != null && view.tone != rppg.checkin.ui.HeartTone.WEAK) phoneHr?.wave else null)
        val h = hubHr
        val (value, caption) = HeartModel.hub(
            control?.connected == true,
            if (h == null || h.isNull("bpm")) null else h.getDouble("bpm"),
            h?.optString("quality"),
            monoMs() - hubHrAtMs,
        )
        heartScreen.showHub(value, caption)
    }

    private fun showScreen(want: Screen) {
        val s = if (lockedNow) Screen.CAMERA else want // locked: only the Camera screen
        if (scanning) {
            stopScan(to = s)
            return
        }
        screenNow = s
        frame.showScreen(s)
        // The Heart rate screen forces standalone while it is open (StandaloneState.screenOpen).
        standaloneState.screenOpen = s == Screen.HEART
        updateStandalone()
        refreshUi()
    }

    private fun cameraStatus(): CameraStatus {
        val p = pairing
        val link = frameLink
        return CameraStatus(
            paired = p != null,
            hubName = p?.let { it.name.ifEmpty { it.hubId } } ?: "",
            host = hostField.text.toString().trim().ifEmpty { HubAddress.DEFAULT },
            outdated = link?.outdated == true,
            frameConnected = link?.connected == true,
            hubFound = p != null && foundHubs.any { it.id == p.hubId },
            rttMs = link?.clock?.best()?.let { it.second / 1e6 },
            fps = fps,
            face = faceFound,
            locked = camera.isLocked,
            detector = settings.detector,
            detectMs = detectMs,
            torchOn = camera.torchOn,
            level = settings.level,
            standalone = standaloneMode,
            idle = idleState.idle,
        )
    }

    /**
     * Main thread: follows the settings lock. Locked while paired unless unlocked by the hub or the
     * PIN; going to locked takes the app back to the Camera screen, which also ends the Heart rate
     * screen's forced standalone mode.
     */
    private fun applyLock() {
        settingsLock.paired = pairing != null
        val locked = settingsLock.locked(System.currentTimeMillis())
        if (locked == lockedNow) return
        lockedNow = locked
        Log.i(TAG, if (locked) "settings locked" else "settings unlocked")
        control?.log("info", if (locked) "phone settings locked" else "phone settings unlocked")
        if (locked) {
            if (scanning) stopScan(to = Screen.CAMERA)
            showScreen(Screen.CAMERA)
        } else {
            pinDialog?.dismiss()
        }
        frame.setLocked(locked)
        cameraScreen.showLock(locked)
    }

    /** Main thread: brings every screen up to date. Cheap enough to call on any change and once a second. */
    private fun refreshUi() {
        if (!::camera.isInitialized || !::setupScreen.isInitialized) return
        hubLost.update(monoMs(), frameLink?.connected == true, control?.connected == true)
        applyLock()
        checkIdle()
        setupScreen.showLock(pairing != null && !lockedNow, settingsLock.unlockedUntil(System.currentTimeMillis())?.let { it - System.currentTimeMillis() })
        val p = pairing
        val link = frameLink
        val tooOld = if (link?.outdated == true) getString(R.string.app_too_old) else ""
        cameraScreen.show(cameraStatus())
        if (scanning) scanScreen.showTorch(camera.torchOn, camera.hasFlash)
        cameraScreen.showNotice(listOf(tooOld, pairNote, benchNote).filter { it.isNotEmpty() }.joinToString("\n"))
        setupScreen.showHub(
            HubCardState(p, prefs.getLong("paired_at", 0L), link?.connected == true, control?.connected == true, foundHubs, tooOld.ifEmpty { pairNote }),
        )
        val choice = DetectorChoice.parse(settings.detector)
        val ms = if (detectMs > 0) ", ${"%.1f".format(detectMs)} ms a frame" else ""
        setupScreen.showCamera(camera.useFront, screenRotation, camera.torchOn, camera.lockWanted, camera.hasFlash)
        setupScreen.showDetector(settings.detector, "Now: ${choice.processor.label}, ${choice.model.label}$ms")
        setupScreen.showDeveloper(
            p?.address, prefs.getString("host", HubAddress.DEFAULT) ?: HubAddress.DEFAULT, prefs.getString("mqtt_password", "") ?: "",
            (if (benchNote.isNotEmpty()) "$benchNote\n" else "") + detailText, infoText,
        )
        if (screenNow == Screen.HEART) showHeart()
        frame.positionStage()
    }

    private val setupActions = object : SetupActions {
        override fun scanQr() = startScan()

        override fun enterCode() = showCodeDialog()

        override fun unpair() {
            // One tap must not drop a pairing: ask first.
            val name = pairing?.name ?: "this hub"
            AlertDialog.Builder(this@MainActivity)
                .setTitle("Unpair from $name?")
                .setMessage("The phone stops sending to this hub. To use it again you scan the kiosk's pairing QR again.")
                .setNegativeButton("Keep paired", null)
                .setPositiveButton("Unpair") { _, _ -> this@MainActivity.unpair() }
                .show()
        }

        override fun setFront(front: Boolean) {
            camera.rebind(front = front)
            refreshUi()
        }

        override fun setRotation(r: ScreenRotation) = this@MainActivity.setRotation(r, "the screen")

        override fun setFlash(on: Boolean) {
            if (!setTorch(on, "the screen")) pairNote = "This camera has no flash"
            refreshUi()
        }

        override fun setLock(on: Boolean) = camera.setLock(on)

        override fun setDetector(choice: DetectorChoice) = this@MainActivity.setDetector(choice.detector, "the screen")

        override fun connect() = connectLinks()

        override fun benchmark() {
            if (!startBenchmark(null, BENCH_FRAMES)) benchNote = benchNote.ifEmpty { "benchmark already running" }
            refreshUi()
        }

        override fun lockNow() {
            settingsLock.lockNow()
            refreshUi()
        }

        override fun copyHealth() {
            val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            cm.setPrimaryClip(ClipData.newPlainText("health", lastHealth.ifEmpty { "{}" }))
            pairNote = "Health JSON copied"
            refreshUi()
        }
    }

    private fun deviceLine(level: Int?, tempC: Double): String {
        val bat = if (level != null && level >= 0) " · battery $level %, ${"%.1f".format(tempC)} °C" else ""
        return "${buildInfo.line()}\n${DeviceInfo.device} · Android ${DeviceInfo.sdk}$bat"
    }

    /**
     * `--es bench 1` starts the benchmark on live camera frames; `--es image <path>` uses that
     * picture (readable by the app, e.g. in its external files directory) instead of the camera.
     */
    private fun startBenchmark(intent: Intent) {
        if (!intent.hasExtra("bench")) return
        startBenchmark(intent.getStringExtra("image"), BENCH_FRAMES)
    }

    /** Returns false when a benchmark is already running or the picture cannot be read. */
    private fun startBenchmark(path: String?, frames: Int): Boolean {
        if (benchState != 0) return false
        benchFrames.clear()
        benchSkip = 0
        benchTarget = frames
        benchNote = "benchmark: collecting frames"
        if (path != null) {
            val bmp = BitmapFactory.decodeFile(path, BitmapFactory.Options().apply { inPreferredConfig = Bitmap.Config.ARGB_8888 })
            if (bmp == null) {
                benchNote = "benchmark: cannot read $path"
                return false
            }
            benchFrames += bmp
        }
        benchState = 1
        publishBench("collecting", 0.0)
        if (path != null) analysis.execute { runBenchmark() }
        return true
    }

    private fun publishBench(state: String, progress: Double, rows: JSONArray? = null, msg: String? = null) {
        control?.publish("rppg/phone/bench", PhoneReplies.bench(System.currentTimeMillis(), state, progress, rows, msg), 1)
    }

    /** Analysis thread, once frames are in: stop normal tracking, run the benchmark on its own thread, then resume. */
    private fun runBenchmark() {
        benchState = 2
        tracker?.close()
        tracker = null
        val frames = ArrayList(benchFrames)
        Thread {
            benchNote = "benchmark running"
            publishBench("running", 0.0)
            try {
                val bench = Benchmark(this, regions.flatMap { it.points }, frames) { done, total ->
                    benchNote = "benchmark running $done/$total"
                    publishBench("running", done.toDouble() / total)
                }
                val file = bench.run()
                benchNote = "benchmark done: ${file.name}"
                publishBench("done", 1.0, bench.jsonRows)
            } catch (e: Throwable) {
                Log.e(Benchmark.TAG, "benchmark failed", e)
                benchNote = "benchmark failed: ${e.message}"
                publishBench("failed", 0.0, msg = "${e.javaClass.simpleName}: ${e.message}".take(200))
            }
            analysis.execute {
                tracker = createTracker(settings.detector)
                benchState = 0
            }
        }.start()
    }

    private fun collectBenchFrame(frame: CameraFrame) {
        if (benchState != 1 || benchFrames.size >= benchTarget) return
        if (benchSkip++ % 3 != 0) return // every third frame, so the set is not near-identical
        benchFrames += frame.bitmap.copy(Bitmap.Config.ARGB_8888, false)
        benchNote = "benchmark: collecting frames ${benchFrames.size}/$benchTarget"
        publishBench("collecting", benchFrames.size.toDouble() / benchTarget)
        if (benchFrames.size >= benchTarget) runBenchmark()
    }

    /** The requested detector; if it cannot start (QNN libraries, NPU), MediaPipe on the GPU instead, and a warning. */
    private fun createTracker(detector: String): FaceTracker {
        val ids = regions.flatMap { it.points }
        return try {
            Trackers.create(this, detector, ids)
        } catch (e: Throwable) {
            Log.e(TAG, "detector $detector failed to start", e)
            control?.log("warn", "phone detector $detector failed (${e.javaClass.simpleName}: ${e.message}), using gpu")
            // The setting and the button show what actually runs.
            settings = settings.copy(detector = "gpu")
            main.post { showDetector("gpu") }
            MediaPipeFaceTracker(this, true, ids)
        }
    }

    /** Shows the detector now in use (the Setup screen's segments and the processor chip). */
    private fun showDetector(@Suppress("UNUSED_PARAMETER") detector: String) {
        if (::setupScreen.isInitialized) refreshUi()
    }

    /** The Setup screen's and the `detector` command's path: remember the choice, update the screen, recreate the tracker. */
    private fun setDetector(next: String, by: String, done: (() -> Unit)? = null) {
        settings = settings.copy(detector = next)
        prefs.edit().putString("detector", next).apply()
        main.post { showDetector(next) }
        control?.log("info", "phone detector switched to $next by $by")
        switchTracker(next, done)
    }

    /** Recreates the tracker on the analysis thread (falls back to the GPU if it cannot start); `done` runs after. */
    private fun switchTracker(detector: String, done: (() -> Unit)? = null) {
        analysis.execute {
            tracker?.close()
            tracker = null
            tracker = createTracker(detector)
            done?.invoke()
        }
    }

    /** The Flash button and the `torch` command (main thread); false if the camera has no flash. */
    private fun setTorch(on: Boolean, by: String): Boolean {
        val ok = camera.setTorch(on)
        if (ok) control?.log("info", "torch ${if (on) "on" else "off"} by $by")
        return ok
    }

    /** A command from rppg/ctrl/phone, on the MQTT thread; every command gets an ack on rppg/phone/ack. */
    private fun onCommand(json: JSONObject) {
        idleState.wake(monoMs())
        val cmd = PhoneCommand.parse(json)
        fun ack(name: String, ok: Boolean, msg: String) =
            control?.publish("rppg/phone/ack", PhoneReplies.ack(System.currentTimeMillis(), name, ok, msg), 1)
        when (cmd) {
            is PhoneCommand.Invalid -> ack(cmd.cmd, false, cmd.msg)
            PhoneCommand.Lock, PhoneCommand.Unlock -> {
                val lock = cmd == PhoneCommand.Lock
                main.post { camera.setLock(lock) }
                ack(if (lock) "lock" else "unlock", true, if (lock) "lock requested" else "unlock requested")
            }
            is PhoneCommand.Detector -> when {
                benchState != 0 -> ack("detector", false, "benchmark running")
                cmd.value == settings.detector -> ack("detector", true, "already ${cmd.value}, running ${tracker?.name}")
                else -> setDetector(cmd.value, "a command") {
                    val running = tracker?.name
                    ack("detector", settings.detector == cmd.value, "requested ${cmd.value}, running $running")
                }
            }
            is PhoneCommand.Torch -> main.post {
                val ok = setTorch(cmd.on, "a command")
                ack("torch", ok, if (!ok) "no flash on this camera" else if (cmd.on) "torch on" else "torch off")
            }
            is PhoneCommand.Rotation -> {
                main.post { setRotation(cmd.value, "a command") }
                ack("rotation", true, "rotation ${cmd.value.value}")
            }
            is PhoneCommand.Standalone -> {
                setForcedStandalone(cmd.on)
                ack("standalone", true, if (cmd.on) "standalone forced" else "standalone forcing off, now $standaloneMode")
            }
            is PhoneCommand.SettingsUnlock -> {
                if (pairing == null) {
                    ack("unlock_s", true, "not paired: the settings are never locked")
                } else {
                    settingsLock.unlockFor(System.currentTimeMillis(), cmd.seconds)
                    main.post { refreshUi() }
                    ack("unlock_s", true, if (cmd.seconds == 0L) "locked" else "unlocked for ${cmd.seconds} s")
                }
            }
            is PhoneCommand.Bench -> {
                val ok = startBenchmark(null, cmd.frames ?: BENCH_FRAMES)
                ack("bench", ok, if (ok) "collecting ${cmd.frames ?: BENCH_FRAMES} frames" else "benchmark already running")
            }
        }
    }

    private fun connectLinks() {
        val p = pairing
        pairNote = ""
        if (p != null) {
            // Paired: only pinned TLS to the paired hub, never the plain URLs.
            val tls = PinnedTls(p.fingerprint)
            prefs.edit().putBoolean("autoconnect", true).apply()
            startLinks(
                "wss://${p.address}:${p.port}/ingest", "ssl://${p.address}:${p.mqttPort}",
                p.mqttUser, p.mqttPassword, tls, p.token,
            )
            return
        }
        val host = HubAddress.validate(hostField.text.toString())
        if (host == null) {
            pairNote = "Invalid hub address: use a host name or IPv4 address, no http:// or port"
            refreshUi()
            return
        }
        hostField.setText(host)
        val password = passwordField.text.toString()
        prefs.edit().putString("host", host).putString("mqtt_password", password).putBoolean("autoconnect", true).apply()
        startLinks("ws://$host:8080/ingest", "tcp://$host:1883", "phone", password, null, null)
    }

    private fun startLinks(frameUrl: String, mqttUri: String, user: String, password: String, tls: PinnedTls?, token: String?) {
        frameLink?.close()
        control?.close()
        frameLink = FrameLink(frameUrl, { s -> main.post { linkState = s; refreshUi() } }, tls, token, ::pinMismatch, buildInfo.envelope())
            .also { it.start() }
        control = ControlLink(
            mqttUri, user, password, ::applyConfig, { s -> main.post { mqttState = s; refreshUi() } },
            onSession = { cmd ->
                val name = cmd.optString("cmd")
                if (name == "start" || name == "stop") idleState.onSession(name == "start", monoMs())
                phoneHr?.onSession(name)
            },
            onCommand = ::onCommand,
            onPin = ::onPinMessage,
            onHubHr = { j ->
                hubHr = j
                hubHrAtMs = monoMs()
            },
            tls = tls,
            onPinMismatch = ::pinMismatch,
            onStudy = { idleState.onStudy(monoMs()) },
        )
        Thread { control?.start() }.start()
    }

    /** Any thread: the hub showed another certificate than the pinned one. Stop everything; never fall back to plain. */
    private fun pinMismatch() {
        main.post {
            pairNote = PIN_MISMATCH_TEXT
            frameLink?.close()
            control?.close()
            frameLink = null
            control = null
            linkState = "stopped"
            mqttState = "stopped"
            refreshUi()
        }
    }

    // ---- Pairing (PROTOCOL.md section 15) ----

    private fun updatePairButton() = refreshUi()

    /** Paired and the same hub id answers from a new address: use it (the pin still protects). */
    private fun useFoundAddress() {
        val p = pairing ?: return
        val address = HubList.addressUpdate(p, foundHubs) ?: return
        val moved = p.copy(address = address)
        pairing = moved
        prefs.edit().putString(HubPairing.PREF_KEY, moved.toJson()).apply()
        pairNote = "Hub ${p.name} moved to $address"
        if (frameLink != null) connectLinks()
    }

    private fun unpair() {
        Log.i(TAG, "unpaired by the user (confirmed)")
        control?.log("info", "phone unpaired by the user")
        pairing = null
        prefs.edit().remove(HubPairing.PREF_KEY).remove("paired_at").putBoolean("autoconnect", false)
            .remove(PREF_PIN).remove(PREF_PIN_FAILURES).remove(PREF_PIN_BLOCKED_UNTIL).apply()
        techPin = null
        pinLockout = PinLockout()
        settingsLock.lockNow()
        hubLost.reset(monoMs())
        frameLink?.close()
        control?.close()
        frameLink = null
        control = null
        linkState = "not connected"
        mqttState = "not connected"
        pairNote = "Unpaired. The hub still lists this phone until you remove it on the admin page"
        updatePairButton()
    }

    /** Keeps a PIN hash (from the pairing answer or the retained topic) in memory and in the preferences. */
    private fun storePin(pin: TechPin) {
        techPin = pin
        prefs.edit().putString(PREF_PIN, pin.toJson().toString()).apply()
    }

    /** rppg/ctrl/phone_pin on the MQTT thread: `{"pin":{salt,iter,hash}}` stores the hash, `{"pin":null}` removes it. */
    private fun onPinMessage(json: JSONObject) {
        if (!json.has("pin")) return
        val o = json.optJSONObject("pin")
        if (o == null) {
            if (!json.isNull("pin")) return
            techPin = null
            prefs.edit().remove(PREF_PIN).apply()
            control?.log("info", "technician PIN removed")
        } else {
            val next = TechPin.fromJson(o)
            if (next == null) {
                control?.log("warn", "technician PIN message is malformed")
                return
            }
            storePin(next)
            control?.log("info", "technician PIN received")
        }
    }

    /** What the PIN pad needs: its state and one try. Main thread. */
    private val pinHost = object : PinHost {
        override fun state(): PinPadState {
            if (techPin == null) return PinPadState.NoPin(HubRecovery.showWaitHint(hubLost.lostForMs(monoMs())))
            val wait = pinLockout.blockedForMs(System.currentTimeMillis())
            return if (wait > 0) PinPadState.Blocked(wait) else PinPadState.Ready(pinLockout.triesLeft())
        }

        override fun attempt(pin: String): PinAttempt {
            val now = System.currentTimeMillis()
            val stored = techPin
            if (state() !is PinPadState.Ready || stored == null) return PinAttempt.REFUSED
            return if (stored.verify(pin)) {
                pinLockout = PinLockout()
                savePinLockout()
                settingsLock.unlockFor(now, SettingsLock.PIN_UNLOCK_S)
                control?.log("info", "settings unlocked with the technician PIN for ${SettingsLock.PIN_UNLOCK_S} s")
                refreshUi()
                PinAttempt.RIGHT
            } else {
                pinLockout = pinLockout.afterWrong(now)
                savePinLockout()
                control?.log("warn", "wrong technician PIN (${pinLockout.failures} in a row)")
                PinAttempt.WRONG
            }
        }
    }

    /** `commit`, not `apply`: the counters must survive the app being killed right after a wrong PIN. */
    private fun savePinLockout() {
        prefs.edit().putInt(PREF_PIN_FAILURES, pinLockout.failures).putLong(PREF_PIN_BLOCKED_UNTIL, pinLockout.blockedUntilMs).commit()
    }

    /**
     * The 15 s hold on the lock icon is done: the PIN pad, or, with no PIN stored and the hub gone
     * for 2 minutes, the offer to forget the hub (the way out of a soft lock).
     */
    private fun onLockHoldComplete() {
        if (!lockedNow || pinDialog?.isShowing == true) return
        val lost = hubLost.lostForMs(monoMs())
        when (HubRecovery.onHoldComplete(techPin != null, lost)) {
            HoldOutcome.OFFER_FORGET -> showForgetHubDialog(lost)
            HoldOutcome.PIN_PAD, HoldOutcome.NO_PIN_MESSAGE -> showPinPad()
        }
    }

    private fun showForgetHubDialog(lostMs: Long) {
        val min = HubRecovery.minutes(lostMs)
        val dialog = AlertDialog.Builder(this)
            .setTitle("Forget this hub?")
            .setMessage(
                "Hub not reachable for $min min and no technician PIN is set. Forget this hub? " +
                    "The phone will stop sending and must be paired again from Management.",
            )
            .setNegativeButton("Keep", null)
            .setPositiveButton("Forget this hub") { _, _ ->
                val lostNow = HubRecovery.minutes(hubLost.lostForMs(monoMs()))
                Log.w(TAG, "hub forgotten from the lock: unreachable for $lostNow min, no technician PIN")
                control?.log("warn", "hub forgotten from the lock: unreachable for $lostNow min, no technician PIN")
                unpair()
            }
            .create()
        dialog.setOnDismissListener { if (pinDialog === dialog) pinDialog = null }
        pinDialog = dialog
        dialog.show()
        dialog.getButton(AlertDialog.BUTTON_NEGATIVE)?.requestFocus() // "Keep" is the default
    }

    /** The 15 s hold on the lock icon is done: the PIN pad. */
    private fun showPinPad() {
        if (!lockedNow || pinDialog?.isShowing == true) return
        lateinit var dialog: Dialog
        val pad = PinPad(this, pinHost) { dialog.dismiss() }
        dialog = Dialog(this).apply {
            requestWindowFeature(android.view.Window.FEATURE_NO_TITLE)
            setContentView(pad)
            window?.setBackgroundDrawableResource(android.R.color.transparent)
            setOnDismissListener { if (pinDialog === this) pinDialog = null }
            show()
        }
        pinDialog = dialog
    }

    private val scanActions = object : ScanActions {
        override fun cancel() = stopScan()

        override fun flip() {
            camera.rebind(front = !camera.useFront)
            refreshUi()
        }

        override fun toggleTorch() {
            setTorch(!camera.torchOn, "the scan screen")
            refreshUi()
        }

        override fun tryAgain() {
            scanEvent(ScanEvent.TryAgain)
        }

        override fun enterCode() {
            stopScan()
            showCodeDialog()
        }
    }

    private val finishScan = Runnable { stopScan(to = Screen.CAMERA) }

    /**
     * Opens the full-screen scan screen (from Setup). Frames now go to the QR decoder only: not to
     * the hub, not to the heart-rate chain; the links stay as they are. Exposure is released and
     * the automatic lock suppressed so the bright kiosk screen is exposed properly. Always starts
     * on the back camera (Flip still changes it); closing goes back to the camera used before.
     */
    private fun startScan() {
        if (scanning || lockedNow) return
        scanSavedTorch = camera.torchOn
        scanSavedFront = camera.useFront
        scanState = ScanState.Looking()
        scanning = true
        pairNote = ""
        camera.holdUnlocked(true)
        if (camera.useFront) camera.rebind(front = false)
        previewView.scaleType = PreviewView.ScaleType.FILL_CENTER
        regionOverlay.show(null, 1, 1, false)
        regionOverlay.visibility = View.GONE
        scanScreen.show(scanState)
        frame.showScan(true)
        refreshUi()
    }

    /** Closes the scan screen and goes to [to] (Setup unless told otherwise), putting everything back as it was. */
    private fun stopScan(note: String? = null, to: Screen = Screen.SETUP) {
        if (!scanning) return
        scanning = false
        main.removeCallbacks(finishScan)
        camera.holdUnlocked(false)
        if (camera.useFront != scanSavedFront) {
            camera.rebind(front = scanSavedFront) // starts with the torch off
        } else if (camera.torchOn != scanSavedTorch) {
            setTorch(scanSavedTorch, "the scan screen")
        }
        previewView.scaleType = PreviewView.ScaleType.FIT_CENTER
        regionOverlay.visibility = View.VISIBLE
        frame.showScan(false)
        if (note != null) pairNote = note
        showScreen(to)
    }

    /** Any thread: applies an event to the scan state; returns the new state. */
    @Synchronized
    private fun scanEvent(e: ScanEvent): ScanState {
        val next = ScanFlow.next(scanState, e)
        if (next != scanState) {
            scanState = next
            main.post { if (scanning) scanScreen.show(next) }
        }
        return next
    }

    /** Analysis thread: look for the QR code about eight times a second, inside the square only. */
    private fun scanFrame(frame: CameraFrame) {
        if (!ScanFlow.accepting(scanState)) return
        val now = monoMs()
        if (now - lastScanMs < 125) return
        lastScanMs = now
        val bmp = frame.bitmap
        val crop = scanScreen.square?.let {
            ScanGeometry.mapToFrame(it, stage.width.toFloat(), stage.height.toFloat(), bmp.width, bmp.height, fill = true, mirrored = camera.useFront)
        } ?: IRect(0, 0, bmp.width, bmp.height)
        val pixels = IntArray(crop.width * crop.height)
        bmp.getPixels(pixels, 0, crop.width, crop.left, crop.top, crop.width, crop.height)
        val text = QrDecoder.decodeEither(pixels, crop.width, crop.height) ?: return
        val valid = QrParser.parse(text)
        val before = scanState
        val after = scanEvent(ScanEvent.CodeRead(valid != null))
        if (valid != null && before is ScanState.Looking && after == ScanState.Pairing) {
            pairWith(valid.host, valid.port, valid.fingerprint, valid.code)
        }
    }

    /** Any thread: POST /api/pair over TLS pinned to [fingerprint], then store the answer and connect. */
    private fun pairWith(host: String, port: Int, fingerprint: String, code: String) {
        pairNote = "Pairing with $host…"
        Thread {
            val result = PairClient.pair(host, port, fingerprint, code, DeviceInfo.device, DeviceInfo.sdk)
            main.post {
                when (result) {
                    is PairResult.Ok -> {
                        pairing = result.pairing
                        // The technician PIN hash comes with the answer: the lock can be opened offline from now on.
                        result.pin?.let { storePin(it) }
                        prefs.edit().putString(HubPairing.PREF_KEY, result.pairing.toJson()).putLong("paired_at", System.currentTimeMillis()).apply()
                        updatePairButton()
                        connectLinks()
                        val name = result.pairing.name.ifEmpty { result.pairing.hubId }
                        pairNote = "Paired with $name"
                        if (scanning && scanEvent(ScanEvent.PairOk(name)) is ScanState.Success) main.postDelayed(finishScan, 1400)
                    }
                    is PairResult.Failed -> {
                        pairNote = result.message
                        if (scanning) scanEvent(ScanEvent.PairFailed(result.message))
                    }
                }
            }
        }.start()
    }

    /** Code only: pick a hub with pairing open, type the 6 digits, compare the fingerprint by eye, then pin it. */
    private fun showCodeDialog() {
        val hubs = foundHubs.filter { it.pairOpen }
        if (hubs.isEmpty()) {
            pairNote = "No hub with pairing open found. Open pairing on the kiosk, or scan its QR code"
            return
        }
        val spinner = Spinner(this).apply {
            adapter = ArrayAdapter(this@MainActivity, android.R.layout.simple_spinner_dropdown_item, hubs.map { "${it.name} (${it.host})" })
        }
        val codeField = EditText(this).apply {
            hint = "6-digit code shown on the kiosk"
            inputType = InputType.TYPE_CLASS_NUMBER
            filters = arrayOf(android.text.InputFilter.LengthFilter(6))
        }
        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(48, 16, 48, 0)
            addView(spinner)
            addView(codeField)
        }
        AlertDialog.Builder(this)
            .setTitle("Pair with a hub")
            .setView(box)
            .setNegativeButton("Cancel", null)
            .setPositiveButton("Next") { _, _ ->
                val code = codeField.text.toString()
                if (code.length != 6 || !code.all { it.isDigit() }) {
                    pairNote = "The code has 6 digits"
                    return@setPositiveButton
                }
                confirmFingerprint(hubs[spinner.selectedItemPosition], code)
            }
            .show()
    }

    /** Reads the certificate the hub shows and asks the user to compare its short fingerprint with the kiosk screen. */
    private fun confirmFingerprint(hub: FoundHub, code: String) {
        pairNote = "Reading the certificate of ${hub.name}…"
        Thread {
            val cert = runCatching { PinnedTls.fetchLeaf(hub.host, hub.port) }
            main.post {
                cert.onFailure { pairNote = "Cannot reach the hub: ${it.message ?: it.javaClass.simpleName}" }
                cert.onSuccess { c ->
                    val fp = Fingerprint.of(c)
                    AlertDialog.Builder(this)
                        .setTitle("Compare with the kiosk")
                        .setMessage("Does the kiosk show ${Fingerprint.short(fp)}?")
                        .setNegativeButton("No") { _, _ -> pairNote = "Not paired: the fingerprint did not match the kiosk" }
                        .setPositiveButton("Yes") { _, _ -> pairWith(hub.host, hub.port, fp, code) }
                        .setCancelable(false)
                        .show()
                }
            }
        }.start()
    }

    private fun applyConfig(json: JSONObject) {
        val old = settings
        val new = old.merge(json) { what -> control?.log("warn", "phone ignored $what") }
        settings = new
        if (new.detector != old.detector) {
            main.post { showDetector(new.detector) }
            switchTracker(new.detector)
        }
        ensurePhoneHr()
        if (new.algo != old.algo) phoneHr?.setAlgo(new.algo)
        if (new.width != old.width || new.height != old.height) {
            main.post { camera.rebind(newSize = Size(new.width, new.height)) }
        }
        Log.i(TAG, "settings $new")
    }

    /** Analysis thread: one camera frame. */
    private fun onFrame(frame: CameraFrame) {
        if (scanning) {
            // The scan screen: decode only; nothing goes to the hub or the heart-rate chain.
            scanFrame(frame)
            return
        }
        if (benchState != 0) {
            collectBenchFrame(frame)
            return
        }
        val s = settings
        // Frame rate below the camera's 30 fps (the setting, or idle mode): keep frames at least one period apart.
        val gap = idleState.frameGapNs(s.fps)
        if (gap > 0 && frame.sensorNs - lastKeptSensorNs in 0 until gap) return
        lastKeptSensorNs = frame.sensorNs
        val t = tracker ?: return
        // The screen turned: the frame changed shape (640x480 to 480x640), so start the face search afresh.
        if (frame.bitmap.width != frameW || frame.bitmap.height != frameH) t.reset()
        val start = System.nanoTime()
        val points = t.points(frame.bitmap, frame.sensorNs / 1_000_000)
        // A face ends idle mode here, so the next frame is kept at the full rate.
        if (points != null) idleState.wake(monoMs())
        detectMs = (System.nanoTime() - start) / 1e6
        val t1 = wallNowNs()
        val msg = packer.build(s.level, frame, points, s.jpegQuality, seq, t1)
        frameLink?.send(msg.pack())
        phoneHr?.submit(frame.bitmap, points, frame.t0WallNs + (frameLink?.clock?.best()?.first ?: 0L), s.level)
        seq = (seq + 1) and 0xFFFF_FFFFL
        frameW = frame.bitmap.width
        frameH = frame.bitmap.height
        faceFound = points != null
        regionOverlay.show(points?.let { packer.outlines(it) }, frameW, frameH, camera.useFront)
        main.post { framesThisSecond++ }
    }

    private val everySecond = object : Runnable {
        override fun run() {
            fps = framesThisSecond
            framesThisSecond = 0
            updateStandalone()
            val link = frameLink
            val sent = link?.sentBytes?.get() ?: 0
            val rate = (sent - lastSentBytes) * 8 / 1e6
            lastSentBytes = sent
            val clock = link?.clock?.best()
            val battery = registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
            val tempC = (battery?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 0) ?: 0) / 10.0
            val level = battery?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
            val scale = battery?.getIntExtra(BatteryManager.EXTRA_SCALE, 100) ?: 100
            val charging = (battery?.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) ?: 0) != 0
            val s = settings
            detailText = buildString {
                append("$fps fps  ${frameW}x$frameH  face ${if (faceFound) "yes" else "no"}  ")
                append("points ${"%.1f".format(detectMs)} ms (${tracker?.name})  L${s.level} q${s.jpegQuality}  ")
                append("${"%.2f".format(rate)} Mbit/s  dropped ${link?.dropped?.get() ?: 0}\n")
                append("frames: $linkState  mqtt: $mqttState  ")
                if (pairing != null) append("(TLS pinned)  ")
                append(if (camera.isLocked) "LOCKED" else "auto exposure")
                append("  exp ${camera.exposureNs / 1000} µs ISO ${camera.iso}  ")
                clock?.let { (off, rtt) -> append("offset ${"%.1f".format(off / 1e6)} ms rtt ${"%.1f".format(rtt / 1e6)} ms  ") }
                append("${"%.1f".format(tempC)} °C  battery ${level * 100 / scale}%")
                if (!camera.realtimeStamps) append("  (camera stamps not on boot clock)")
                append("\n${HubList.line(foundHubs, pairing)}")
                phoneHr?.let { p ->
                    val j = p.last
                    append("\nphone HR: ")
                    if (j == null || j.isNull("bpm")) {
                        append("waiting ${"%.0f".format((j?.optDouble("progress", 0.0) ?: 0.0) * 100)}%")
                    } else {
                        append("${j.getDouble("bpm")} bpm (${j.getString("quality")}, ${j.optDouble("cpu_ms")} ms cpu)")
                    }
                    if (p.dropped.get() > 0) append("  dropped ${p.dropped.get()}")
                }
            }
            infoText = deviceLine(level * 100 / scale, tempC)
            val health = JSONObject()
                    .put("t", System.currentTimeMillis())
                    .put("temp_c", tempC)
                    .put("battery_pct", level * 100 / scale)
                    .put("charging", charging)
                    .put("fps", fps)
                    .put("detect_ms", "%.2f".format(detectMs).toDouble())
                    .put("detector", tracker?.name ?: "none")
                    .put("encode_ms", "%.2f".format(packer.lastEncodeMs).toDouble())
                    .put("dropped", link?.dropped?.get() ?: 0)
                    .put("clock_offset_ms", clock?.let { it.first / 1e6 } ?: JSONObject.NULL)
                    .put("rtt_ms", clock?.let { it.second / 1e6 } ?: JSONObject.NULL)
                    .put("rotation", screenRotation.value)
                    .put("level", s.level)
                    .put("locked", camera.isLocked)
                    .put("settings_locked", lockedNow)
                    .put("unlocked_until", settingsLock.unlockedUntil(System.currentTimeMillis()) ?: JSONObject.NULL)
                    .put("lock_requested", camera.lockWanted)
                    .put("torch", camera.torchOn)
                    .put("phone_hr", s.phoneHr)
                    .put("standalone", standaloneMode)
                    .put("idle", idleState.idle)
                    .put("paired", pairing != null)
                    .put("hub_id", pairing?.hubId ?: JSONObject.NULL)
                    .put("device", DeviceInfo.device)
                    .put("soc", DeviceInfo.soc)
                    .put("android", DeviceInfo.sdk)
                    .apply {
                        val bm = getSystemService(Context.BATTERY_SERVICE) as BatteryManager
                        val ua = bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_NOW)
                        if (ua != Int.MIN_VALUE) put("current_ua", ua)
                    }
            lastHealth = health.toString(2)
            control?.publish("rppg/phone/health", health)
            refreshUi()
            main.postDelayed(this, 1000)
        }
    }

    override fun onStart() {
        super.onStart()
        discovery.start()
    }

    override fun onStop() {
        discovery.stop()
        foundHubs = emptyList()
        if (scanning) stopScan("Scan stopped")
        super.onStop()
    }

    override fun onDestroy() {
        (getSystemService(Context.DISPLAY_SERVICE) as DisplayManager).unregisterDisplayListener(displayListener)
        main.removeCallbacksAndMessages(null)
        frameLink?.close()
        control?.close()
        phoneHr?.close()
        analysis.execute { tracker?.close() }
        analysis.shutdown()
        super.onDestroy()
    }

    companion object {
        const val TAG = "rppg"
        const val BENCH_FRAMES = 60
        /** Screen brightness while idle (0 to 1). */
        const val IDLE_BRIGHTNESS = 0.02f
        const val PREF_PIN = "tech_pin"
        const val PREF_PIN_FAILURES = "pin_failures"
        const val PREF_PIN_BLOCKED_UNTIL = "pin_blocked_until"
    }
}

/** Draws the region outlines over the preview, in the preview's own coordinates. */
class RegionOverlay(context: Context) : View(context) {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 4f
        color = Color.GREEN
    }

    @Volatile private var outlines: List<List<Pair<Float, Float>>>? = null
    private var frameW = 1
    private var frameH = 1
    private var mirror = false

    fun show(o: List<List<Pair<Float, Float>>>?, w: Int, h: Int, mirrored: Boolean) {
        outlines = o
        frameW = w
        frameH = h
        mirror = mirrored
        postInvalidate()
    }

    override fun onDraw(canvas: Canvas) {
        val o = outlines ?: return
        // PreviewView FIT_CENTER: the frame is scaled to fit and centred.
        val scale = minOf(width / frameW.toFloat(), height / frameH.toFloat())
        val rect = RectF(0f, 0f, frameW * scale, frameH * scale).apply {
            offset((width - this.width()) / 2, (height - this.height()) / 2)
        }
        for (outline in o) {
            val path = Path()
            outline.forEachIndexed { i, (x, y) ->
                val px = if (mirror) rect.right - x * scale else rect.left + x * scale
                val py = rect.top + y * scale
                if (i == 0) path.moveTo(px, py) else path.lineTo(px, py)
            }
            path.close()
            canvas.drawPath(path, paint)
        }
    }
}
