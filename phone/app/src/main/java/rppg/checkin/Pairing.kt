package rppg.checkin

import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.common.HybridBinarizer
import org.json.JSONObject
import java.net.URLDecoder
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocketFactory
import javax.net.ssl.TrustManager
import javax.net.ssl.X509TrustManager

/*
 * Discovery, pairing and pinned TLS, the phone side of PROTOCOL.md section 15. Everything in this
 * file runs on the JVM without Android classes so the unit tests cover it.
 */

/** The text of the kiosk's pairing QR code, PROTOCOL.md 15.4 item 3. */
data class QrPayload(val host: String, val port: Int, val hubId: String, val fingerprint: String, val code: String, val name: String)

object QrParser {
    private val fp = Regex("[0-9a-f]{64}")
    private val code = Regex("[0-9]{6}")
    private val hubId = Regex("[0-9a-f]{8}")
    private const val PREFIX = "rppg://pair?"

    /** The payload, or null for anything that is not exactly a version 1 pairing code. */
    fun parse(text: String?): QrPayload? {
        val t = text?.trim() ?: return null
        if (!t.startsWith(PREFIX) || t.length > 600) return null
        val q = HashMap<String, String>()
        for (part in t.substring(PREFIX.length).split("&")) {
            val i = part.indexOf('=')
            if (i <= 0) return null
            val key = part.substring(0, i)
            val value = runCatching { URLDecoder.decode(part.substring(i + 1), "UTF-8") }.getOrNull() ?: return null
            if (q.put(key, value) != null) return null // a repeated key is ambiguous
        }
        if (q["v"] != "1") return null
        val host = HubAddress.validate(q["h"]) ?: return null
        val port = q["p"]?.takeIf { s -> s.length in 1..5 && s.all { it.isDigit() } }?.toInt()?.takeIf { it in 1..65535 } ?: return null
        val id = q["id"]?.takeIf { hubId.matches(it) } ?: return null
        val f = q["fp"]?.takeIf { fp.matches(it) } ?: return null
        if (!id.let { f.startsWith(it) }) return null // the hub id is the first 8 characters of the fingerprint
        val c = q["c"]?.takeIf { code.matches(it) } ?: return null
        val name = (q["n"] ?: "").trim().take(64)
        return QrPayload(host, port, id, f, c, name)
    }
}

/** What the phone remembers about its hub after pairing; one JSON string in the preferences. */
data class HubPairing(
    val address: String,
    val port: Int,
    val hubId: String,
    val name: String,
    val fingerprint: String,
    val token: String,
    val deviceId: String,
    val mqttPort: Int,
    val mqttUser: String,
    val mqttPassword: String,
) {
    fun toJson(): String = JSONObject()
        .put("address", address).put("port", port).put("hub_id", hubId).put("name", name)
        .put("fp", fingerprint).put("token", token).put("device_id", deviceId)
        .put("mqtt_port", mqttPort).put("mqtt_user", mqttUser).put("mqtt_password", mqttPassword)
        .toString()

    val shortFingerprint: String get() = Fingerprint.short(fingerprint)

    companion object {
        const val PREF_KEY = "pairing"

        /** The stored pairing, or null if the text is missing or damaged. */
        fun fromJson(text: String?): HubPairing? {
            if (text.isNullOrEmpty()) return null
            return runCatching {
                val j = JSONObject(text)
                HubPairing(
                    address = HubAddress.validate(j.getString("address")) ?: return null,
                    port = j.getInt("port"),
                    hubId = j.getString("hub_id"),
                    name = j.optString("name"),
                    fingerprint = j.getString("fp").also { require(Fingerprint.isValid(it)) },
                    token = j.getString("token"),
                    deviceId = j.getString("device_id"),
                    mqttPort = j.getInt("mqtt_port"),
                    mqttUser = j.getString("mqtt_user"),
                    mqttPassword = j.getString("mqtt_password"),
                )
            }.getOrNull()
        }

        /**
         * The hub's answer to POST /api/pair (15.4 item 4). The fingerprint in the answer must be the
         * pinned one; a hub that names another identity is refused.
         */
        fun fromAnswer(json: String, address: String, port: Int, pinned: String): HubPairing? = runCatching {
            val j = JSONObject(json)
            if (j.optString("fp") != pinned) return null
            val mqtt = j.getJSONObject("mqtt")
            HubPairing(
                address = address,
                port = port,
                hubId = j.getString("hub_id").also { require(it.isNotEmpty()) },
                name = j.optString("hub_name"),
                fingerprint = pinned,
                token = j.getString("token").also { require(it.isNotEmpty()) },
                deviceId = j.getString("device_id"),
                mqttPort = mqtt.getInt("port"),
                mqttUser = mqtt.getString("user"),
                mqttPassword = mqtt.getString("password"),
            )
        }.getOrNull()
    }
}

/** Certificate fingerprints: SHA-256 of the DER bytes as 64 lowercase hex characters. */
object Fingerprint {
    private val valid = Regex("[0-9a-f]{64}")

    fun isValid(s: String) = valid.matches(s)

    fun hex(bytes: ByteArray): String = bytes.joinToString("") { "%02x".format(it.toInt() and 0xff) }

    fun of(cert: X509Certificate): String = hex(MessageDigest.getInstance("SHA-256").digest(cert.encoded))

    /** Constant-time comparison of two fingerprints. */
    fun matches(a: String, b: String): Boolean =
        MessageDigest.isEqual(a.lowercase().toByteArray(Charsets.UTF_8), b.lowercase().toByteArray(Charsets.UTF_8))

