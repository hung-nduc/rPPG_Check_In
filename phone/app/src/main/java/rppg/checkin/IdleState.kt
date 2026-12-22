package rppg.checkin

/**
 * Idle mode (PROTOCOL.md section 8, proposed): less heat and power when nobody is there.
 * Pure Kotlin, no Android classes; all times are milliseconds on one monotonic clock.
 *
 * Idle starts after [afterMs] without a reason to be awake and ends at once on one. It never starts
 * while a session runs, within [studyHoldMs] of a study command (the hub does not forward a study's
 * start as a session command) or while blocked; blocked time does not count towards [afterMs].
 * Any thread; [onChange] is called under the lock, so it must only hand the news on.
 */
class IdleState(
    startMs: Long,
    private val afterMs: Long = 120_000,
    private val studyHoldMs: Long = 30 * 60_000,
    private val onChange: (Boolean) -> Unit = {},
) {
    @Volatile var idle = false
        private set

    private var quietSince = startMs
    private var studyUntil = Long.MIN_VALUE
    private var session = false
    private var blocked = false

    /** A face, a touch or key, or a hub command. */
    @Synchronized
    fun wake(nowMs: Long) {
        quietSince = maxOf(quietSince, nowMs)
        change(false)
    }

    /** `start` (running) or `stop` on rppg/ctrl/session. */
    @Synchronized
    fun onSession(running: Boolean, nowMs: Long) {
        session = running
        wake(nowMs)
    }

    /** Any message on rppg/ctrl/study. */
    @Synchronized
    fun onStudy(nowMs: Long) {
        studyUntil = nowMs + studyHoldMs
        wake(nowMs)
    }

    /** Another screen, the QR scan, a benchmark or forced standalone mode; call on changes and about once a second. */
    @Synchronized
    fun setBlocked(on: Boolean, nowMs: Long) {
        if (on || blocked) wake(nowMs)
        blocked = on
    }

    /** Call about once a second: starts idle when its time has come. */
    @Synchronized
    fun update(nowMs: Long) {
        if (!session && !blocked && nowMs >= studyUntil && nowMs - quietSince >= afterMs) change(true)
    }

    /** The shortest time between two kept camera frames at the configured [fps]; 0 keeps them all. */
    fun frameGapNs(fps: Int): Long = when {
        idle -> IDLE_FRAME_GAP_NS
        fps < 30 -> 1_000_000_000L / fps * 9 / 10
        else -> 0
    }

    private fun change(to: Boolean) {
        if (idle == to) return
        idle = to
        onChange(to)
    }

    companion object {
        /** One frame per 500 ms, less a margin for the jitter of the camera's time stamps. */
        const val IDLE_FRAME_GAP_NS = 490_000_000L
    }
}
