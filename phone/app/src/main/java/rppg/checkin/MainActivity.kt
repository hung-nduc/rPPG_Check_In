package rppg.checkin

import android.Manifest
import android.app.AlertDialog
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
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowManager
import android.widget.ArrayAdapter
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.PopupMenu
import android.widget.Spinner
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.view.PreviewView
import androidx.core.content.ContextCompat
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * One screen: camera preview with the three skin regions drawn on it, a status line, and the
 * hub address. Each camera frame: face points, pack at the current level, send.
 */
private val GREEN = Color.rgb(11, 125, 28)
private val AMBER = Color.rgb(251, 179, 21)
private val BLUE = Color.rgb(31, 111, 194)
private val ORANGE = Color.rgb(194, 82, 26)
private val RED = Color.rgb(184, 50, 51)
private val TEAL = Color.rgb(0, 128, 106)
private val GREY = Color.rgb(90, 90, 90)

class MainActivity : ComponentActivity() {
    private val analysis = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    private lateinit var regions: List<Region>
    private lateinit var packer: FramePacker
    private lateinit var camera: CameraController
    private lateinit var regionOverlay: RegionOverlay
    private lateinit var status: TextView
    private lateinit var hostField: EditText
    private lateinit var passwordField: EditText
    private lateinit var lockButton: Button
    private lateinit var detectorButton: Button
    private lateinit var standaloneButton: Button
    private lateinit var rotationButton: Button
    private lateinit var torchButton: Button
    private lateinit var pairButton: Button
    private lateinit var standalonePanel: LinearLayout
    private lateinit var bigBpm: TextView
    private lateinit var bigQuality: TextView
    private lateinit var bigMode: TextView

    /** PROTOCOL.md section 12: off, auto (hub lost) or forced. */
    private val standaloneState = StandaloneState(monoMs())

    @Volatile private var standaloneMode = "off"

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

    /** Hubs found by mDNS, newest list from [HubDiscovery]. */
    @Volatile private var foundHubs: List<FoundHub> = emptyList()
    private lateinit var discovery: HubDiscovery

    /** Scan mode: camera frames are searched for the kiosk's pairing QR code. */
    @Volatile private var scanning = false
    private var lastScanMs = 0L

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

    private val prefs by lazy { getSharedPreferences("rppg", Context.MODE_PRIVATE) }

