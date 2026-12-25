package app.wunoo.device

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.provider.Settings
import app.wunoo.Wunoo
import uniffi.wunoo.Msg
import uniffi.wunoo.WunooException
import uniffi.wunoo.lookInFolder
import uniffi.wunoo.pickFromFolder

/** Lets the user's other devices look through the files on this phone, if that is allowed. */
object Folders {
    fun allowed() = Environment.isExternalStorageManager()

    fun askIntent(c: Context) =
        Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:${c.packageName}"))

    private val root: String get() = Environment.getExternalStorageDirectory().path

    fun answer(peer: String, path: String, find: String) {
        if (!allowed()) {
            Wunoo.send(Msg.Folder(path, find, false, emptyList(), false, null), peer)
            return
        }
        val msg = try {
            val look = lookInFolder(root, path, find)
            Msg.Folder(path, find, true, look.entries, look.more, null)
        } catch (e: WunooException) {
            Msg.Folder(path, find, true, emptyList(), false, e.message?.replaceFirstChar(Char::uppercase))
        }
        Wunoo.send(msg, peer)
    }

    fun send(peer: String, path: String) {
        if (!allowed()) return
        try {
            Wunoo.answer(pickFromFolder(root, path), peer)
        } catch (e: WunooException) {
            Wunoo.send(Msg.Problem(e.message?.replaceFirstChar(Char::uppercase) ?: "That cannot be read"), peer)
        }
    }
}
