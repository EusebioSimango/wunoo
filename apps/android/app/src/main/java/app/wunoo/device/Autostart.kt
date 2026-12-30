package app.wunoo.device

import android.app.AppOpsManager
import android.content.Context
import android.content.Intent
import android.os.Process

/** A switch of Xiaomi's phones. While it is off, the system stops apps in the background. */
object Autostart {
    private const val OP = 10008

    val intent: Intent = Intent("miui.intent.action.OP_AUTO_START").addCategory(Intent.CATEGORY_DEFAULT)

    fun exists(c: Context) = intent.resolveActivity(c.packageManager) != null

    /** There is no official way to ask. If this one is gone, better say nothing than nag. */
    fun on(c: Context): Boolean = runCatching {
        val ops = c.getSystemService(AppOpsManager::class.java)
        val check = AppOpsManager::class.java.getMethod("checkOpNoThrow", Int::class.java, Int::class.java, String::class.java)
        check.invoke(ops, OP, Process.myUid(), c.packageName) == AppOpsManager.MODE_ALLOWED
    }.getOrDefault(true)
}
