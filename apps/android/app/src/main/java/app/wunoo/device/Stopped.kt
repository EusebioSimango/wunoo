package app.wunoo.device

import android.app.ActivityManager
import android.app.ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND_SERVICE
import android.app.ApplicationExitInfo
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.Settings
import android.util.Log

/**
 * Many makers stop apps in the background to save the battery, also those that show all the time that they run. Each
 * hides the switch against it somewhere else, and none of them lets an app ask how it stands. So this does not ask
 * everybody to look for it: Android writes down why an app has ended, and only where it was really stopped, more than
 * once, somebody hears of it.
 */
object Stopped {
    private const val WEEK = 7 * 24 * 3600 * 1000L
    private const val SEEN = "stopped_seen"

    /** Where the switch is. No maker says so; these are what other apps have found, and they are only used if they are there. */
    private val places = listOf(
        // Tecno, Infinix and itel
        "com.transsion.phonemaster" to "com.cyin.himgr.autostart.AutoStartActivity",
        // Oppo, Realme and OnePlus
        "com.coloros.safecenter" to "com.coloros.safecenter.startupapp.StartupAppListActivity",
        "com.coloros.safecenter" to "com.coloros.safecenter.permission.startup.StartupAppListActivity",
        "com.vivo.permissionmanager" to "com.vivo.permissionmanager.activity.BgStartUpManagerActivity",
        "com.huawei.systemmanager" to "com.huawei.systemmanager.startupmgr.ui.StartupNormalAppListActivity",
        "com.huawei.systemmanager" to "com.huawei.systemmanager.optimize.process.ProtectActivity",
    )

    /** While this runs, it does not end once more. */
    var known: Int? = null

    /** So often this week, since somebody has looked for the switch. */
    fun times(c: Context): Int = known ?: count(c).also { known = it }

    private fun count(c: Context): Int = runCatching {
        val since = maxOf(System.currentTimeMillis() - WEEK, prefs(c).getLong(SEEN, 0))
        c.getSystemService(ActivityManager::class.java).getHistoricalProcessExitReasons(c.packageName, 0, 0).count {
            it.timestamp > since && it.processName == c.packageName && against(it.reason, it.importance, it.description)
        }
    }.onFailure { Log.w("wunoo", "nobody says why it has ended", it) }.getOrDefault(0)

    /** It was at work, and has neither ended by itself nor for something that somebody wanted. */
    fun against(reason: Int, importance: Int, why: String?): Boolean {
        // What was only asleep may go.
        if (importance > IMPORTANCE_FOREGROUND_SERVICE) return false
        // Before Android 14, a new version of the app was given the same reason.
        if (why != null && listOf("install", "update", "pkg", "package").any { it in why.lowercase() }) return false
        return when (reason) {
            ApplicationExitInfo.REASON_SIGNALED, ApplicationExitInfo.REASON_LOW_MEMORY, ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE,
            ApplicationExitInfo.REASON_USER_REQUESTED, ApplicationExitInfo.REASON_OTHER,
            -> true
            else -> false
        }
    }

    /** The place of this maker, or what Android says about the app, where newer ones have it below "Battery". */
    fun way(c: Context): Intent {
        prefs(c).edit().putLong(SEEN, System.currentTimeMillis()).apply()
        known = 0
        for ((of, name) in places) {
            val i = Intent().setComponent(ComponentName(of, name))
            val a = i.resolveActivityInfo(c.packageManager, 0) ?: continue
            if (a.exported && (a.permission == null || c.checkSelfPermission(a.permission) == PackageManager.PERMISSION_GRANTED)) return i
        }
        return Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${c.packageName}"))
    }

    private fun prefs(c: Context) = c.getSharedPreferences("wunoo", Context.MODE_PRIVATE)
}
