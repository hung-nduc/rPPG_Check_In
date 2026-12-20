package rppg.checkin

/*
 * The pure parts of the QR scan screen: where the square is, which part of a camera frame lies
 * under it, and the states the screen goes through. No Android classes, so the unit tests cover it.
 */

/** A rectangle in view or frame coordinates. */
data class FRect(val left: Float, val top: Float, val right: Float, val bottom: Float) {
    val width: Float get() = right - left
    val height: Float get() = bottom - top
}

/** A rectangle of whole pixels in a frame; [right] and [bottom] are exclusive. */
data class IRect(val left: Int, val top: Int, val right: Int, val bottom: Int) {
    val width: Int get() = right - left
    val height: Int get() = bottom - top
}

object ScanGeometry {
    /** The square's side as a fraction of the shorter side of the screen. */
    const val SIDE_FRACTION = 0.65f

    /**
     * The alignment square on a [w] x [h] screen. Portrait: centred across, a little above the
     * middle (the status line sits below it). Landscape: on the left, text in a column on the right.
     */
    fun square(w: Float, h: Float): FRect {
        val side = minOf(w, h) * SIDE_FRACTION
        val cx: Float
        val cy: Float
        if (w > h) {
            cx = w * 0.34f
            cy = h / 2
        } else {
            cx = w / 2
            cy = h * 0.42f
        }
        return FRect(cx - side / 2, cy - side / 2, cx + side / 2, cy + side / 2)
    }

    /**
     * The part of the camera frame ([frameW] x [frameH], upright, never mirrored) that lies under
     * [square], given in the preview's own coordinates ([viewW] x [viewH]). The preview shows the
     * frame centred and scaled to fill (crops) or to fit; the front camera's preview is mirrored
     * left to right while the frame is not. Null if the square does not meet the frame.
     */
    fun mapToFrame(
        square: FRect,
        viewW: Float,
        viewH: Float,
        frameW: Int,
        frameH: Int,
        fill: Boolean,
        mirrored: Boolean,
    ): IRect? {
        if (viewW <= 0f || viewH <= 0f || frameW <= 0 || frameH <= 0) return null
        val sx = viewW / frameW
        val sy = viewH / frameH
        val scale = if (fill) maxOf(sx, sy) else minOf(sx, sy)
        val offX = (viewW - frameW * scale) / 2
        val offY = (viewH - frameH * scale) / 2
        var x0 = (square.left - offX) / scale
        var x1 = (square.right - offX) / scale
        if (mirrored) {
            val a = frameW - x1
            val b = frameW - x0
            x0 = a
            x1 = b
        }
        val y0 = (square.top - offY) / scale
        val y1 = (square.bottom - offY) / scale
        val l = x0.coerceIn(0f, frameW.toFloat()).toInt()
        val r = Math.ceil(x1.coerceIn(0f, frameW.toFloat()).toDouble()).toInt()
        val t = y0.coerceIn(0f, frameH.toFloat()).toInt()
        val b = Math.ceil(y1.coerceIn(0f, frameH.toFloat()).toDouble()).toInt()
        if (r - l < 8 || b - t < 8) return null
        return IRect(l, t, r, b)
    }
}

/** What the scan screen is doing. */
sealed interface ScanState {
    /** Searching; [note] is a short remark such as "not a kiosk pairing code". */
    data class Looking(val note: String = "") : ScanState

    /** A valid code was read and the pairing request is on its way. */
    object Pairing : ScanState

    data class Success(val hubName: String) : ScanState

    /** Pairing failed (wrong code, pairing closed, certificate mismatch ...); "Try again" is offered. */
    data class Failed(val message: String) : ScanState
}

sealed interface ScanEvent {
    /** A QR code was decoded; [valid] says whether it is a kiosk pairing code. */
    data class CodeRead(val valid: Boolean) : ScanEvent

    data class PairOk(val hubName: String) : ScanEvent

    data class PairFailed(val message: String) : ScanEvent

    object TryAgain : ScanEvent
}

object ScanFlow {
    const val NOT_KIOSK = "That QR code is not a kiosk pairing code"

    /** The next state; an event that does not fit the current state changes nothing. */
    fun next(state: ScanState, e: ScanEvent): ScanState = when (e) {
        is ScanEvent.CodeRead -> when (state) {
            is ScanState.Looking -> if (e.valid) ScanState.Pairing else ScanState.Looking(NOT_KIOSK)
            else -> state
        }
        is ScanEvent.PairOk -> if (state is ScanState.Pairing) ScanState.Success(e.hubName) else state
        is ScanEvent.PairFailed -> if (state is ScanState.Pairing) ScanState.Failed(e.message) else state
        ScanEvent.TryAgain -> if (state is ScanState.Failed) ScanState.Looking() else state
    }

    /** Frames are decoded only while looking. */
    fun accepting(state: ScanState) = state is ScanState.Looking

    fun showsTryAgain(state: ScanState) = state is ScanState.Failed

    fun status(state: ScanState): String = when (state) {
        is ScanState.Looking -> state.note.ifEmpty { "Looking for a code…" }
        ScanState.Pairing -> "Code found, pairing…"
        is ScanState.Success -> "Paired with ${state.hubName}"
        is ScanState.Failed -> state.message
    }
}
