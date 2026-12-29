package app.wunoo.device

import app.wunoo.say
import android.content.ContentUris
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.graphics.Bitmap
import android.os.ParcelFileDescriptor
import android.graphics.pdf.PdfRenderer
import android.graphics.Matrix
import android.graphics.Color
import android.media.MediaScannerConnection
import android.media.ThumbnailUtils
import android.os.Environment
import android.provider.MediaStore
import android.provider.Settings
import android.util.Size
import android.webkit.MimeTypeMap
import app.wunoo.Wunoo
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.io.ByteArrayOutputStream
import java.io.File
import kotlin.math.roundToInt
import uniffi.wunoo.fileInFolder
import uniffi.wunoo.Keeper
import uniffi.wunoo.Msg
import uniffi.wunoo.WunooException
import uniffi.wunoo.lookInFolder
import uniffi.wunoo.pickFromFolder

/** Lets the user's other devices look through the files on this phone, and change them, if that is allowed. */
object Folders : Keeper {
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

    /** What is in a photo, a video, a song or a document, as a small square. Empty if nobody can say. */
    fun square(path: String): ByteArray = runCatching {
        val file = File(fileInFolder(root, path))
        // Pages begin at the top.
        val square = if (type(file) == PDF) firstPage(file, SIDE, true) else ThumbnailUtils.extractThumbnail(small(file, SIDE * 2), SIDE, SIDE)
        square.jpeg()
    }.getOrDefault(ByteArray(0))

    fun preview(peer: String, path: String) {
        if (allowed()) Wunoo.send(Msg.Preview(path, square(path)), peer)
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

    /** Galleries and other apps look things up in Android's own list of all files. */
    override fun changed(file: String) = MediaScannerConnection.scanFile(Wunoo.context, arrayOf(file), null, null)

    /**
     * Something that another device has deleted here. It is still in the same folder, with the name that Android has
     * for files in the bin: it begins with the second at which it goes for good. Photo apps show such files in theirs.
     * Nothing shows whole folders, and Android never clears them away, so this app has a list of all of it.
     */
    data class Binned(val at: File, val name: String, val until: Long, val folder: Boolean) {
        /** The folder it was in, as the user knows it. */
        val from get() = at.parentFile?.path.orEmpty().removePrefix(root).trim('/')
    }

    private fun binned(path: String) = NAME.matchEntire(path.substringAfterLast('/'))?.let {
        val at = File(path)
        Binned(at, it.groupValues[2], it.groupValues[1].toLongOrNull() ?: 0, at.isDirectory)
    }

    private val _bin = MutableStateFlow<List<Binned>>(emptyList())

    /** The latest first. */
    val bin = _bin.asStateFlow()

    /** Sees what is still there. What has been in it long enough goes for good. */
    fun lookIntoBin() {
        if (!allowed()) return
        val now = System.currentTimeMillis() / 1000
        keep { all ->
            for (b in all) if (b.until < now) b.at.deleteRecursively()
            all.filter { it.at.exists() }
        }
    }

    /** All that is in it goes for good. */
    fun emptyBin() = keep { all -> all.filterNot { it.at.deleteRecursively().also { gone -> if (gone) changed(it.at.path) } } }

    /** So many bytes are in it. Looks into all of its folders. */
    fun sizeOfBin() = _bin.value.sumOf { b -> b.at.walk().sumOf { if (it.isFile) it.length() else 0 } }

    private var kept: List<Binned>? = null

    /** What is in it from now on. */
    @Synchronized
    private fun keep(change: (List<Binned>) -> List<Binned>) {
        val prefs = Wunoo.context.getSharedPreferences("bin", Context.MODE_PRIVATE)
        val was = kept ?: prefs.getStringSet("all", null).orEmpty().mapNotNull(::binned).sortedByDescending { it.until }
        val now = change(was)
        if (now != was) prefs.edit().putStringSet("all", now.mapTo(mutableSetOf()) { it.at.path }).apply()
        kept = now
        _bin.value = now
    }

    override fun bin(file: String): String? {
        val from = File(file)
        val until = System.currentTimeMillis() / 1000 + KEPT
        val to = generateSequence(until) { it + 1 }.map { File(from.parentFile, ".trashed-$it-${from.name}") }.first { !it.exists() }
        if (!from.renameTo(to)) return null
        binned(to.path)?.let { new -> keep { listOf(new) + it } }
        changed(to.path)
        return to.path
    }

    override fun takeBack(binned: String, to: String): Boolean {
        if (!File(binned).renameTo(File(to))) return false
        keep { all -> all.filter { it.at.path != binned } }
        changed(binned)
        return true
    }

    /** Where it was, or beside what is called so by now. */
    fun putBack(b: Binned): Boolean {
        val folder = b.at.parentFile
        val (name, type) = if (b.folder || '.' !in b.name) b.name to "" else b.name.substringBeforeLast('.') to "." + b.name.substringAfterLast('.')
        val to = generateSequence(0) { it + 1 }.map { File(folder, if (it == 0) b.name else "$name ($it)$type") }.first { !it.exists() }
        return takeBack(b.at.path, to.path).also { if (it) changed(to.path) }
    }

    /** So many seconds, as other apps have it. */
    private const val KEPT = 30 * 24 * 3600L

    private val NAME = Regex("\\.trashed-(\\d+)-(.+)", RegexOption.DOT_MATCHES_ALL)

    private const val PDF = "application/pdf"

    private const val SIDE = 144

    /** Something in there, in whatever app does that here. */
    fun open(c: Context, path: String, folder: Boolean) = File(root, path).path.let {
        if (folder) Received(it, null).open(c) else Received(it.substringBeforeLast('/'), it).open(c)
    }

    fun send(peer: String, path: String) {
        if (!allowed()) return
        try {
            Wunoo.answer(pickFromFolder(root, path), peer)
        } catch (e: WunooException) {
            Wunoo.send(Msg.Problem(e.message?.replaceFirstChar(Char::uppercase) ?: say("That cannot be read")), peer)
        }
    }
}
