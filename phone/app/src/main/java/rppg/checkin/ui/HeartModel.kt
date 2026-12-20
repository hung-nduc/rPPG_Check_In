package rppg.checkin.ui

enum class HeartTone { GOOD, FAIR, WEAK }

/** What the Heart rate screen shows for one phone estimate. */
data class HeartView(
    /** The number in the ring: "72" or "--". */
    val big: String,
    /** Under the number: "beats per minute", "measuring 45 %", "weak signal", "starting". */
    val caption: String,
    val tone: HeartTone,
    /** Share of the ring drawn, 0 to 1 (the progress while measuring). */
    val fraction: Float,
    val qualityText: String,
    val chip: ChipStyle,
    /** An explanation under the chip ("No reading: ..."); empty for none. */
    val note: String,
    val detail: String,
    val faceLine: String,
)

object HeartModel {
    /**
     * The states, from the phone chain's last message:
     * (a) no final estimate yet (bpm null, not final): "Measuring... N %" from [progress], which counts only the
     *     current unbroken run of face frames; when it falls to 0 after having been above 0 ([prevProgress]):
     *     "Face lost, starting again";
     * (b) a final estimate whose bpm is null: amber "No reading: the face was lost too often in the last 15 s";
     * (c) bpm present but quality weak: "Weak signal" with "--";
     * (d) good or fair: the number.
     * [hasEstimate] is false until the chain has published anything; [isFinal] marks a real estimate
     * (as opposed to the once-a-second "waiting" message).
     */
    fun build(
        hasEstimate: Boolean,
        isFinal: Boolean,
        bpm: Double?,
        quality: String?,
        progress: Double,
        prevProgress: Double,
        snrDb: Double?,
        algo: String?,
        winS: Double?,
        face: Boolean,
        locked: Boolean,
    ): HeartView {
        val faceLine = (if (face) "Face found" else "No face found") + ", " + (if (locked) "exposure locked" else "exposure unlocked")
        val detail = listOfNotNull(
            snrDb?.let { "SNR ${"%.1f".format(java.util.Locale.US, it)} dB" },
            algo?.uppercase(),
            winS?.let { "${Math.round(it)} s window" },
        ).joinToString(" · ")
        fun v(big: String, cap: String, tone: HeartTone, frac: Float, q: String, chip: ChipStyle, note: String = "") =
            HeartView(big, cap, tone, frac, q, chip, note, detail, faceLine)
        if (!hasEstimate) return v("--", "starting", HeartTone.WEAK, 0f, "Starting", ChipStyle.GREY)
        if (bpm == null && (!isFinal || progress < 1.0)) {
            val p = progress.coerceIn(0.0, 1.0)
            if (p == 0.0 && prevProgress > 0.0) {
                return v("--", "face lost", HeartTone.WEAK, 0f, "Face lost, starting again", ChipStyle.GREY)
            }
            val pct = Math.round(p * 100)
            return v("--", "measuring $pct %", HeartTone.WEAK, p.toFloat(), "Measuring… $pct %", ChipStyle.GREY)
        }
        if (bpm == null) {
            return v(
                "--", "no reading", HeartTone.FAIR, 1f, "No reading", ChipStyle.AMBER,
                "No reading: the face was lost too often in the last 15 s",
            )
        }
        return when (quality) {
            "good" -> v(Math.round(bpm).toString(), "beats per minute", HeartTone.GOOD, 1f, "Good signal", ChipStyle.GREEN)
            "fair" -> v(Math.round(bpm).toString(), "beats per minute", HeartTone.FAIR, 1f, "Fair signal", ChipStyle.AMBER)
            // Debugging screen: the weak number is shown, marked as not reliable (the kiosk hides it).
            else -> v(Math.round(bpm).toString(), "weak, not reliable", HeartTone.WEAK, 1f, "Weak signal", ChipStyle.RED)
        }
    }

    /** The hub's number for comparison: (value text, caption). */
    fun hub(connected: Boolean, bpm: Double?, quality: String?, ageMs: Long): Pair<String, String> = when {
        !connected -> "--" to "hub not connected"
        bpm == null || ageMs > 5_000 -> "--" to "no reading yet"
        quality == "weak" -> "--" to "weak signal at the hub"
        else -> "%.1f".format(java.util.Locale.US, bpm) to "for comparison"
    }
}
