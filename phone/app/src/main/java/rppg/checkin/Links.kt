package rppg.checkin

import android.util.Log
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString.Companion.toByteString
import org.eclipse.paho.client.mqttv3.IMqttDeliveryToken
import org.eclipse.paho.client.mqttv3.MqttAsyncClient
import org.eclipse.paho.client.mqttv3.MqttCallbackExtended
import org.eclipse.paho.client.mqttv3.MqttConnectOptions
import org.eclipse.paho.client.mqttv3.MqttMessage
import org.eclipse.paho.client.mqttv3.persist.MemoryPersistence
import org.json.JSONObject
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong

/** Settings from rppg/ctrl/config (PROTOCOL.md section 8); unknown values keep the old ones. */
data class Settings(
    val level: Int = 1,
    val jpegQuality: Int = 95,
    val width: Int = 640,
    val height: Int = 480,
    val fps: Int = 30,
    val detector: String = "gpu",
    /** Phone-only heart rate (rppg/phone/hr), PROTOCOL.md section 8 (proposed). */
    val phoneHr: Boolean = false,
    val algo: String = "pos",
) {
    fun merge(json: JSONObject, warn: (String) -> Unit): Settings {
        var s = this
        if (json.has("level")) json.optInt("level").let { if (it in 1..3) s = s.copy(level = it) else warn("level $it") }
        if (json.has("jpeg_q")) json.optInt("jpeg_q").let { if (it in 1..100) s = s.copy(jpegQuality = it) else warn("jpeg_q $it") }
        if (json.has("fps")) json.optInt("fps").let { if (it in listOf(30, 15, 10)) s = s.copy(fps = it) else warn("fps $it") }
        if (json.has("res")) {
            when (val r = json.optString("res")) {
                "640x480" -> s = s.copy(width = 640, height = 480)
                "1280x720" -> s = s.copy(width = 1280, height = 720)
                "320x240" -> s = s.copy(width = 320, height = 240)
                else -> warn("res $r")
            }
        }
        if (json.has("detector")) {
            when (val d = json.optString("detector")) {
                in DETECTORS -> s = s.copy(detector = d)
                else -> warn("detector $d")
            }
        }
        if (json.has("phone_hr")) {
            if (json.opt("phone_hr") is Boolean) s = s.copy(phoneHr = json.getBoolean("phone_hr")) else warn("phone_hr")
        }
        if (json.has("algo")) {
            when (val a = json.optString("algo")) {
                "pos", "chrom" -> s = s.copy(algo = a)
                else -> warn("algo $a")
            }
        }
        return s
    }
}

/** Shown when the hub refuses this build (HTTP 426); the same words as R.string.app_too_old. */
const val OUTDATED_TEXT = "This app is too old for the hub. Update it."

/** The accepted config values for `detector`: MediaPipe Tasks (gpu, cpu) or the Qualcomm models on LiteRT (see Trackers). */
val DETECTORS = listOf("gpu", "cpu", "npu", "npu-w8a8", "qnn-gpu", "qnn-cpu")

/** Phone-side clock offset from time pings: the shortest round trip of the last 60 s wins. */
class PingClock {
    private val samples = ArrayDeque<LongArray>() // (when ms, round trip ns, offset ns)

    @Synchronized
    fun pong(tPhoneSend: Long, tHubRecv: Long, tHubSend: Long, tPhoneRecv: Long) {
        val offset = ((tHubRecv - tPhoneSend) + (tHubSend - tPhoneRecv)) / 2
        val rtt = (tPhoneRecv - tPhoneSend) - (tHubSend - tHubRecv)
        val now = System.currentTimeMillis()
        while (samples.isNotEmpty() && now - samples.first()[0] > 60_000) samples.removeFirst()
        samples.addLast(longArrayOf(now, rtt, offset))
    }

    /** (offset ns, round trip ns), or null before the first pong. */
    @Synchronized
    fun best(): Pair<Long, Long>? = samples.minByOrNull { it[1] }?.let { it[2] to it[1] }
}

/**
 * The frame link: one WebSocket to ws://<hub>:8080/ingest, reconnecting with back-off. Frames
 * wait in OkHttp's queue; when about a second's worth is waiting, new frames are dropped and
 * counted instead of building a backlog.
 */
