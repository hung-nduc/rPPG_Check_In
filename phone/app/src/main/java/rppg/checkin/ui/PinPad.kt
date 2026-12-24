package rppg.checkin.ui

import android.content.Context
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.Button
import android.widget.LinearLayout
import rppg.checkin.TechPin

/** What the pad can do right now. */
sealed class PinPadState {
    /** The hub has not sent a PIN hash (none set, or the phone has not been connected since). */
    data class NoPin(val waitHint: Boolean = false) : PinPadState()

    /** Too many wrong PINs; this many ms to wait. */
    data class Blocked(val ms: Long) : PinPadState()

    /** Open for a try; `triesLeft` 0 means the next wrong PIN blocks for longer. */
    data class Ready(val triesLeft: Int) : PinPadState()
}

enum class PinAttempt { RIGHT, WRONG, REFUSED }

/** The pad's link to the activity, which owns the hash, the counters and the lock. */
interface PinHost {
    fun state(): PinPadState

    fun attempt(pin: String): PinAttempt
}

/** The technician PIN pad: dots, a 3 x 4 keypad, Cancel. Shown in a dialog by the activity. */
class PinPad(context: Context, private val host: PinHost, private val close: () -> Unit) : LinearLayout(context) {
    private val dots = label(context, "", 26f, Palette.TEXT).apply { gravity = Gravity.CENTER }
    private val message = label(context, "", 14f, Palette.MUTED).apply { gravity = Gravity.CENTER }
    private val keys = ArrayList<Button>()
    private val ok = mockButton(context, "OK", Palette.BLUE, 0xFFFFFFFF.toInt())
    private val pad = LinearLayout(context).apply { orientation = VERTICAL }
    private var entered = ""
    private var note = ""

    private val every = object : Runnable {
        override fun run() {
            refresh()
            postDelayed(this, 500)
        }
    }

    init {
        val c = context
        orientation = VERTICAL
        setPadding(c.dp(20), c.dp(18), c.dp(20), c.dp(14))
        background = roundRect(c, Palette.CARD, 16)
        addView(label(c, "Technician PIN", 18f, bold = true).apply { gravity = Gravity.CENTER }, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        addView(dots, LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = c.dp(10) })
        addView(message, LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = c.dp(4); bottomMargin = c.dp(8) })
        val rows = listOf(listOf("1", "2", "3"), listOf("4", "5", "6"), listOf("7", "8", "9"), listOf("<", "0", "OK"))
        for (r in rows) {
            val row = LinearLayout(c).apply { orientation = HORIZONTAL }
            for (k in r) {
                val b = when (k) {
                    "OK" -> ok.apply { setOnClickListener { submit() } }
                    "<" -> mockButton(c, "\u232B").apply { setOnClickListener { erase() } }
                    else -> mockButton(c, k).apply { textSize = 18f; setOnClickListener { type(k) } }
                }
                keys += b
                row.addView(b, LayoutParams(0, c.dp(52), 1f).apply { setMargins(c.dp(4), c.dp(4), c.dp(4), c.dp(4)) })
            }
            pad.addView(row, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        }
        addView(pad, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        addView(
            mockButton(c, "Cancel").apply { setOnClickListener { close() } },
            LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = c.dp(8) },
        )
        refresh()
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        post(every)
    }

    override fun onDetachedFromWindow() {
        removeCallbacks(every)
        super.onDetachedFromWindow()
    }

    private fun type(d: String) {
        if (entered.length < TechPin.MAX_DIGITS) entered += d
        note = ""
        refresh()
    }

    private fun erase() {
        entered = entered.dropLast(1)
        note = ""
        refresh()
    }

    private fun submit() {
        if (entered.length < TechPin.MIN_DIGITS) return
        val pin = entered
        entered = ""
        when (host.attempt(pin)) {
            PinAttempt.RIGHT -> close()
            PinAttempt.WRONG -> note = "Wrong PIN."
            PinAttempt.REFUSED -> note = ""
        }
        refresh()
    }

    private fun refresh() {
        dots.text = if (entered.isEmpty()) "\u2013" else "\u25CF ".repeat(entered.length).trim()
        val st = host.state()
        val usable = st is PinPadState.Ready
        pad.visibility = if (st is PinPadState.NoPin) View.GONE else View.VISIBLE
        dots.visibility = if (st is PinPadState.NoPin) View.GONE else View.VISIBLE
        for (k in keys) k.isEnabled = usable
        ok.isEnabled = usable && entered.length >= TechPin.MIN_DIGITS
        message.setTextColor(if (usable && note.isEmpty()) Palette.MUTED else Palette.SOFT_RED)
        message.text = when (st) {
            is PinPadState.NoPin -> "No technician PIN set. Unlock from the Devices page." +
                if (st.waitHint) " If the hub stays unreachable for 2 minutes, holding again lets you forget it." else ""
            is PinPadState.Blocked -> "Too many wrong PINs. Try again in ${PinText.wait(st.ms)}."
            is PinPadState.Ready -> when {
                note.isNotEmpty() && st.triesLeft > 0 -> "$note ${st.triesLeft} ${if (st.triesLeft == 1) "try" else "tries"} left."
                note.isNotEmpty() -> "$note The next wrong PIN blocks for longer."
                else -> "Type the PIN, then OK (unlocks for 5 minutes)"
            }
        }
    }
}

/** Text helpers kept apart from the views so tests can reach them. */
object PinText {
    /** `4:32` for 272 s; rounds up so the count never shows 0:00 while blocked. */
    fun wait(ms: Long): String {
        val s = (ms + 999) / 1000
        return if (s >= 3600) "${s / 3600} h ${(s % 3600) / 60} min" else "%d:%02d".format(s / 60, s % 60)
    }
}
