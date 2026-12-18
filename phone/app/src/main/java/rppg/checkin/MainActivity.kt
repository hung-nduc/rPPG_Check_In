package rppg.checkin

import android.app.Activity
import android.os.Bundle
import android.view.Gravity
import android.widget.TextView

/** Empty app: proves the toolchain (build, install, run on the S23) before any real code. */
class MainActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(
            TextView(this).apply {
                text = "rPPG check-in: toolchain OK"
                textSize = 24f
                gravity = Gravity.CENTER
            },
        )
    }
}
