package app.wunoo

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.SystemClock
import android.provider.Settings

/** Nobody reads and answers a question this fast. */
private const val AT_ONCE = 350L

/**
 * Android does not allow [what], though it was asked for at [asked]. If nobody saw a question, it was
 * refused for good, and only its settings can change that: they open, and [hint] says what to do there.
 */
fun Activity.refused(what: String, asked: Long, hint: String) {
    if (SystemClock.elapsedRealtime() - asked > AT_ONCE || shouldShowRequestPermissionRationale(what)) return
    Wunoo.toast(hint)
    startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")))
}
