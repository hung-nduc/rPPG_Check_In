package rppg.checkin

/**
 * Standalone mode (PROTOCOL.md section 12, proposed): decides `off`, `auto` or `forced`.
 * Pure Kotlin, no Android classes; all times are milliseconds on one monotonic clock.
 *
 * Signs of life from the hub on the frame link: a time-ping reply (pong), or the link being open.
 * An open link counts as contact for [openGraceMs] after the later of its opening and the last
 * pong, so a hub that stays silent on an open socket is also noticed (pings come every 5 s, so the
 * grace covers two missed ones). `auto` starts after [timeoutMs] without contact, and ends as soon
 * as contact returns.
 */
class StandaloneState(
    startMs: Long,
    private val timeoutMs: Long = 5_000,
    private val openGraceMs: Long = 15_000,
) {
    /**
     * The hub's `standalone` command. One of the two sources of `forced`; the other is [screenOpen].
     */
    @Volatile var forced = false

    /**
     * The Heart rate screen is open. Rule: the mode is `forced` while the screen is open OR the hub
     * has forced it. The two are independent, so leaving the screen never cancels a hub command and a
     * hub "off" does not end the measurement while the screen is still open.
     */
    @Volatile var screenOpen = false

    private var lastSign = startMs
    private var lastPong = Long.MIN_VALUE / 2
    private var openSince: Long? = null

    /** Call about once a second (and when anything changes); `lastPongMs` is the link's last pong time, or 0 for none. */
    @Synchronized
    fun observe(nowMs: Long, linkOpen: Boolean, lastPongMs: Long = 0) {
        if (lastPongMs > 0 && lastPongMs > lastPong) {
            lastPong = lastPongMs
            lastSign = maxOf(lastSign, lastPongMs)
        }
        if (linkOpen) {
            val since = openSince ?: nowMs.also { openSince = it }
            if (nowMs - maxOf(lastPong, since) <= openGraceMs) lastSign = nowMs
        } else {
            openSince = null
        }
    }

    /** `"off"`, `"auto"` (the hub was lost) or `"forced"`; the values of the health field `standalone`. */
    @Synchronized
    fun mode(nowMs: Long): String = when {
        forced || screenOpen -> "forced"
        nowMs - lastSign >= timeoutMs -> "auto"
        else -> "off"
    }

    companion object {
        /** The screen's mode line. */
        fun label(mode: String): String = when (mode) {
            "auto" -> "Standalone: hub not found"
            "forced" -> "Standalone (forced)"
            else -> ""
        }
    }
}

/** The hub address setting: a host name or an IPv4 address, with no scheme, port, path or spaces. */
object HubAddress {
    const val DEFAULT = "127.0.0.1"

    private val label = Regex("[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?")

    /** The trimmed address, or null if it is not a plain host name or IPv4 address. */
    fun validate(text: String?): String? {
        val h = text?.trim() ?: return null
        if (h.isEmpty() || h.length > 253 || h.endsWith(".") || h.startsWith(".")) return null
        val parts = h.split(".")
        if (!parts.all { label.matches(it) }) return null
        // All-numeric: it must be a real IPv4 address.
        if (parts.all { p -> p.all { it.isDigit() } }) {
            if (parts.size != 4 || parts.any { it.length > 3 || it.toInt() > 255 }) return null
        }
        return h
    }
}
