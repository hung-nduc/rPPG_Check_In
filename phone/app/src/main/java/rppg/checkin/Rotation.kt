package rppg.checkin

/**
 * The app's screen orientation setting (PROTOCOL.md `rotation` command and health field).
 * [orientation] is the matching ActivityInfo.SCREEN_ORIENTATION_* constant, kept here as a plain
 * number so the parsing can be tested without Android.
 */
enum class ScreenRotation(val value: String, val orientation: Int, val label: String) {
    LANDSCAPE("landscape", 0, "Landscape"), // SCREEN_ORIENTATION_LANDSCAPE
    PORTRAIT("portrait", 1, "Portrait"), // SCREEN_ORIENTATION_PORTRAIT
    REVERSE_LANDSCAPE("reverse_landscape", 8, "Landscape (flipped)"), // SCREEN_ORIENTATION_REVERSE_LANDSCAPE
    REVERSE_PORTRAIT("reverse_portrait", 9, "Portrait (flipped)"), // SCREEN_ORIENTATION_REVERSE_PORTRAIT
    AUTO("auto", 10, "Auto"), // SCREEN_ORIENTATION_FULL_SENSOR
    ;

    /** The next choice for the Rotation button, wrapping round. */
    fun next(): ScreenRotation = entries[(ordinal + 1) % entries.size]

    companion object {
        val DEFAULT = LANDSCAPE

        /** The setting for [text] (exact lower-case value), or null if it is not one of the five. */
        fun parse(text: String?): ScreenRotation? = entries.firstOrNull { it.value == text }
    }
}

object RotationMath {
    /** Surface.ROTATION_0..3 (0, 1, 2, 3) kept in range; anything else counts as ROTATION_0. */
    fun targetRotation(surfaceRotation: Int): Int = if (surfaceRotation in 0..3) surfaceRotation else 0

    /** Size of the upright image after turning a raw [w] x [h] image by [rotationDegrees] (a multiple of 90). */
    fun uprightSize(w: Int, h: Int, rotationDegrees: Int): Pair<Int, Int> =
        if (Math.floorMod(rotationDegrees, 180) == 90) Pair(h, w) else Pair(w, h)
}
