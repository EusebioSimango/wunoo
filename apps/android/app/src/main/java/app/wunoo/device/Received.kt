package app.wunoo.device

import app.wunoo.say
import android.app.DownloadManager
import android.content.Context
import android.content.Intent
import android.media.MediaScannerConnection
import android.os.Environment
import android.provider.DocumentsContract

/** Where something from another device was put: the folder and, if it is only one, the file. */
class Received(val folder: String, val file: String?) {
    constructor(saved: List<String>) : this(shared(saved), saved.singleOrNull())

    /** Opens the file in whatever app does that here, and shows several of them where they are. */
    fun open(c: Context, then: () -> Unit = {}) {
        if (file == null || file.endsWith(APP, ignoreCase = true)) {
            show(c)
            return then()
        }
        // Yields the address that other apps can open.
        MediaScannerConnection.scanFile(c, arrayOf(file), null) { _, uri ->
            val view = Intent(Intent.ACTION_VIEW).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            when {
                uri == null -> Notices.systemToast(c, say("It is no longer here"))
                !start(c, view.setDataAndType(uri, c.contentResolver.getType(uri))) -> show(c)
            }
            then()
        }
    }

    private fun show(c: Context) {
        val id = "primary:" + folder.removePrefix(storage)
        val there = DocumentsContract.buildDocumentUri("com.android.externalstorage.documents", id)
        // A window of its own, and always a new one: another would only come forward, wherever it is.
        val view = Intent(Intent.ACTION_VIEW).addFlags(Intent.FLAG_ACTIVITY_NEW_DOCUMENT or Intent.FLAG_ACTIVITY_CLEAR_TASK)
        val shown = start(c, view.setDataAndType(there, DocumentsContract.Document.MIME_TYPE_DIR)) || start(c, Intent(DownloadManager.ACTION_VIEW_DOWNLOADS))
        when {
            !shown -> Notices.systemToast(c, say("It is in Downloads, in the Wunoo folder"))
            // Android lets only a few apps install others, and its own list of files is one of them.
            file?.endsWith(APP, ignoreCase = true) == true -> Notices.systemToast(c, say("Tap {} to install it", file.substringAfterLast('/')))
        }
    }

    private fun start(c: Context, i: Intent) = runCatching { c.startActivity(i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }.isSuccess

    companion object {
        private const val APP = ".apk"
        private val storage = Environment.getExternalStorageDirectory().path + "/"

        /** The folder that all of them are in. */
        private fun shared(saved: List<String>): String = saved.map { it.substringBeforeLast('/').split('/') }
            .reduce { a, b -> a.zip(b).takeWhile { (x, y) -> x == y }.map { it.first } }.joinToString("/")
    }
}
