package app.wunoo.device

import android.content.ContentUris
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
import android.provider.MediaStore
import android.provider.Settings
import android.util.Size
import android.webkit.MimeTypeMap
import app.wunoo.Wunoo
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import java.io.ByteArrayOutputStream
import java.io.File
import kotlin.math.roundToInt
import uniffi.wunoo.fileInFolder
import uniffi.wunoo.Msg
import uniffi.wunoo.Previewer
import uniffi.wunoo.WunooException
import uniffi.wunoo.lookInFolder
import uniffi.wunoo.pickFromFolder

/** Lets the user's other devices look through the files on this phone, if that is allowed. */
object Folders : Previewer {
    fun allowed() = Environment.isExternalStorageManager()

    fun askIntent(c: Context) =
        Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:${c.packageName}"))

    val root: String get() = Environment.getExternalStorageDirectory().path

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

    private fun type(file: File) =
        MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.extension.lowercase()).orEmpty()

    /** All of its first page, or as a [square] the upper part of it. */
    private fun firstPage(file: File, side: Int, square: Boolean): Bitmap =
        PdfRenderer(ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)).use { pdf ->
            pdf.openPage(0).use { page ->
                val scale = side / (if (square) minOf(page.width, page.height) else maxOf(page.width, page.height)).toFloat()
                fun of(n: Int) = if (square) side else (n * scale).roundToInt().coerceAtLeast(1)
                val b = Bitmap.createBitmap(of(page.width), of(page.height), Bitmap.Config.ARGB_8888)
                b.eraseColor(Color.WHITE)
                page.render(b, null, Matrix().apply { setScale(scale, scale) }, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                b
            }
        }

    /** A small picture of what is in a photo or a video, or the cover of a song. */
    private fun small(file: File, side: Int): Bitmap {
        val size = Size(side, side)
        val type = type(file)
        return known(file, size) ?: when {
            type.startsWith("video/") -> ThumbnailUtils.createVideoThumbnail(file, size, null)
            type.startsWith("audio/") -> ThumbnailUtils.createAudioThumbnail(file, size, null)
            else -> ThumbnailUtils.createImageThumbnail(file, size, null)
        }
    }

    /** The one that Android has made for the gallery costs nothing any more. */
    private fun known(file: File, size: Size): Bitmap? = runCatching {
        val files = MediaStore.Files.getContentUri(MediaStore.VOLUME_EXTERNAL)
        val c = Wunoo.context.contentResolver
        val found = c.query(files, arrayOf(MediaStore.MediaColumns._ID), "${MediaStore.MediaColumns.DATA} = ?", arrayOf(file.path), null)
        val id = found?.use { if (it.moveToFirst()) it.getLong(0) else null }
        id?.let { c.loadThumbnail(ContentUris.withAppendedId(files, it), size, null) }
    }.getOrNull()

    private fun Bitmap.jpeg() = ByteArrayOutputStream().also { compress(Bitmap.CompressFormat.JPEG, 80, it) }.toByteArray()

    /** What is in a photo, a video, a song or a document, as a small square. */
    fun preview(peer: String, path: String) {
        if (!allowed()) return
        val image = runCatching {
            val file = File(fileInFolder(root, path))
            // Pages begin at the top.
            val square = if (type(file) == PDF) firstPage(file, SIDE, true) else ThumbnailUtils.extractThumbnail(small(file, SIDE * 2), SIDE, SIDE)
            square.jpeg()
        }
        Wunoo.send(Msg.Preview(path, image.getOrDefault(ByteArray(0))), peer)
    }

    /** All of it, at most [side] wide and high, for whoever reads the files here from another device. */
    override fun preview(file: String, side: UInt): ByteArray? = runCatching {
        val f = File(file)
        val most = side.toInt()
        val all = if (type(f) == PDF) firstPage(f, most, false) else small(f, most)
        val scale = most / maxOf(all.width, all.height).toFloat()
        val small = if (scale < 1) Bitmap.createScaledBitmap(all, (all.width * scale).roundToInt().coerceAtLeast(1), (all.height * scale).roundToInt().coerceAtLeast(1), true) else all
        small.jpeg()
    }.getOrNull()

    private const val PDF = "application/pdf"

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
