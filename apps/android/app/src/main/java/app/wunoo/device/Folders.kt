package app.wunoo.device

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.graphics.Bitmap
import android.os.ParcelFileDescriptor
import android.graphics.pdf.PdfRenderer
import android.graphics.Matrix
import android.graphics.Color
import android.media.ThumbnailUtils
import android.os.Environment
import android.provider.Settings
import android.util.Size
import android.webkit.MimeTypeMap
import app.wunoo.Wunoo
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import java.io.ByteArrayOutputStream
import java.io.File
import uniffi.wunoo.fileInFolder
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

    /** Whoever scrolls through a thousand pictures must not keep this phone busy. */
    @OptIn(ExperimentalCoroutinesApi::class)
    val few = Dispatchers.IO.limitedParallelism(2)

    /** The upper part of it, as a square. */
    private fun firstPage(file: File): Bitmap =
        PdfRenderer(ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)).use { pdf ->
            pdf.openPage(0).use { page ->
                val b = Bitmap.createBitmap(SIDE, SIDE, Bitmap.Config.ARGB_8888)
                b.eraseColor(Color.WHITE)
                val scale = SIDE / minOf(page.width, page.height).toFloat()
                page.render(b, null, Matrix().apply { setScale(scale, scale) }, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                b
            }
        }

    /** A small picture of what is in a photo, a video or a document, or the cover of a song. */
    fun preview(peer: String, path: String) {
        if (!allowed()) return
        val image = runCatching {
            val file = File(fileInFolder(root, path))
            val size = Size(SIDE * 2, SIDE * 2)
            val type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.extension.lowercase()).orEmpty()
            val all = when {
                type == "application/pdf" -> firstPage(file)
                type.startsWith("video/") -> ThumbnailUtils.createVideoThumbnail(file, size, null)
                type.startsWith("audio/") -> ThumbnailUtils.createAudioThumbnail(file, size, null)
                else -> ThumbnailUtils.createImageThumbnail(file, size, null)
            }
            // Pages begin at the top.
            val square = if (type == "application/pdf") all else ThumbnailUtils.extractThumbnail(all, SIDE, SIDE)
            ByteArrayOutputStream().also { square.compress(Bitmap.CompressFormat.JPEG, 80, it) }.toByteArray()
        }
        Wunoo.send(Msg.Preview(path, image.getOrDefault(ByteArray(0))), peer)
    }

    private const val SIDE = 144

    fun send(peer: String, path: String) {
        if (!allowed()) return
        try {
            Wunoo.answer(pickFromFolder(root, path), peer)
        } catch (e: WunooException) {
            Wunoo.send(Msg.Problem(e.message?.replaceFirstChar(Char::uppercase) ?: "That cannot be read"), peer)
        }
    }
}
