package rppg.checkin.ui

import android.content.Context
import android.graphics.Outline
import android.graphics.Rect
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewOutlineProvider
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView

enum class Screen(val title: String, val icon: IconDrawable.Kind) {
    CAMERA("Camera", IconDrawable.Kind.CAMERA),
    HEART("Heart rate", IconDrawable.Kind.HEART),
    SETUP("Setup", IconDrawable.Kind.GEAR),
}

/** Bottom navigation bar in portrait, navigation rail in landscape; the active item has a pill. */
class NavBar(context: Context, private val onPick: (Screen) -> Unit) : LinearLayout(context) {
    private class Item(val screen: Screen, val root: LinearLayout, val pill: FrameLayout, val icon: IconDrawable, val text: TextView)

    private val items = Screen.entries.map { s ->
        val icon = IconDrawable(s.icon, Palette.MUTED, context.dp(22))
        val img = ImageView(context).apply { setImageDrawable(icon) }
        val pill = FrameLayout(context).apply { addView(img, FrameLayout.LayoutParams(context.dp(22), context.dp(22), Gravity.CENTER)) }
        val text = label(context, s.title, 12f, Palette.MUTED)
        val root = LinearLayout(context).apply {
            orientation = VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            minimumHeight = context.dp(56)
            addView(pill, LayoutParams(context.dp(56), context.dp(30)))
            addView(text, LayoutParams(WRAP_CONTENT_, WRAP_CONTENT_).apply { topMargin = context.dp(3) })
            setOnClickListener { onPick(s) }
            contentDescription = s.title
        }
        Item(s, root, pill, icon, text)
    }
    private var rail: Boolean? = null

    init {
        setBackgroundColor(Palette.NAV)
        select(Screen.CAMERA)
        setRail(false)
    }

    fun select(screen: Screen) {
        for (i in items) {
            val on = i.screen == screen
            i.pill.background = if (on) roundRect(context, Palette.PILL, 15) else null
            i.icon.setTint(if (on) Palette.TEXT else Palette.MUTED)
            i.text.setTextColor(if (on) Palette.TEXT else Palette.MUTED)
        }
    }

    fun setRail(r: Boolean) {
        if (rail == r) return
        rail = r
        removeAllViews()
        val c = context
        orientation = if (r) VERTICAL else HORIZONTAL
        gravity = if (r) Gravity.CENTER else Gravity.NO_GRAVITY
        for (i in items) {
            (i.root.parent as? ViewGroup)?.removeView(i.root)
            if (r) {
                i.root.setPadding(0, c.dp(6), 0, c.dp(6))
                addView(i.root, LayoutParams(MATCH_, WRAP_CONTENT_))
            } else {
                i.root.setPadding(0, c.dp(8), 0, c.dp(10))
                addView(i.root, LayoutParams(0, WRAP_CONTENT_, 1f))
            }
        }
    }

    private companion object {
        const val MATCH_ = ViewGroup.LayoutParams.MATCH_PARENT
        const val WRAP_CONTENT_ = ViewGroup.LayoutParams.WRAP_CONTENT
    }
}

/**
 * The whole window: the camera [stage] (preview plus region overlay) lies under three screens and
 * the navigation. It is never reparented, so the camera keeps running on every screen; it is only
 * moved and resized: the picture area on Camera, the small picture on Heart rate, and (hidden
 * under the opaque Setup screen) the content area on Setup.
 */
