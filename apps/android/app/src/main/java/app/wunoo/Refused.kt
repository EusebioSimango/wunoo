package app.wunoo

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.SystemClock
import android.provider.Settings
import app.wunoo.device.Notices

/** Whoever has to read and answer a question first takes longer. A slow phone needs a second for its no. */
private const val AT_ONCE = 2500L

/** Android is asked to allow [what] now. */
class Asked(private val a: Activity, private val what: String) {
    private val at = SystemClock.elapsedRealtime()

    /** It was refused before, but is asked about once more. */
    private val again = a.shouldShowRequestPermissionRationale(what)

    /**
     * It does not allow it. If nobody saw a question, it was refused for good before, and only its
     * settings can change that: they open, and [hint] says what to do there.
     */
    fun refused(hint: String) {
        if (again || a.shouldShowRequestPermissionRationale(what) || SystemClock.elapsedRealtime() - at > AT_ONCE) return
        // One of its own would stay behind that page.
        Notices.systemToast(a, hint)
        a.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${a.packageName}")))
    }
}
