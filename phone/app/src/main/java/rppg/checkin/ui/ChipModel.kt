package rppg.checkin.ui

/** Pure description of the status chips (no Android classes), so the rules can be unit tested. */
enum class ChipStyle { NEUTRAL, GREEN, AMBER, BLUE, ORANGE, RED, TEAL, GREY }

enum class ChipIcon { NONE, LOCK, DOT_GREEN, DOT_AMBER, DOT_RED, DOT_GREY }

data class ChipSpec(val text: String, val style: ChipStyle, val icon: ChipIcon = ChipIcon.NONE)

/** What the Camera screen's strip shows; filled by MainActivity once a second and on changes. */
data class CameraStatus(
    val paired: Boolean = false,
    val hubName: String = "",
    /** The development host (hub address field) shown when not paired. */
    val host: String = "",
    /** The hub refused this build as too old (HTTP 426). */
    val outdated: Boolean = false,
    /** Frame link open. */
    val frameConnected: Boolean = false,
    /** mDNS currently lists the paired hub. */
    val hubFound: Boolean = false,
    /** Round trip to the hub from the time pings, ms; null before the first pong. */
    val rttMs: Double? = null,
    val fps: Int = 0,
    val face: Boolean = false,
    val locked: Boolean = false,
    val detector: String = "gpu",
    val detectMs: Double = 0.0,
    val torchOn: Boolean = false,
    val level: Int = 1,
    /** `off`, `auto` or `forced` (StandaloneState.mode). */
    val standalone: String = "off",
    /** Idle mode (IdleState): the low frame rate is on purpose. */
    val idle: Boolean = false,
)

object StatusChips {
    /** The hub chip: green with a lock when paired and connected over TLS; amber when the paired hub is not there; grey when not paired. */
    fun hub(s: CameraStatus): ChipSpec = when {
        s.outdated -> ChipSpec("App too old", ChipStyle.AMBER)
        s.paired && s.frameConnected -> ChipSpec(s.hubName.ifEmpty { "Hub" }, ChipStyle.GREEN, ChipIcon.LOCK)
        s.paired && s.hubFound -> ChipSpec("${s.hubName.ifEmpty { "Hub" }} · connecting", ChipStyle.AMBER)
        s.paired -> ChipSpec("Hub not found", ChipStyle.AMBER)
        else -> ChipSpec("Not paired · ${s.host}", ChipStyle.GREY)
    }

    /** The grey text next to the hub chip: "TLS · 110 ms", "TLS", "plain", or null when the frame link is down. */
    fun delay(s: CameraStatus): String? {
        if (!s.frameConnected) return null
        val kind = if (s.paired) "TLS" else "plain"
        val ms = s.rttMs?.let { " · ${Math.round(it)} ms" } ?: ""
        return kind + ms
    }

    /** The processor chip: NPU blue, GPU orange, CPU grey, with the detector time. */
    fun processor(detector: String, detectMs: Double): ChipSpec {
        val (name, style) = when {
            detector.startsWith("npu") -> "NPU" to ChipStyle.BLUE
            detector.endsWith("gpu") -> "GPU" to ChipStyle.ORANGE
            else -> "CPU" to ChipStyle.GREY
        }
        val ms = if (detectMs > 0) " ${"%.1f".format(java.util.Locale.US, detectMs)} ms" else ""
        return ChipSpec(name + ms, style)
    }

    /** The chips under the hub row, in the mockup's order. */
    fun strip(s: CameraStatus): List<ChipSpec> = buildList {
        add(
            if (s.idle) {
                ChipSpec("Idle", ChipStyle.NEUTRAL, ChipIcon.DOT_GREY)
            } else {
                ChipSpec("${s.fps} fps", ChipStyle.NEUTRAL, if (s.fps >= 24) ChipIcon.DOT_GREEN else ChipIcon.DOT_AMBER)
            },
        )
        add(ChipSpec(if (s.face) "Face found" else "No face", ChipStyle.NEUTRAL, if (s.face) ChipIcon.DOT_GREEN else ChipIcon.DOT_AMBER))
        add(if (s.locked) ChipSpec("Exposure locked", ChipStyle.GREEN) else ChipSpec("Exposure unlocked", ChipStyle.AMBER))
        add(processor(s.detector, s.detectMs))
        add(if (s.torchOn) ChipSpec("Flash on", ChipStyle.AMBER) else ChipSpec("Flash off", ChipStyle.GREY))
        add(ChipSpec("L${s.level}", ChipStyle.GREY))
        when (s.standalone) {
            "auto" -> add(ChipSpec("Standalone · hub lost", ChipStyle.AMBER))
            "forced" -> add(ChipSpec("Standalone · forced", ChipStyle.AMBER))
        }
    }

    /** The tag on the picture: text and whether its dot is red (sending) or grey. */
    fun tag(s: CameraStatus): Pair<String, Boolean> = when {
        !s.frameConnected -> "Not connected" to false
        s.idle -> "Idle, waiting for a face" to false
        else -> "Sending to the hub" to true
    }
}