class AppFrame(
    context: Context,
    private val stage: View,
    private val camera: CameraScreen,
    private val heart: HeartScreen,
    private val setup: SetupScreen,
    private val nav: NavBar,
    private val scan: ScanScreen,
) : ViewGroup(context) {
    var screen = Screen.CAMERA
        private set
    private var landscape: Boolean? = null
    private var contentRect = Rect()
    private val railWidth = context.dp(76)

    init {
        setBackgroundColor(Palette.BG)
        addView(stage)
        addView(camera)
        addView(heart)
        addView(setup)
        addView(nav)
        addView(scan)
        scan.visibility = View.GONE
        stage.setBackgroundColor(0xFF000000.toInt())
        showScreen(Screen.CAMERA)
    }

    /** Settings locked: only the Camera screen, no navigation. */
    var locked = false
        private set

    fun setLocked(on: Boolean) {
        if (locked == on) return
        locked = on
        nav.visibility = if (on || scanOpen) View.GONE else View.VISIBLE
        requestLayout()
    }

    /** The scan screen is open: it covers the whole window, the camera view lies under it, no navigation. */
    var scanOpen = false
        private set

    /** Opens or closes the full-screen scan screen; closing brings back the current screen. */
    fun showScan(on: Boolean) {
        scanOpen = on
        if (on) {
            camera.visibility = View.GONE
            heart.visibility = View.GONE
            setup.visibility = View.GONE
            nav.visibility = View.GONE
            scan.visibility = View.VISIBLE
        } else {
            scan.visibility = View.GONE
            nav.visibility = if (locked) View.GONE else View.VISIBLE
            showScreen(screen)
        }
        requestLayout()
    }

    fun showScreen(s: Screen) {
        screen = s
        if (scanOpen) return
        camera.visibility = if (s == Screen.CAMERA) View.VISIBLE else View.GONE
        heart.visibility = if (s == Screen.HEART) View.VISIBLE else View.GONE
        setup.visibility = if (s == Screen.SETUP) View.VISIBLE else View.GONE
        nav.select(s)
        requestLayout()
    }

    /** The space the rail or bar takes; none while locked (the hidden bar is not laid out). */
    private fun navWidth() = if (locked) 0 else railWidth

    private fun navHeight() = if (locked) 0 else nav.measuredHeight

    override fun onMeasure(widthSpec: Int, heightSpec: Int) {
        val w = MeasureSpec.getSize(widthSpec)
        val h = MeasureSpec.getSize(heightSpec)
        val iw = w - paddingLeft - paddingRight
        val ih = h - paddingTop - paddingBottom
        val land = iw > ih
        if (landscape != land) {
            landscape = land
            camera.setLandscape(land)
            heart.setLandscape(land)
            nav.setRail(land)
        }
        if (scanOpen) {
            scan.setInsets(paddingLeft, paddingTop, paddingRight, paddingBottom)
            scan.measure(MeasureSpec.makeMeasureSpec(w, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(h, MeasureSpec.EXACTLY))
            setMeasuredDimension(w, h)
            return
        }
        val cw: Int
        val ch: Int
        if (land) {
            nav.measure(MeasureSpec.makeMeasureSpec(railWidth, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(ih, MeasureSpec.EXACTLY))
            cw = iw - navWidth()
            ch = ih
        } else {
            nav.measure(MeasureSpec.makeMeasureSpec(iw, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(ih, MeasureSpec.AT_MOST))
            cw = iw
            ch = ih - navHeight()
        }
        for (v in listOf(camera, heart, setup)) {
            v.measure(MeasureSpec.makeMeasureSpec(cw, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(ch, MeasureSpec.EXACTLY))
        }
        setMeasuredDimension(w, h)
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        if (scanOpen) {
            contentRect = Rect(0, 0, r - l, b - t)
            scan.layout(0, 0, r - l, b - t)
            positionStage()
            return
        }
        val left = paddingLeft
        val top = paddingTop
        val right = (r - l) - paddingRight
        val bottom = (b - t) - paddingBottom
        if (landscape == true) {
            nav.layout(left, top, left + railWidth, bottom)
            contentRect = Rect(left + navWidth(), top, right, bottom)
        } else {
            nav.layout(left, bottom - nav.measuredHeight, right, bottom)
            contentRect = Rect(left, top, right, bottom - navHeight())
        }
        for (v in listOf(camera, heart, setup)) v.layout(contentRect.left, contentRect.top, contentRect.right, contentRect.bottom)
        positionStage()
    }

    /** Puts the camera view where the current screen wants it. Also called when the Heart rate screen scrolls. */
    fun positionStage() {
        val where = when (screen) {
            Screen.CAMERA -> rectOf(camera.slot)
            Screen.HEART -> rectOf(heart.slot)
            Screen.SETUP -> Rect(contentRect)
        }.let { if (scanOpen) Rect(contentRect) else it }
        val radius = if (screen == Screen.HEART && !scanOpen) dp(12) else 0
        stage.measure(MeasureSpec.makeMeasureSpec(where.width().coerceAtLeast(1), MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(where.height().coerceAtLeast(1), MeasureSpec.EXACTLY))
        stage.layout(where.left, where.top, where.right, where.bottom)
        // Only what lies inside the content area is shown (the small picture may be scrolled partly out).
        val visible = Rect(where)
        if (visible.intersect(contentRect)) {
            visible.offset(-where.left, -where.top)
            stage.clipBounds = visible
        } else {
            stage.clipBounds = Rect(0, 0, 0, 0)
        }
        stage.clipToOutline = radius > 0
        stage.outlineProvider = object : ViewOutlineProvider() {
            override fun getOutline(view: View, outline: Outline) {
                outline.setRoundRect(0, 0, view.width, view.height, radius.toFloat())
            }
        }
        stage.invalidateOutline()
    }

    private fun rectOf(v: View): Rect {
        val a = IntArray(2)
        val b = IntArray(2)
        v.getLocationInWindow(a)
        getLocationInWindow(b)
        val x = a[0] - b[0]
        val y = a[1] - b[1]
        return Rect(x, y, x + v.width, y + v.height)
    }
}
