package app.wunoo

import android.app.Activity
import app.wunoo.device.AppCalls

/** Nothing to see. Android lets an app that is in front open another, and answering does. */
class AnswerActivity : Activity() {
    private var pressed = false

    override fun onResume() {
        super.onResume()
        // It comes back when the app it opened goes away.
        if (!pressed) AppCalls.pressAnswer(this)
        pressed = true
        window.decorView.postDelayed({ finish() }, 300)
    }
}