    /** "3fa2 c1d0": the first 8 characters in two groups, what the kiosk shows under the QR code. */
    fun short(fp: String): String = fp.take(8).chunked(4).joinToString(" ")
}

/** The certificate did not match the pin; connections must stop and never fall back to plain. */
class PinMismatchException(message: String) : CertificateException(message)

const val PIN_MISMATCH_TEXT = "Hub certificate does not match the pairing — pair again"

fun isPinMismatch(t: Throwable?): Boolean {
    var c = t
    var depth = 0
    while (c != null && depth++ < 10) {
        if (c is PinMismatchException) return true
        c = c.cause
    }
    return false
}

/**
 * Trust exactly one leaf certificate, named by its fingerprint. The chain, the CA and the host
 * name are not looked at: the hub's certificate is self-signed and may not name the address used.
 */
class PinnedTls(val fingerprint: String) {
    val trustManager = object : X509TrustManager {
        override fun checkClientTrusted(chain: Array<X509Certificate>?, authType: String?) =
            throw CertificateException("this phone does not accept client certificates")

        override fun checkServerTrusted(chain: Array<X509Certificate>?, authType: String?) {
            val leaf = chain?.firstOrNull() ?: throw PinMismatchException("no certificate")
            if (!Fingerprint.matches(Fingerprint.of(leaf), fingerprint)) throw PinMismatchException("fingerprint differs from the pin")
        }

        override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
    }

    val sslContext: SSLContext = SSLContext.getInstance("TLS").apply { init(null, arrayOf<TrustManager>(trustManager), null) }
    val socketFactory: SSLSocketFactory get() = sslContext.socketFactory

    companion object {
        /**
         * First use: connect, take the leaf certificate the hub shows, and close. Nothing is sent
         * over the connection; the user compares the short fingerprint by eye before it is pinned.
         */
        fun fetchLeaf(host: String, port: Int, timeoutMs: Int = 5000): X509Certificate {
            var seen: X509Certificate? = null
            val tm = object : X509TrustManager {
                override fun checkClientTrusted(chain: Array<X509Certificate>?, authType: String?) {}

                override fun checkServerTrusted(chain: Array<X509Certificate>?, authType: String?) {
                    seen = chain?.firstOrNull()
                }

                override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
            }
            val ctx = SSLContext.getInstance("TLS").apply { init(null, arrayOf<TrustManager>(tm), null) }
            val raw = java.net.Socket()
            raw.connect(java.net.InetSocketAddress(host, port), timeoutMs)
            raw.soTimeout = timeoutMs
            (ctx.socketFactory.createSocket(raw, host, port, true) as javax.net.ssl.SSLSocket).use { s ->
                s.startHandshake()
            }
            return seen ?: throw CertificateException("the hub showed no certificate")
        }
    }
}

/** What the pairing request and its failures look like (15.4 item 4). */
object PairWire {
    fun request(code: String, name: String, model: String, android: Int): String =
        JSONObject().put("code", code)
            .put("device", JSONObject().put("name", name).put("model", model).put("android", android))
            .toString()

    /** The phone's name for itself: "<model> kiosk". */
    fun deviceName(model: String) = "${model.trim().ifEmpty { "Android" }} kiosk"

    /** A plain sentence for an HTTP status from POST /api/pair. */
    fun errorFor(status: Int): String = when (status) {
        401 -> "Wrong code"
        429 -> "Too many wrong codes: pairing is closed. Open it again on the kiosk"
        403, 404, 409, 410, 423, 503 -> "Pairing is closed on the hub. Open it on the kiosk"
        else -> "The hub answered $status"
    }
}

/** A hub found by mDNS (15.3). */
data class FoundHub(val name: String, val host: String, val port: Int, val id: String, val pairOpen: Boolean)

object HubList {
    /** The paired hub's new address if mDNS found the same hub id elsewhere, else null. */
    fun addressUpdate(paired: HubPairing?, found: List<FoundHub>): String? {
        if (paired == null) return null
        val hit = found.firstOrNull { it.id == paired.hubId && it.host != paired.address } ?: return null
        return hit.host
    }

    /** The status line, "hubs: plutoniumhost (paired), laptop". */
    fun line(found: List<FoundHub>, paired: HubPairing?): String {
        if (found.isEmpty()) return "hubs: none found"
        return "hubs: " + found.joinToString(", ") { h ->
            h.name + if (paired != null && paired.hubId == h.id) " (paired)" else if (h.pairOpen) " (pairing open)" else ""
        }
    }
}

/** Reads a QR code from a bitmap's pixels (ARGB ints); zxing core only. */
object QrDecoder {
    private val hints = mapOf(
        DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
        DecodeHintType.TRY_HARDER to true,
    )

    fun decode(pixels: IntArray, width: Int, height: Int, inverted: Boolean = false): String? = try {
        val source = RGBLuminanceSource(width, height, pixels).let { if (inverted) it.invert() else it }
        val bitmap = BinaryBitmap(HybridBinarizer(source))
        MultiFormatReader().apply { setHints(hints) }.decodeWithState(bitmap).text
    } catch (e: com.google.zxing.ReaderException) {
        null
    }

    /** Normal first, then inverted (light code on a dark ground, or glare on a screen). */
    fun decodeEither(pixels: IntArray, width: Int, height: Int): String? =
        decode(pixels, width, height) ?: decode(pixels, width, height, inverted = true)
}