class FrameLink(
    private val url: String,
    private val onState: (String) -> Unit,
    /** Paired: wss with this pin; the host name is not checked, the pin decides (PROTOCOL.md section 15). */
    tls: PinnedTls? = null,
    private val token: String? = null,
    /** The certificate did not match the pin: the link has stopped and will not retry. */
    private val onPinMismatch: () -> Unit = {},
    /** The `X-Rppg-Build` envelope sent with the handshake (PROTOCOL.md section 16). */
    private val buildHeader: String? = null,
) {
    private val client = OkHttpClient.Builder().pingInterval(10, TimeUnit.SECONDS).apply {
        if (tls != null) sslSocketFactory(tls.socketFactory, tls.trustManager).hostnameVerifier { _, _ -> true }
    }.build()
    private val timer = Executors.newSingleThreadScheduledExecutor()
    val clock = PingClock()
    val dropped = AtomicLong(0)
    val sentBytes = AtomicLong(0)

    @Volatile private var socket: WebSocket? = null

    @Volatile private var open = false

    @Volatile private var closed = false

    /** Monotonic ms (System.nanoTime based) of the last pong from the hub; 0 before the first. */
    @Volatile var lastPongMs = 0L
        private set
    private var backoffMs = 500L
    private var recentSizes = LongArray(30)
    private var recentIndex = 0

    val connected: Boolean get() = open

    /** The hub's last answer was 426: this build is older than it accepts. Retried every [OUTDATED_RETRY_MS]. */
    @Volatile var outdated = false
        private set

    fun start() {
        connect()
        timer.scheduleWithFixedDelay(::ping, 1, 5, TimeUnit.SECONDS)
    }

    private fun connect() {
        if (closed) return
        onState("connecting")
        val request = Request.Builder().url(url).apply {
            if (token != null) header("Authorization", "Bearer $token")
            if (buildHeader != null) header(BUILD_HEADER, buildHeader)
        }.build()
        socket = client.newWebSocket(request, listener)
    }

    private val listener = object : WebSocketListener() {
        override fun onOpen(webSocket: WebSocket, response: Response) {
            open = true
            outdated = false
            backoffMs = 500
            onState("connected")
        }

        override fun onMessage(webSocket: WebSocket, text: String) {
            val tRecv = wallNowNs()
            val j = runCatching { JSONObject(text) }.getOrNull() ?: return
            if (j.optString("type") == "pong") {
                clock.pong(j.getLong("t_phone_send"), j.getLong("t_hub_recv"), j.getLong("t_hub_send"), tRecv)
                lastPongMs = System.nanoTime() / 1_000_000
            }
        }

        override fun onClosed(webSocket: WebSocket, code: Int, reason: String) = lost("closed ($code)")

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
            outdated = response?.code == 426
            if (isPinMismatch(t)) {
                open = false
                closed = true // never retry, never fall back to plain
                onState("disconnected: $PIN_MISMATCH_TEXT")
                onPinMismatch()
            } else if (outdated) {
                lost(OUTDATED_TEXT, OUTDATED_RETRY_MS)
            } else if (response?.code == 401) {
                lost("hub refused the token (401): pair again")
            } else {
                lost(t.message ?: "failed")
            }
        }
    }

    /** [retryMs] replaces the back-off where trying again soon cannot help. */
    private fun lost(why: String, retryMs: Long? = null) {
        open = false
        if (closed) return
        onState("disconnected: $why")
        timer.schedule(::connect, retryMs ?: backoffMs, TimeUnit.MILLISECONDS)
        if (retryMs == null) backoffMs = minOf(backoffMs * 2, 5_000)
    }

    /** Sends one frame; returns false if it was dropped. */
    fun send(message: ByteArray): Boolean {
        val ws = socket
        recentSizes[recentIndex] = message.size.toLong()
        recentIndex = (recentIndex + 1) % recentSizes.size
        if (ws == null || !open || ws.queueSize() > recentSizes.sum()) {
            dropped.incrementAndGet()
            return false
        }
        val ok = ws.send(message.toByteString())
        if (ok) sentBytes.addAndGet(message.size.toLong()) else dropped.incrementAndGet()
        return ok
    }

    private fun ping() {
        val ws = socket ?: return
        if (!open) return
        val j = JSONObject().put("type", "ping").put("t_phone_send", wallNowNs())
        clock.best()?.let { (offset, rtt) -> j.put("offset_ns", offset).put("rtt_ns", rtt) }
        ws.send(j.toString())
    }

    fun close() {
        closed = true
        timer.shutdownNow()
        socket?.close(1000, "app closed")
        client.dispatcher.executorService.shutdown()
    }

    companion object {
        const val OUTDATED_RETRY_MS = 30_000L
    }
}

/**
 * The control link: MQTT for rppg/ctrl/config in and rppg/phone/health, status and log out.
 * Its last will marks the phone offline when it drops off.
 */
