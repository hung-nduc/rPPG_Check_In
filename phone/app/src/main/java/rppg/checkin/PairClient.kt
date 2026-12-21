package rppg.checkin

import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.util.concurrent.TimeUnit

/** The result of POST /api/pair. */
sealed class PairResult {
    data class Ok(val pairing: HubPairing, val pin: TechPin? = null) : PairResult()

    data class Failed(val message: String) : PairResult()
}

/** Blocking; call off the main thread. Only a certificate with fingerprint [fingerprint] is accepted. */
object PairClient {
    fun pair(host: String, port: Int, fingerprint: String, code: String, model: String, sdk: Int): PairResult {
        val tls = PinnedTls(fingerprint)
        val client = OkHttpClient.Builder()
            .sslSocketFactory(tls.socketFactory, tls.trustManager)
            .hostnameVerifier { _, _ -> true } // the pin replaces the host name check
            .connectTimeout(5, TimeUnit.SECONDS)
            .readTimeout(10, TimeUnit.SECONDS)
            .build()
        val body = PairWire.request(code, PairWire.deviceName(model), model, sdk).toRequestBody("application/json".toMediaType())
        val request = Request.Builder().url("https://$host:$port/api/pair").post(body).build()
        return try {
            client.newCall(request).execute().use { r ->
                val text = r.body.string()
                if (!r.isSuccessful) return PairResult.Failed(PairWire.errorFor(r.code))
                val pairing = HubPairing.fromAnswer(text, host, port, fingerprint)
                    ?: return PairResult.Failed("The hub's answer was not understood, or named another certificate")
                PairResult.Ok(pairing, TechPin.fromPairAnswer(text))
            }
        } catch (e: Exception) {
            if (isPinMismatch(e)) PairResult.Failed(PIN_MISMATCH_TEXT) else PairResult.Failed("Cannot reach the hub: ${e.message ?: e.javaClass.simpleName}")
        } finally {
            client.dispatcher.executorService.shutdown()
            client.connectionPool.evictAll()
        }
    }
}
