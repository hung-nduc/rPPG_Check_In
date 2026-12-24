package rppg.checkin.ui

import android.content.Context
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView

/**
 * The Camera screen: the status strip (hub, delay, chips), the picture area ([slot], over which
 * the activity places the camera view) with its "Sending to the hub" tag. No settings here; everything adjustable is in Setup. In
 * landscape the strip becomes a column on the right.
 */
class CameraScreen(context: Context) : LinearLayout(context) {
    /** The picture area; stays transparent. */
    val slot = FrameLayout(context)

    private val hubChip = TextView(context)
    private val delayText = muted(context)
    private val hubRow = LinearLayout(context)
    private val flow = FlowLayout(context)
    private val strip = LinearLayout(context).apply { orientation = VERTICAL }
    private val hint = muted(context, HINT_OPEN).apply { gravity = Gravity.CENTER }
    private val side = LinearLayout(context).apply { orientation = VERTICAL }
    private val spacer = View(context)

    /** The lock icon (press and hold 15 s for the PIN pad), shown while the settings are locked. */
    val lockButton = LockButton(context).apply { visibility = View.GONE }
    private val lockHint = TextView(context)
    private var locked = false

    private val sendTag = TextView(context)
    private val notice = TextView(context)
    private var landscape: Boolean? = null
    private var lastStatus: CameraStatus? = null

    init {
        val c = context
        hubRow.addView(hubChip, LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
        hubRow.addView(delayText, LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
        strip.addView(hubRow, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        strip.addView(flow, LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = c.dp(8) })

        val top = LinearLayout(c).apply {
            orientation = VERTICAL
            addView(sendTag, LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = c.dp(8) })
        }
        slot.addView(top, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.TOP).apply { setMargins(c.dp(12), c.dp(12), c.dp(12), 0) })
        slot.addView(lockButton, FrameLayout.LayoutParams(c.dp(48), c.dp(48), Gravity.TOP or Gravity.END).apply { setMargins(0, c.dp(12), c.dp(12), 0) })
        lockHint.apply {
            textSize = 13f
            setTextColor(0xFFFFFFFF.toInt())
            background = roundRect(c, Palette.SCRIM, 12)
            setPadding(c.dp(12), c.dp(8), c.dp(12), c.dp(8))
            visibility = View.GONE
        }
        slot.addView(lockHint, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.TOP or Gravity.END).apply { setMargins(c.dp(12), c.dp(66), c.dp(12), 0) })
        lockButton.onRelease = { _ -> flashLockHint("Hold the lock for 15 seconds for technician access") }
        notice.apply {
            textSize = 13f
            setTextColor(0xFFFFFFFF.toInt())
            background = roundRect(c, Palette.SCRIM, 12)
            setPadding(c.dp(12), c.dp(8), c.dp(12), c.dp(8))
            visibility = View.GONE
        }
        slot.addView(
            notice,
            FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL).apply { setMargins(c.dp(12), 0, c.dp(12), c.dp(12)) },
        )
        setLandscape(false)
        show(CameraStatus())
    }

    fun setLandscape(land: Boolean) {
        if (landscape == land) return
        landscape = land
        val c = context
        removeAllViews()
        side.removeAllViews()
        (strip.parent as? ViewGroup)?.removeView(strip)
        (hint.parent as? ViewGroup)?.removeView(hint)
        flow.stacked = land
        hubRow.orientation = if (land) VERTICAL else HORIZONTAL
        hubRow.gravity = if (land) Gravity.START else Gravity.CENTER_VERTICAL
        delayText.layoutParams = LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
            marginStart = if (land) 0 else c.dp(10)
            topMargin = if (land) c.dp(6) else 0
        }
        if (!land) {
            orientation = VERTICAL
            strip.setPadding(c.dp(14), c.dp(10), c.dp(14), c.dp(12))
            hint.setPadding(c.dp(14), c.dp(8), c.dp(14), c.dp(8))
            hint.gravity = Gravity.CENTER
            addView(strip, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            addView(slot, LayoutParams(MATCH_PARENT, 0, 1f))
            addView(hint, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        } else {
            orientation = HORIZONTAL
            strip.setPadding(0, 0, 0, 0)
            hint.setPadding(0, 0, 0, 0)
            hint.gravity = Gravity.START
            side.setPadding(c.dp(12), c.dp(14), c.dp(12), c.dp(14))
            side.addView(strip, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            side.addView(spacer, LayoutParams(MATCH_PARENT, 0, 1f))
            side.addView(hint, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            addView(slot, LayoutParams(0, MATCH_PARENT, 1f))
            addView(side, LayoutParams(c.dp(230), MATCH_PARENT))
        }
    }

    /** Fills the strip and the sendTag; skips the work when nothing changed. */
    fun show(s: CameraStatus) {
        if (s == lastStatus) return
        lastStatus = s
        Chips.apply(hubChip, StatusChips.hub(s))
        val delay = StatusChips.delay(s)
        delayText.text = delay ?: ""
        delayText.visibility = if (delay == null) View.GONE else View.VISIBLE
        flow.removeAllViews()
        for (spec in StatusChips.strip(s)) flow.addView(Chips.make(context, spec))
        val (text, red) = StatusChips.tag(s)
        Chips.apply(sendTag, ChipSpec(text, ChipStyle.NEUTRAL, if (red) ChipIcon.DOT_RED else ChipIcon.DOT_GREY), background = Palette.SCRIM)
    }

    /** The lock icon and the hint line follow the lock. */
    fun showLock(on: Boolean) {
        locked = on
        lockButton.visibility = if (on) View.VISIBLE else View.GONE
        if (!on) lockHint.visibility = View.GONE
        hint.text = if (on) "Settings are locked. A technician unlocks them from the hub's Devices page." else HINT_OPEN
    }

    /** A short message under the lock icon; it fades out by itself. */
    fun flashLockHint(text: String) {
        lockHint.text = text
        lockHint.visibility = View.VISIBLE
        lockHint.removeCallbacks(hideHint)
        lockHint.postDelayed(hideHint, 3500)
    }

    private val hideHint = Runnable { lockHint.visibility = View.GONE }

    /** A pairing or benchmark message over the picture; empty hides it. */
    fun showNotice(text: String) {
        if (notice.text.toString() == text) return
        notice.text = text
        notice.visibility = if (text.isEmpty()) View.GONE else View.VISIBLE
    }

    private companion object {
        const val HINT_OPEN = "Kiosk use: nothing to tap here. Settings are in Setup."
    }
}