    private val askCamera = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) camera.start() else status.text = "Camera permission refused"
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
        regionOverlay = RegionOverlay(this)
        status = TextView(this).apply {
            setTextColor(Color.WHITE)
            setBackgroundColor(0x88000000.toInt())
            textSize = 13f
            setPadding(16, 8, 16, 8)
        }
        hostField = EditText(this).apply {
            hint = "hub address"
            setText(prefs.getString("host", "127.0.0.1"))
            setTextColor(Color.WHITE)
            setSingleLine()
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
        }
        passwordField = EditText(this).apply {
            hint = "MQTT password"
            setText(prefs.getString("mqtt_password", ""))
            setTextColor(Color.WHITE)
            setSingleLine()
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
        }
        val connect = Button(this).apply { text = "Connect"; setOnClickListener { connectLinks() } }
        pairing = HubPairing.fromJson(prefs.getString(HubPairing.PREF_KEY, null))
        pairButton = Button(this).apply {
            isAllCaps = false
            textSize = 11f
            setTextColor(Color.WHITE)
            setOnClickListener { showPairMenu() }
        }
        discovery = HubDiscovery(this) { list ->
            foundHubs = list
            main.post {
                useFoundAddress()
                updatePairButton()
            }
        }
        lockButton = Button(this).apply { text = "Lock"; setOnClickListener { toggleLock() } }
        detectorButton = Button(this).apply {
            text = detectorLabel(settings.detector)
            setOnClickListener { toggleDetector() }
        }
        val flip = Button(this).apply {
            text = "Front/back"
            setOnClickListener { camera.rebind(front = !camera.useFront) }
        }
        rotationButton = Button(this).apply { setOnClickListener { setRotation(screenRotation.next(), "the button") } }
        torchButton = Button(this).apply {
            text = "Flash: off"
            setOnClickListener { setTorch(!camera.torchOn, "the button") }
        }
        standaloneButton = Button(this).apply {
            text = "Standalone\noff"
            setOnClickListener { setForcedStandalone(!standaloneState.forced) }
        }
        hostField.setOnEditorActionListener { _, _, _ ->
            connectLinks()
            true
        }
        bigBpm = TextView(this).apply {
            setTextColor(Color.WHITE)
            textSize = 72f
            gravity = Gravity.CENTER
        }
        bigQuality = TextView(this).apply {
            setTextColor(Color.WHITE)
            textSize = 26f
            gravity = Gravity.CENTER
        }
        bigMode = TextView(this).apply {
            setTextColor(Color.YELLOW)
            textSize = 22f
            gravity = Gravity.CENTER
        }
        val disclaimer = TextView(this).apply {
            text = "Debugging only, not medical"
            setTextColor(Color.rgb(255, 160, 160))
            textSize = 18f
            gravity = Gravity.CENTER
        }
        standalonePanel = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(0xAA000000.toInt())
            setPadding(16, 8, 16, 8)
            visibility = View.GONE
            addView(bigBpm, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            addView(bigQuality, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            addView(bigMode, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            addView(disclaimer, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        }
        // Two rows so every button stays on screen in portrait and landscape: the connection
        // first, then the buttons sharing the width equally.
        val dp = resources.displayMetrics.density
        val connRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            addView(hostField, LinearLayout.LayoutParams(0, WRAP_CONTENT, 3f))
            addView(passwordField, LinearLayout.LayoutParams(0, WRAP_CONTENT, 2f))
            addView(pairButton, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
            addView(connect, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
        }
        val buttonRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            isBaselineAligned = false // one- and two-line labels in buttons of the same height
            for (b in listOf(lockButton, detectorButton, flip, rotationButton, torchButton, standaloneButton)) {
                b.isAllCaps = false
                b.setTextColor(Color.WHITE)
                b.textSize = 11f
                b.minWidth = 0
                b.minimumWidth = 0
                b.setPadding((4 * dp).toInt(), b.paddingTop, (4 * dp).toInt(), b.paddingBottom)
                addView(b, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
            }
        }
        // Starting colours; each button recolours itself when its state changes.
        tint(lockButton, AMBER, dark = true)
        tint(torchButton, GREY)
        tint(standaloneButton, GREY)
        tint(rotationButton, TEAL)
        updatePairButton()
        standaloneButton.textSize = 9.5f // "Standalone" fits one line in portrait
        val barScroll = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(0x88000000.toInt())
            addView(connRow, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            addView(buttonRow, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        }
        setContentView(
            FrameLayout(this).apply {
                setBackgroundColor(Color.BLACK)
                addView(preview, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
                addView(regionOverlay, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
                addView(
                    standalonePanel,
                    FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.BOTTOM).apply {
                        bottomMargin = (resources.displayMetrics.density * 110).toInt()
                    },
                )
                addView(status, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.BOTTOM))
                // Last, so the buttons are drawn above the standalone panel when space is short.
                addView(barScroll, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.TOP))
            },
        )

        camera = CameraController(
            this, this, preview, analysis, ::onFrame,
            onLockChange = { locked ->
                lockButton.text = if (locked) "Unlock" else "Lock"
                tint(lockButton, if (locked) GREEN else AMBER, dark = !locked)
            },
            onTorchChange = { on ->
                torchButton.text = if (on) "Flash: ON" else "Flash: off"
                tint(torchButton, if (on) AMBER else GREY, dark = on)
            },
        )
        // `--es detector npu` on the adb start command picks the detector until the hub's config replaces it.
        // The last choice of the GPU/NPU button comes from the preferences; the intent extra beats it.
        prefs.getString("detector", null)?.takeIf { it in DETECTORS }?.let { settings = settings.copy(detector = it) }
        intent.getStringExtra("detector")?.takeIf { it in DETECTORS }?.let { settings = settings.copy(detector = it) }
        showDetector(settings.detector)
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
        rotationButton.text = "Rotate: ${next.label}"
        tint(rotationButton, TEAL)
        if (save) control?.log("info", "phone rotation set to ${next.value} by $by")
        if (::camera.isInitialized) camera.setTargetRotation(currentDisplayRotation())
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

    /** The app's switch and the `standalone` command: force standalone mode on or off. */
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
        main.post { showStandalone(mode) }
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

    private fun showStandalone(mode: String) {
        standaloneButton.text = if (standaloneState.forced) "Standalone\nON" else "Standalone\nauto".takeIf { mode == "auto" } ?: "Standalone\noff"
        when (mode) {
            "forced" -> tint(standaloneButton, RED)
            "auto" -> tint(standaloneButton, AMBER, dark = true)
            else -> tint(standaloneButton, GREY)
        }
        standalonePanel.visibility = if (mode == "off") View.GONE else View.VISIBLE
        if (mode == "off") return
        bigMode.text = StandaloneState.label(mode)
        val j = phoneHr?.last
        val bpm = if (j == null || j.isNull("bpm")) null else j.getDouble("bpm")
        val quality = j?.optString("quality", "weak") ?: "weak"
        if (bpm == null || quality == "weak") {
            bigBpm.text = "--"
            bigQuality.text = if (bpm == null) {
                "waiting ${"%.0f".format((j?.optDouble("progress", 0.0) ?: 0.0) * 100)}%"
            } else {
                "weak signal"
            }
        } else {
            bigBpm.text = "%.0f".format(bpm)
            bigQuality.text = "bpm, $quality quality"
        }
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

    /** The detector button's label and colour: NPU blue, GPU orange (the warm one), CPU grey. */
    private fun showDetector(detector: String) {
        detectorButton.text = detectorLabel(detector)
        tint(
            detectorButton,
            when {
                detector.startsWith("npu") -> BLUE
                detector.endsWith("gpu") -> ORANGE
                else -> GREY
            },
        )
    }

    /** Colours a top-bar button by its state; dark text on the light amber. */
    private fun tint(b: Button, bg: Int, dark: Boolean = false) {
        b.backgroundTintList = android.content.res.ColorStateList.valueOf(bg)
        b.setTextColor(if (dark) Color.BLACK else Color.WHITE)
    }

    private fun detectorLabel(detector: String) = when (detector) {
        "gpu" -> "GPU"
        "npu" -> "NPU"
        else -> detector.uppercase()
    }

    /** The GPU/NPU button: the same path as the config's `detector` field, remembered in the preferences. */
    private fun toggleDetector() = setDetector(if (settings.detector == "npu") "gpu" else "npu", "the button")

    /** The button's and the `detector` command's path: remember the choice, update the label, recreate the tracker. */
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

    private fun toggleLock() = camera.setLock(!camera.lockWanted)

    /** A command from rppg/ctrl/phone, on the MQTT thread; every command gets an ack on rppg/phone/ack. */
    private fun onCommand(json: JSONObject) {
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
            status.text = "Invalid hub address: use a host name or IPv4 address, no http:// or port"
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
        frameLink = FrameLink(frameUrl, { s -> main.post { linkState = s } }, tls, token, ::pinMismatch).also { it.start() }
        control = ControlLink(
            mqttUri, user, password, ::applyConfig, { s -> main.post { mqttState = s } },
            onSession = { cmd -> phoneHr?.onSession(cmd.optString("cmd")) },
            onCommand = ::onCommand,
            tls = tls,
            onPinMismatch = ::pinMismatch,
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
        }
    }

    // ---- Pairing (PROTOCOL.md section 15) ----

    /** Colour and label of the Pair button; the host and password fields only matter while unpaired. */
    private fun updatePairButton() {
        val p = pairing
        when {
            scanning -> {
                pairButton.text = "Scanning…\ntap to stop"
                tint(pairButton, AMBER, dark = true)
            }
            p != null -> {
                pairButton.text = "Paired:\n${p.name.ifEmpty { p.hubId }.take(14)}"
                tint(pairButton, GREEN)
            }
            else -> {
                pairButton.text = "Pair"
                tint(pairButton, if (foundHubs.any { it.pairOpen }) BLUE else GREY)
            }
        }
        hostField.isEnabled = p == null
        passwordField.visibility = if (p == null) View.VISIBLE else View.GONE
        if (p != null) hostField.setText(p.address)
    }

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

    private fun showPairMenu() {
        if (scanning) {
            scanning = false
            pairNote = "Scan stopped"
            updatePairButton()
            return
        }
        val menu = PopupMenu(this, pairButton)
        val p = pairing
        if (p != null) {
            menu.menu.add(0, 0, 0, "Paired with ${p.name} (${p.shortFingerprint})").isEnabled = false
            menu.menu.add(0, 1, 1, "Unpair")
        } else {
            menu.menu.add(0, 2, 0, "Scan the kiosk QR code")
            menu.menu.add(0, 3, 1, "Enter the 6-digit code")
        }
        menu.setOnMenuItemClickListener {
            when (it.itemId) {
                1 -> unpair()
                2 -> startScan()
                3 -> showCodeDialog()
            }
            true
        }
        menu.show()
    }

    private fun unpair() {
        pairing = null
        prefs.edit().remove(HubPairing.PREF_KEY).putBoolean("autoconnect", false).apply()
        frameLink?.close()
        control?.close()
        frameLink = null
        control = null
        linkState = "not connected"
        mqttState = "not connected"
        hostField.setText(prefs.getString("host", "127.0.0.1"))
        pairNote = "Unpaired. The hub still lists this phone until you remove it on the admin page"
        updatePairButton()
    }

    private fun startScan() {
        scanning = true
        pairNote = "Scanning for the QR code on the kiosk screen. Use Front/back to pick the camera that can see the screen"
        updatePairButton()
    }

    /** Analysis thread: look for the QR code about four times a second. */
    private fun scanFrame(frame: CameraFrame) {
        val now = monoMs()
        if (now - lastScanMs < 250) return
        lastScanMs = now
        val bmp = frame.bitmap
        val w = bmp.width
        val h = bmp.height
        val pixels = IntArray(w * h)
        bmp.getPixels(pixels, 0, w, 0, 0, w, h)
        val text = QrDecoder.decode(pixels, w, h) ?: return
        val qr = QrParser.parse(text)
        if (qr == null) {
            pairNote = "That QR code is not a kiosk pairing code"
            return
        }
        scanning = false
        main.post { updatePairButton() }
        pairWith(qr.host, qr.port, qr.fingerprint, qr.code)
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
                        prefs.edit().putString(HubPairing.PREF_KEY, result.pairing.toJson()).apply()
                        pairNote = "Paired with ${result.pairing.name}"
                        updatePairButton()
                        connectLinks()
                        pairNote = "Paired with ${result.pairing.name}"
                    }
                    is PairResult.Failed -> pairNote = result.message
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
        if (scanning) scanFrame(frame)
        if (benchState != 0) {
            collectBenchFrame(frame)
            return
        }
        val s = settings
        // Frame rate below the camera's 30 fps: keep frames at least one period apart.
        val period = 1_000_000_000L / s.fps
        if (s.fps < 30 && frame.sensorNs - lastKeptSensorNs < period * 9 / 10) return
        lastKeptSensorNs = frame.sensorNs
        val t = tracker ?: return
        // The screen turned: the frame changed shape (640x480 to 480x640), so start the face search afresh.
        if (frame.bitmap.width != frameW || frame.bitmap.height != frameH) t.reset()
        val start = System.nanoTime()
        val points = t.points(frame.bitmap, frame.sensorNs / 1_000_000)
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
            status.text = buildString {
                if (pairNote.isNotEmpty()) append("$pairNote\n")
                if (benchNote.isNotEmpty()) append("$benchNote\n")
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
            control?.publish(
                "rppg/phone/health",
                JSONObject()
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
                    .put("lock_requested", camera.lockWanted)
                    .put("torch", camera.torchOn)
                    .put("phone_hr", s.phoneHr)
                    .put("standalone", standaloneMode)
                    .put("paired", pairing != null)
                    .put("hub_id", pairing?.hubId ?: JSONObject.NULL)
                    .put("device", DeviceInfo.device)
                    .put("soc", DeviceInfo.soc)
                    .put("android", DeviceInfo.sdk)
                    .apply {
                        val bm = getSystemService(Context.BATTERY_SERVICE) as BatteryManager
                        val ua = bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_NOW)
                        if (ua != Int.MIN_VALUE) put("current_ua", ua)
                    },
            )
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
        if (scanning) {
            scanning = false
            pairNote = "Scan stopped"
            updatePairButton()
        }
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
