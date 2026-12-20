package rppg.checkin.ui

import android.content.Context
import android.text.format.DateFormat
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import rppg.checkin.FoundHub
import rppg.checkin.HubPairing
import rppg.checkin.ScreenRotation
import java.util.Date

/** What the Setup screen asks of the activity. */
interface SetupActions {
    fun scanQr()

    fun enterCode()

    fun unpair()

    fun setFront(front: Boolean)

    fun setRotation(r: ScreenRotation)

    fun setFlash(on: Boolean)

    fun setLock(on: Boolean)

    fun setDetector(choice: DetectorChoice)

    fun connect()

    fun benchmark()

    fun copyHealth()

    fun lockNow()
}

/** Everything the HUB card shows. */
data class HubCardState(
    val pairing: HubPairing?,
    val pairedAtMs: Long,
    val frameConnected: Boolean,
    val mqttConnected: Boolean,
    val found: List<FoundHub>,
    val note: String,
)

/** The Setup screen: HUB, CAMERA, FACE DETECTION and DEVELOPER cards in one scrolling column. */
class SetupScreen(context: Context, private val actions: SetupActions) : ScrollView(context) {
    // SETTINGS LOCK (only while paired and unlocked)
    private val lockCard = Card(context, "SETTINGS LOCK")
    private val lockLine = muted(context)

    // HUB
    private val hubIcon = ImageView(context)
    private val hubName = label(context, "", 16f, bold = true)
    private val hubLine1 = muted(context)
    private val hubLine2 = muted(context)
    private val hubNote = label(context, "", 13f, Palette.AMBER)
    private val unpairButton = mockButton(context, "Unpair", fg = Palette.SOFT_RED, outline = Palette.RED)
    private val foundBox = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
    private var foundKey = ""

    // CAMERA
    private val cameraSeg = Segmented(context, listOf("Back", "Front")) { actions.setFront(it == 1) }
    private val rotationSeg = Segmented(context, ScreenRotation.entries.map { shortLabel(it) }) { actions.setRotation(ScreenRotation.entries[it]) }
    private val flashRow = SwitchRow(context, "Flash", "Steady light; changes the lighting of a study") { actions.setFlash(it) }
    private val lockRow = SwitchRow(context, "Lock exposure and white balance", "Keep on while measuring") { actions.setLock(it) }

    // FACE DETECTION
    private var choice = DetectorChoice.parse("gpu")
    private val processorSeg = Segmented(context, Processor.entries.map { it.label }) { pickProcessor(it) }
    private val modelSeg = Segmented(context, DetectorModel.entries.map { it.label }) { pickModel(it) }
    private val nowLine = muted(context)

    // DEVELOPER
    private val hostField = LabeledField(context, "Hub address", "127.0.0.1")
    private val passwordField = LabeledField(context, "MQTT password", "MQTT password", password = true)
    private val details = label(context, "", 11f, Palette.MUTED).apply { typeface = android.graphics.Typeface.MONOSPACE }
    private val info = muted(context)
    private var devPaired: Boolean? = null

    /** The development hub address field (used when not paired). */
    val hostEdit get() = hostField.edit

    /** The development MQTT password field. */
    val passwordEdit get() = passwordField.edit