class ControlLink(
    /** `tcp://host:1883` (development) or `ssl://host:8883` (paired). */
    serverUri: String,
    private val user: String,
    private val password: String,
    private val onConfig: (JSONObject) -> Unit,
    private val onState: (String) -> Unit,
    /** rppg/ctrl/session commands (`start` restarts the phone-only heart rate). */
    private val onSession: (JSONObject) -> Unit = {},
    /** rppg/ctrl/phone commands (lock, unlock, detector, bench), PROTOCOL.md section 8 (proposed). */
    private val onCommand: (JSONObject) -> Unit = {},
    /** Paired: TLS pinned to the hub's certificate. */
    private val tls: PinnedTls? = null,
    private val onPinMismatch: () -> Unit = {},
    /** rppg/hub/hr: the hub's own estimate, for comparison on the Heart rate screen. */
    private val onHubHr: (JSONObject) -> Unit = {},
    /** rppg/ctrl/phone_pin (retained): the technician PIN hash, or `{"pin":null}`. */
    private val onPin: (JSONObject) -> Unit = {},
    /** rppg/ctrl/study: any study command (keeps the phone out of idle mode). */
    private val onStudy: (JSONObject) -> Unit = {},
) {
    private val client = MqttAsyncClient(serverUri, "rppg-phone", MemoryPersistence())

    @Volatile private var closed = false

    val connected: Boolean get() = client.isConnected

    /** Blocks until the first connection is up (or the link is closed): call it on its own thread. */
    fun start() {
        client.setCallback(object : MqttCallbackExtended {
            override fun connectComplete(reconnect: Boolean, serverURI: String) {
                onState("connected")
                client.publish(STATUS, "online".toByteArray(), 1, true)
                client.subscribe("rppg/ctrl/config", 1)
                client.subscribe("rppg/ctrl/session", 1)
                client.subscribe("rppg/ctrl/phone", 1)
                client.subscribe("rppg/hub/hr", 0)
                client.subscribe("rppg/ctrl/phone_pin", 1)
                client.subscribe("rppg/ctrl/study", 1)
            }

            override fun connectionLost(cause: Throwable?) {
                if (isPinMismatch(cause)) {
                    onState(PIN_MISMATCH_TEXT)
                    onPinMismatch()
                } else {
                    onState("lost: ${cause?.message}")
                }
            }

            override fun messageArrived(topic: String, message: MqttMessage) {
                if (topic == "rppg/ctrl/config") {
                    runCatching { JSONObject(String(message.payload)) }.onSuccess(onConfig)
                        .onFailure { log("warn", "config is not JSON") }
                } else if (topic == "rppg/ctrl/session") {
                    runCatching { JSONObject(String(message.payload)) }.onSuccess(onSession)
                } else if (topic == "rppg/hub/hr") {
                    runCatching { JSONObject(String(message.payload)) }.onSuccess(onHubHr)
                } else if (topic == "rppg/ctrl/phone_pin") {
                    runCatching { JSONObject(String(message.payload)) }.onSuccess(onPin)
                } else if (topic == "rppg/ctrl/study") {
                    runCatching { JSONObject(String(message.payload)) }.onSuccess(onStudy)
                } else if (topic == "rppg/ctrl/phone") {
                    runCatching { JSONObject(String(message.payload)) }.onSuccess(onCommand)
                        .onFailure { log("warn", "phone command is not JSON") }
                }
            }

            override fun deliveryComplete(token: IMqttDeliveryToken?) {}
        })
        val opts = MqttConnectOptions().apply {
            isAutomaticReconnect = true
            isCleanSession = true
            keepAliveInterval = 5
            connectionTimeout = 5
            setWill(STATUS, "offline".toByteArray(), 1, true)
            if (user.isNotEmpty()) userName = user
            if (this@ControlLink.password.isNotEmpty()) password = this@ControlLink.password.toCharArray()
            if (tls != null) {
                socketFactory = tls.socketFactory
                isHttpsHostnameVerificationEnabled = false // the pin replaces the host name check
            }
        }
        // The library reconnects by itself only after a first success; until then this loop retries,
        // or a phone that starts before its Wi-Fi is up would send frames but no status all day.
        var waitMs = 1_000L
        while (!closed && !client.isConnected) {
            onState("connecting")
            val error = runCatching {
                client.connect(opts).waitForCompletion(opts.connectionTimeout * 1000L + 1000)
            }.exceptionOrNull() ?: break
            if (closed || client.isConnected) break
            if (isPinMismatch(error)) {
                onState(PIN_MISMATCH_TEXT)
                onPinMismatch()
                return // never retry with another certificate
            }
            onState("failed: ${error.message}, retrying")
            Thread.sleep(waitMs)
            waitMs = minOf(waitMs * 2, 10_000)
        }
        if (closed) shutDown() // closed while the connection was being made
    }

    fun publish(topic: String, json: JSONObject, qos: Int = 0) {
        if (!client.isConnected) return
        runCatching { client.publish(topic, json.toString().toByteArray(), qos, false) }
            .onFailure { Log.w(TAG, "publish $topic: ${it.message}") }
    }

    fun log(level: String, msg: String) =
        publish("rppg/log", JSONObject().put("t", System.currentTimeMillis()).put("src", "phone").put("level", level).put("msg", msg))

    fun close() {
        closed = true
        shutDown()
    }

    private fun shutDown() {
        runCatching {
            if (client.isConnected) {
                client.publish(STATUS, "offline".toByteArray(), 1, true).waitForCompletion(1000)
                client.disconnect().waitForCompletion(1000)
            }
            client.close()
        }
    }

    companion object {
        const val STATUS = "rppg/phone/status"
        const val TAG = "rppg.mqtt"
    }
}
