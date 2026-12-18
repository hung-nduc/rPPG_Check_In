package rppg.checkin

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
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
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.view.PreviewView
import androidx.core.content.ContextCompat
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * One screen: camera preview with the three skin regions drawn on it, a status line, and the
 * hub address. Each camera frame: face points, pack at the current level, send.
 */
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

    // Touched on the analysis thread only, except where marked @Volatile.
    private var tracker: FaceTracker? = null
    private var seq = 0L
    private var lastKeptSensorNs = 0L

    @Volatile private var settings = Settings()

    @Volatile private var frameLink: FrameLink? = null

    @Volatile private var control: ControlLink? = null

    @Volatile private var detectMs = 0.0

    @Volatile private var frameW = 0

    @Volatile private var frameH = 0

    @Volatile private var faceFound = false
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
        lockButton = Button(this).apply { text = "Unlock"; setOnClickListener { toggleLock() } }
        val flip = Button(this).apply {
            text = "Front/back"
            setOnClickListener { camera.rebind(front = !camera.useFront); scheduleLock() }
        }
        val bar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setBackgroundColor(0x88000000.toInt())
            addView(hostField, LinearLayout.LayoutParams(0, WRAP_CONTENT, 2f))
            addView(passwordField, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1.5f))
            addView(connect)
            addView(lockButton)
            addView(flip)
        }
        setContentView(
            FrameLayout(this).apply {
                setBackgroundColor(Color.BLACK)
                addView(preview, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
                addView(regionOverlay, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
                addView(bar, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.TOP))
                addView(status, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.BOTTOM))
            },
        )

        camera = CameraController(this, this, preview, analysis, ::onFrame)
        analysis.execute { tracker = MediaPipeFaceTracker(this, settings.gpu, regions.flatMap { it.points }) }
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            camera.start()
        } else {
            askCamera.launch(Manifest.permission.CAMERA)
        }
        scheduleLock()
        if (prefs.getBoolean("autoconnect", false)) connectLinks()
        main.post(everySecond)
    }

    /** Exposure and white balance settle for 2 s with the lamp on the face, then lock. */
    private fun scheduleLock() {
        main.postDelayed({ camera.setLock(true); lockButton.text = "Unlock" }, 2000)
    }

    private fun toggleLock() {
        val lock = lockButton.text == "Lock"
        camera.setLock(lock)
        lockButton.text = if (lock) "Unlock" else "Lock"
    }

    private fun connectLinks() {
        val host = hostField.text.toString().trim()
        val password = passwordField.text.toString()
        prefs.edit().putString("host", host).putString("mqtt_password", password).putBoolean("autoconnect", true).apply()
        frameLink?.close()
        control?.close()
        frameLink = FrameLink("ws://$host:8080/ingest") { s -> main.post { linkState = s } }.also { it.start() }
        control = ControlLink(host, "phone", password, ::applyConfig) { s -> main.post { mqttState = s } }
        Thread { control?.start() }.start()
    }

    private fun applyConfig(json: JSONObject) {
        val old = settings
        val new = old.merge(json) { what -> control?.log("warn", "phone ignored $what") }
        settings = new
        if (new.gpu != old.gpu) {
            analysis.execute {
                tracker?.close()
                tracker = MediaPipeFaceTracker(this, new.gpu, regions.flatMap { it.points })
            }
        }
        if (new.width != old.width || new.height != old.height) {
            main.post { camera.rebind(newSize = Size(new.width, new.height)); scheduleLock() }
        }
        Log.i(TAG, "settings $new")
    }

    /** Analysis thread: one camera frame. */
    private fun onFrame(frame: CameraFrame) {
        val s = settings
        // Frame rate below the camera's 30 fps: keep frames at least one period apart.
        val period = 1_000_000_000L / s.fps
        if (s.fps < 30 && frame.sensorNs - lastKeptSensorNs < period * 9 / 10) return
        lastKeptSensorNs = frame.sensorNs
        val t = tracker ?: return
        val start = System.nanoTime()
        val points = t.points(frame.bitmap, frame.sensorNs / 1_000_000)
        detectMs = (System.nanoTime() - start) / 1e6
        val t1 = wallNowNs()
        val msg = packer.build(s.level, frame, points, s.jpegQuality, seq, t1)
        frameLink?.send(msg.pack())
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
                append("$fps fps  ${frameW}x$frameH  face ${if (faceFound) "yes" else "no"}  ")
                append("points ${"%.1f".format(detectMs)} ms (${tracker?.name})  L${s.level} q${s.jpegQuality}  ")
                append("${"%.2f".format(rate)} Mbit/s  dropped ${link?.dropped?.get() ?: 0}\n")
                append("frames: $linkState  mqtt: $mqttState  ")
                append(if (camera.isLocked) "LOCKED" else "auto exposure")
                append("  exp ${camera.exposureNs / 1000} µs ISO ${camera.iso}  ")
                clock?.let { (off, rtt) -> append("offset ${"%.1f".format(off / 1e6)} ms rtt ${"%.1f".format(rtt / 1e6)} ms  ") }
                append("${"%.1f".format(tempC)} °C  battery ${level * 100 / scale}%")
                if (!camera.realtimeStamps) append("  (camera stamps not on boot clock)")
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
                    .put("encode_ms", "%.2f".format(packer.lastEncodeMs).toDouble())
                    .put("dropped", link?.dropped?.get() ?: 0)
                    .put("clock_offset_ms", clock?.let { it.first / 1e6 } ?: JSONObject.NULL)
                    .put("rtt_ms", clock?.let { it.second / 1e6 } ?: JSONObject.NULL)
                    .put("level", s.level)
                    .put("locked", camera.isLocked),
            )
            main.postDelayed(this, 1000)
        }
    }

    override fun onDestroy() {
        main.removeCallbacksAndMessages(null)
        frameLink?.close()
        control?.close()
        analysis.execute { tracker?.close() }
        analysis.shutdown()
        super.onDestroy()
    }

    companion object {
        const val TAG = "rppg"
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
