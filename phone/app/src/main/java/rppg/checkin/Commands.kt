package rppg.checkin

import org.json.JSONArray
import org.json.JSONObject

/** A command on rppg/ctrl/phone (PROTOCOL.md section 8, proposed). */
sealed class PhoneCommand {
    object Lock : PhoneCommand()

    object Unlock : PhoneCommand()

    data class Detector(val value: String) : PhoneCommand()

    /** `frames`: how many camera frames the benchmark collects first (null: the default). */
    data class Bench(val frames: Int?) : PhoneCommand()

    /** `on` true forces standalone mode (PROTOCOL.md section 12); false ends the forcing. */
    data class Standalone(val on: Boolean) : PhoneCommand()

    /** The screen orientation setting (see ScreenRotation). */
    data class Rotation(val value: ScreenRotation) : PhoneCommand()

    /** The flash LED as a steady light. */
    data class Torch(val on: Boolean) : PhoneCommand()

    /** `{"unlock_s":300}`: unlock the settings for that many seconds (capped at an hour); 0 locks now. */
    data class SettingsUnlock(val seconds: Long) : PhoneCommand()

    /** Anything the phone cannot act on; `msg` goes back in the ack. */
    data class Invalid(val cmd: String, val msg: String) : PhoneCommand()

    companion object {
        const val MAX_BENCH_FRAMES = 120

        fun parse(json: JSONObject): PhoneCommand {
            if (json.has("unlock_s") && !json.has("cmd")) {
                val n = json.opt("unlock_s")
                val s = (n as? Number)?.takeIf { it.toDouble() == it.toLong().toDouble() }?.toLong()
                return if (s != null && s >= 0) {
                    SettingsUnlock(minOf(s, SettingsLock.MAX_UNLOCK_S))
                } else {
                    Invalid("unlock_s", "unlock_s must be a whole number of seconds, 0 or more")
                }
            }
            val cmd = json.optString("cmd")
            return when (cmd) {
                "lock" -> Lock
                "unlock" -> Unlock
                "detector" -> {
                    val v = json.optString("value")
                    if (v in DETECTORS) Detector(v) else Invalid(cmd, "unknown detector '$v'")
                }
                "bench" -> {
                    if (!json.has("frames")) {
                        Bench(null)
                    } else {
                        val n = json.optInt("frames", -1)
                        if (n in 1..MAX_BENCH_FRAMES) Bench(n) else Invalid(cmd, "frames must be 1..$MAX_BENCH_FRAMES")
                    }
                }
                "standalone" -> {
                    val on = json.opt("on")
                    if (on is Boolean) Standalone(on) else Invalid(cmd, "on must be true or false")
                }
                "torch" -> {
                    val on = json.opt("on")
                    if (on is Boolean) Torch(on) else Invalid(cmd, "on must be true or false")
                }
                "rotation" -> {
                    val v = json.optString("value")
                    ScreenRotation.parse(v)?.let { Rotation(it) }
                        ?: Invalid(cmd, "unknown rotation '$v', use landscape, portrait, reverse_landscape, reverse_portrait or auto")
                }
                else -> Invalid(cmd, "unknown command '$cmd'")
            }
        }
    }
}

/** Payload builders for rppg/phone/ack and rppg/phone/bench. */
object PhoneReplies {
    fun ack(t: Long, cmd: String, ok: Boolean, msg: String): JSONObject =
        JSONObject().put("t", t).put("cmd", cmd).put("ok", ok).put("msg", msg)

    /** `rows` only on state "done"; `msg` only on "failed". */
    fun bench(t: Long, state: String, progress: Double, rows: JSONArray? = null, msg: String? = null): JSONObject =
        JSONObject().put("t", t).put("state", state).put("progress", "%.3f".format(progress.coerceIn(0.0, 1.0)).toDouble()).apply {
            if (rows != null) put("rows", rows)
            if (msg != null) put("msg", msg)
        }
}

/** Which phone this is, so results from different phones can be compared. */
object DeviceInfo {
    val device: String = android.os.Build.MODEL

    val soc: String =
        if (android.os.Build.VERSION.SDK_INT >= 31) android.os.Build.SOC_MODEL else android.os.Build.HARDWARE

    val sdk: Int = android.os.Build.VERSION.SDK_INT
}

/** bench.csv lines as JSON rows with the same column names. */
object BenchCsv {
    /** Splits one CSV line (double quotes around fields that hold commas; no escaped quotes). */
    fun split(line: String): List<String> {
        val out = ArrayList<String>()
        val cur = StringBuilder()
        var quoted = false
        for (c in line) {
            when {
                c == '"' -> quoted = !quoted
                c == ',' && !quoted -> {
                    out += cur.toString()
                    cur.setLength(0)
                }
                else -> cur.append(c)
            }
        }
        out += cur.toString()
        return out
    }

    /** Empty cells become null, numbers numbers, the rest strings. */
    fun toJson(header: List<String>, line: String): JSONObject {
        val cells = split(line)
        val o = JSONObject()
        header.forEachIndexed { i, name ->
            val c = cells.getOrElse(i) { "" }
            val n = c.toDoubleOrNull()
            o.put(name, if (c.isEmpty()) JSONObject.NULL else n ?: c)
        }
        return o
    }
}
