package rppg.checkin

import org.json.JSONObject
import java.security.MessageDigest
import java.util.Base64
import javax.crypto.SecretKeyFactory
import javax.crypto.spec.PBEKeySpec

/**
 * The settings lock (PROTOCOL.md section 15.7). Pure Kotlin: times come in as arguments (wall clock
 * milliseconds), so tests need no clock.
 *
 * While the phone is paired only the Camera screen is reachable. A hub command or the technician
 * PIN unlocks it for a while; it locks itself again when the time is up. A phone that is not
 * paired is never locked (it has to pair first).
 */
class SettingsLock {
    @Volatile var paired = false

    /** Wall-clock ms at which the unlocked time ends; null: not unlocked. Not saved: a restart locks again. */
    @Volatile private var until: Long? = null

    fun locked(nowMs: Long): Boolean = paired && !(until?.let { nowMs < it } ?: false)

    /** The health field `unlocked_until`: null unless paired and unlocked. */
    fun unlockedUntil(nowMs: Long): Long? = if (paired) until?.takeIf { nowMs < it } else null

    /** Unlocks for `seconds` (at most [MAX_UNLOCK_S]); 0 or less locks now. */
    fun unlockFor(nowMs: Long, seconds: Long) {
        until = if (seconds <= 0) null else nowMs + minOf(seconds, MAX_UNLOCK_S) * 1000
    }

    fun lockNow() {
        until = null
    }

    companion object {
        const val MAX_UNLOCK_S = 3600L

        /** What a correct technician PIN buys. */
        const val PIN_UNLOCK_S = 300L

        /** The press-and-hold on the lock icon. */
        const val HOLD_MS = 15_000L

        /** The progress ring shows after this much of the hold. */
        const val RING_AFTER_MS = 2_000L
    }
}

/** The press-and-hold on the lock icon: when the ring shows and when it is done. */
object HoldProgress {
    /** 0..1 of the ring, or null while it is not shown yet (the first [SettingsLock.RING_AFTER_MS]). */
    fun ring(heldMs: Long): Float? {
        if (heldMs < SettingsLock.RING_AFTER_MS) return null
        val span = (SettingsLock.HOLD_MS - SettingsLock.RING_AFTER_MS).toFloat()
        return ((heldMs - SettingsLock.RING_AFTER_MS) / span).coerceIn(0f, 1f)
    }

    fun done(heldMs: Long): Boolean = heldMs >= SettingsLock.HOLD_MS
}

/**
 * Wrong-PIN counters. Five wrong PINs block the pad for 5 minutes; each further wrong PIN doubles
 * the block (10, 20, 40 minutes ...), up to a day. A right PIN clears everything. Saved in the
 * preferences so restarting the app does not reset them.
 */
data class PinLockout(val failures: Int = 0, val blockedUntilMs: Long = 0) {
    fun blockedForMs(nowMs: Long): Long = (blockedUntilMs - nowMs).coerceAtLeast(0)

    fun triesLeft(): Int = (FREE_TRIES - failures).coerceAtLeast(0)

    fun afterWrong(nowMs: Long): PinLockout {
        val n = failures + 1
        if (n < FREE_TRIES) return PinLockout(n, blockedUntilMs)
        val shift = (n - FREE_TRIES).coerceAtMost(16)
        val block = minOf(BASE_BLOCK_MS shl shift, MAX_BLOCK_MS)
        return PinLockout(n, nowMs + block)
    }

    companion object {
        const val FREE_TRIES = 5
        const val BASE_BLOCK_MS = 5 * 60_000L
        const val MAX_BLOCK_MS = 24 * 3600_000L
    }
}

/** The hub's salted PBKDF2-HMAC-SHA256 hash of the technician PIN (`rppg/ctrl/phone_pin`). */
class TechPin(val salt: ByteArray, val iterations: Int, val hash: ByteArray) {
    /** True when `pin` is the PIN. Compares in constant time. */
    fun verify(pin: String): Boolean {
        if (!validShape(pin)) return false
        return MessageDigest.isEqual(derive(pin, salt, iterations, hash.size), hash)
    }

    fun toJson(): JSONObject =
        JSONObject().put("salt", b64.encodeToString(salt)).put("iter", iterations).put("hash", b64.encodeToString(hash))

    companion object {
        private val b64 = Base64.getEncoder()
        const val MIN_DIGITS = 4
        const val MAX_DIGITS = 8
        const val MIN_ITER = 1_000
        const val MAX_ITER = 1_000_000

        fun validShape(pin: String) = pin.length in MIN_DIGITS..MAX_DIGITS && pin.all { it in '0'..'9' }

        fun derive(pin: String, salt: ByteArray, iterations: Int, bytes: Int): ByteArray =
            SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256")
                .generateSecret(PBEKeySpec(pin.toCharArray(), salt, iterations, bytes * 8)).encoded

        /** `{"salt":b64,"iter":n,"hash":b64}`; null for anything else. */
        fun fromJson(o: JSONObject?): TechPin? = runCatching {
            if (o == null) return null
            val d = Base64.getDecoder()
            val salt = d.decode(o.getString("salt"))
            val hash = d.decode(o.getString("hash"))
            val iter = o.getInt("iter")
            if (salt.isEmpty() || hash.size < 16 || iter !in MIN_ITER..MAX_ITER) null else TechPin(salt, iter, hash)
        }.getOrNull()

        /** A saved or received record from its JSON text. */
        fun parse(text: String?): TechPin? = runCatching { fromJson(JSONObject(text ?: return null)) }.getOrNull()
    }
}