    init {
        val c = context
        isVerticalScrollBarEnabled = false
        val col = LinearLayout(c).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(c.dp(14), c.dp(8), c.dp(14), c.dp(14))
        }
        fun gap() = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = c.dp(12) }
        col.addView(label(c, "Setup", 22f, bold = true).apply { setPadding(c.dp(2), c.dp(4), c.dp(2), c.dp(4)) })

        // SETTINGS LOCK
        lockCard.add(lockLine)
        lockCard.add(mockButton(c, "Lock now", Palette.BLUE, 0xFFFFFFFF.toInt()).apply { setOnClickListener { actions.lockNow() } }, 10)
        lockCard.visibility = View.GONE
        col.addView(lockCard, gap())

        // HUB
        val hub = Card(c, "HUB")
        val head = LinearLayout(c).apply {
            orientation = LinearLayout.HORIZONTAL
            addView(
                hubIcon.apply { setPadding(c.dp(8), c.dp(8), c.dp(8), c.dp(8)) },
                LinearLayout.LayoutParams(c.dp(38), c.dp(38)),
            )
            addView(
                LinearLayout(c).apply {
                    orientation = LinearLayout.VERTICAL
                    addView(hubName)
                    addView(hubLine1, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = c.dp(3) })
                    addView(hubLine2, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = c.dp(3) })
                },
                LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = c.dp(12) },
            )
        }
        hub.add(head)
        hub.add(hubNote, 8)
        val buttons = FlowLayout(c, 10, 10)
        buttons.addView(mockButton(c, "Scan a pairing QR", Palette.BLUE, 0xFFFFFFFF.toInt()).apply { setOnClickListener { actions.scanQr() } })
        buttons.addView(mockButton(c, "Enter a code").apply { setOnClickListener { actions.enterCode() } })
        buttons.addView(unpairButton.apply { setOnClickListener { actions.unpair() } })
        hub.add(buttons)
        hub.add(divider(c).also { it.layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, 1).apply { topMargin = c.dp(12) } }, 0)
        hub.add(muted(c, "Hubs on this network (found by mDNS)"), 10)
        hub.add(foundBox, 8)
        col.addView(hub, gap())

        // CAMERA
        val camera = Card(c, "CAMERA")
        camera.add(muted(c, "Camera"))
        camera.add(cameraSeg, 6)
        camera.add(muted(c, "Screen and picture rotation"))
        camera.add(rotationSeg, 6)
        camera.add(flashRow)
        camera.add(lockRow)
        col.addView(camera, gap())

        // FACE DETECTION
        val face = Card(c, "FACE DETECTION")
        face.add(muted(c, "Processor"))
        face.add(processorSeg, 6)
        face.add(muted(c, "Model"))
        face.add(modelSeg, 6)
        face.add(muted(c, "NPU 2–4 ms and stays cool; GPU 10–14 ms and warms the phone. The hub's settings replace these when it sends a new config."))
        face.add(nowLine, 8)
        col.addView(face, gap())

        // DEVELOPER
        val dev = Card(c, "DEVELOPER")
        dev.add(muted(c, "Used only when the phone is not paired (laptop hub, fake hub, adb reverse)."))
        dev.add(hostField)
        dev.add(passwordField, 8)
        val devButtons = FlowLayout(c, 10, 10)
        devButtons.addView(mockButton(c, "Connect", Palette.BLUE, 0xFFFFFFFF.toInt()).apply { setOnClickListener { actions.connect() } })
        devButtons.addView(mockButton(c, "Run detector benchmark").apply { setOnClickListener { actions.benchmark() } })
        devButtons.addView(mockButton(c, "Copy health JSON").apply { setOnClickListener { actions.copyHealth() } })
        dev.add(devButtons)
        dev.add(details, 12)
        dev.add(info, 8)
        col.addView(dev, gap())

        addView(col, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        setBackgroundColor(Palette.BG) // opaque: it covers the camera view while it is open
        hostField.edit.setOnEditorActionListener { _, _, _ ->
            actions.connect()
            true
        }
        showDetector("gpu", "")
    }

    /** The lock card: shown while the phone is paired and unlocked; `remainingMs` null means no expiry known. */
    fun showLock(visible: Boolean, remainingMs: Long?) {
        lockCard.visibility = if (visible) View.VISIBLE else View.GONE
        if (!visible) return
        val left = remainingMs?.let { (it + 999) / 1000 }
        lockLine.text = if (left == null) "Unlocked." else "Unlocked. It locks again in %d:%02d.".format(left / 60, left % 60)
    }

    private fun shortLabel(r: ScreenRotation) = when (r) {
        ScreenRotation.LANDSCAPE -> "Landscape"
        ScreenRotation.PORTRAIT -> "Portrait"
        ScreenRotation.REVERSE_LANDSCAPE -> "Flip L"
        ScreenRotation.REVERSE_PORTRAIT -> "Flip P"
        ScreenRotation.AUTO -> "Auto"
    }

    private fun pickProcessor(i: Int) {
        choice = choice.withProcessor(Processor.entries[i])
        syncDetectorSegments()
        actions.setDetector(choice)
    }

    private fun pickModel(i: Int) {
        val next = choice.withModel(DetectorModel.entries[i])
        if (next == choice) return
        choice = next
        syncDetectorSegments()
        actions.setDetector(choice)
    }

    private fun syncDetectorSegments() {
        processorSeg.select(choice.processor.ordinal)
        modelSeg.select(choice.model.ordinal)
        DetectorModel.entries.forEachIndexed { i, m -> modelSeg.setOptionEnabled(i, DetectorChoice.isValid(choice.processor, m)) }
    }

    /** The detector in use (value of the config) and the "Now:" text. */
    fun showDetector(detector: String, now: String) {
        choice = DetectorChoice.parse(detector)
        syncDetectorSegments()
        nowLine.text = now
    }

    fun showCamera(front: Boolean, rotation: ScreenRotation, torchOn: Boolean, locked: Boolean, hasFlash: Boolean) {
        cameraSeg.select(if (front) 1 else 0)
        rotationSeg.select(rotation.ordinal, Palette.TEAL)
        flashRow.set(torchOn)
        flashRow.isEnabled = hasFlash
        lockRow.set(locked)
    }

    fun showHub(s: HubCardState) {
        val c = context
        val p = s.pairing
        hubIcon.setImageDrawable(IconDrawable(IconDrawable.Kind.LOCK, 0xFFFFFFFF.toInt(), c.dp(22), 2.4f))
        hubIcon.background = roundRect(c, if (p != null) Palette.GREEN else Palette.GREY, 999)
        unpairButton.visibility = if (p != null) View.VISIBLE else View.GONE
        if (p != null) {
            hubName.text = p.name.ifEmpty { p.hubId }
            val date = if (s.pairedAtMs > 0) "Paired ${DateFormat.format("d MMM HH:mm", Date(s.pairedAtMs))} · " else "Paired · "
            hubLine1.text = "${date}fingerprint ${p.shortFingerprint}"
            val up = when {
                s.frameConnected && s.mqttConnected -> "Connected over TLS · ${p.address} · frames and MQTT"
                s.frameConnected -> "Frames connected over TLS · ${p.address} · MQTT not connected"
                s.mqttConnected -> "MQTT connected over TLS · ${p.address} · frames not connected"
                else -> "Not connected · ${p.address}"
            }
            hubLine2.text = up
        } else {
            hubName.text = "No hub paired"
            hubLine1.text = "Scan the pairing QR on the kiosk, or enter its 6-digit code."
            hubLine2.text = if (s.frameConnected) "Plain development link is connected" else "Not connected"
        }
        hubNote.text = s.note
        hubNote.visibility = if (s.note.isEmpty()) View.GONE else View.VISIBLE
        val key = s.found.joinToString("|") { "${it.name},${it.id},${it.pairOpen}" } + "/" + (p?.hubId ?: "")
        if (key != foundKey) {
            foundKey = key
            foundBox.removeAllViews()
            if (s.found.isEmpty()) foundBox.addView(label(c, "none found", 14f, Palette.MUTED))
            for (h in s.found) {
                val chip = when {
                    p != null && p.hubId == h.id -> ChipSpec("paired", ChipStyle.GREEN)
                    h.pairOpen -> ChipSpec("pairing open", ChipStyle.BLUE)
                    else -> ChipSpec("pairing closed", ChipStyle.GREY)
                }
                val row = LinearLayout(c).apply {
                    orientation = LinearLayout.HORIZONTAL
                    gravity = Gravity.CENTER_VERTICAL
                    minimumHeight = c.dp(36)
                    addView(label(c, h.name, 15f), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                    addView(Chips.make(c, chip), LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
                }
                foundBox.addView(row, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            }
        }
    }

    /**
     * The DEVELOPER card. On the change between paired and not paired the fields switch between the
     * paired hub's address (disabled) and the saved development values.
     */
    fun showDeveloper(pairedAddress: String?, savedHost: String, savedPassword: String, detailText: String, infoText: String) {
        val paired = pairedAddress != null
        if (devPaired != paired) {
            devPaired = paired
            if (paired) {
                hostField.edit.setText(pairedAddress)
                passwordField.edit.setText("")
                passwordField.edit.hint = "not needed while paired"
            } else {
                hostField.edit.setText(savedHost)
                passwordField.edit.setText(savedPassword)
                passwordField.edit.hint = "MQTT password"
            }
            hostField.edit.isEnabled = !paired
            passwordField.edit.isEnabled = !paired
            hostField.alpha = if (paired) 0.5f else 1f
            passwordField.alpha = if (paired) 0.5f else 1f
        }
        details.text = detailText
        info.text = infoText
    }
}
