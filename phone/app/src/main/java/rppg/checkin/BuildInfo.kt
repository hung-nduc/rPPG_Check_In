package rppg.checkin

import android.content.res.AssetManager
import android.os.Build
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Base64
import java.util.Date
import java.util.Locale

/** The request header that carries the build envelope (docs/PROTOCOL.md section 16). */
const val BUILD_HEADER = "X-Rppg-Build"

/**
 * This app's build card, made into the asset build-card.json by the Gradle task `buildCard`.
 * `card` is the signed text and is passed on exactly as it is; `sig` is empty on an unsigned build.
 */
class BuildInfo(val card: String, val sig: String) {
    /** The `X-Rppg-Build` value: base64url without padding of the card, its signature and what runs it. */
    fun envelope(os: String, arch: String): String {
        val json = JSONObject().put("card", card).put("sig", sig).put("os", os).put("arch", arch)
        return Base64.getUrlEncoder().withoutPadding().encodeToString(json.toString().toByteArray())
    }

    /** The envelope with the operating system and processor of this phone. */
    fun envelope(): String = envelope("Android ${Build.VERSION.RELEASE}", arch(Build.SUPPORTED_ABIS))

    /** One line for the Setup screen: version, short commit, build time. */
    fun line(): String {
        val j = runCatching { JSONObject(card) }.getOrNull() ?: return "Build unknown"
        val commit = j.optString("commit").let { if (it.length == 40) it.take(7) else "unknown" }
        val dirty = if (j.optBoolean("dirty")) " with changes" else ""
        val built = j.optLong("built_ms").takeIf { it > 0 }
            ?.let { SimpleDateFormat("d MMM yyyy HH:mm", Locale.US).format(Date(it)) } ?: "time unknown"
        val unsigned = if (sig.isEmpty()) " · unsigned" else ""
        return "Version ${j.optString("version", "?")} · $commit$dirty · built $built$unsigned"
    }

    companion object {
        const val ASSET = "build-card.json"

        /** Reads `{"card": text, "sig": base64}`; anything else gives an empty, unsigned card. */
        fun parse(text: String): BuildInfo = runCatching {
            val j = JSONObject(text)
            BuildInfo(j.getString("card"), j.optString("sig"))
        }.getOrDefault(BuildInfo("", ""))

        fun load(assets: AssetManager): BuildInfo =
            parse(runCatching { assets.open(ASSET).bufferedReader().use { it.readText() } }.getOrDefault(""))

        /** The card's name for the first Android ABI it has one for, else the first ABI as it is. */
        fun arch(abis: Array<String>): String = abis.firstNotNullOfOrNull {
            when (it) {
                "arm64-v8a" -> "aarch64"
                "x86_64" -> "x86_64"
                else -> null
            }
        } ?: abis.firstOrNull() ?: "unknown"
    }
}
