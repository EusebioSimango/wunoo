package app.wunoo.device

import android.content.Context
import android.content.Intent
import android.content.res.AssetFileDescriptor
import android.database.Cursor
import android.database.MatrixCursor
import android.graphics.Point
import android.net.Uri
import android.os.Bundle
import android.os.CancellationSignal
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelFileDescriptor
import android.os.ProxyFileDescriptorCallback
import android.os.storage.StorageManager
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.DocumentsContract.Root
import android.provider.DocumentsProvider
import android.system.ErrnoException
import android.system.OsConstants
import android.util.LruCache
import android.webkit.MimeTypeMap
import app.wunoo.R
import app.wunoo.Wunoo
import java.io.FileNotFoundException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import uniffi.wunoo.Entry
import uniffi.wunoo.WunooException
import uniffi.wunoo.hasPreview

/**
 * The folders of the other devices, next to those of this phone, wherever an app lets one choose a
 * file: whoever attaches something to a mail can take it from the computer. Nothing is copied
 * before somebody reads it, and then only that part.
 */
class FarFolders : DocumentsProvider() {
    override fun onCreate() = true

    override fun queryRoots(projection: Array<out String>?): Cursor =
        MatrixCursor(projection ?: ROOT).apply {
            val s = Wunoo.state.value
            s.online.filter { it.id in s.lends }.forEach { d ->
                newRow().add(Root.COLUMN_ROOT_ID, d.id)
                    .add(Root.COLUMN_DOCUMENT_ID, Place(d.id, "").id)
                    .add(Root.COLUMN_TITLE, d.name)
                    .add(Root.COLUMN_ICON, R.mipmap.ic_launcher)
                    .add(Root.COLUMN_FLAGS, Root.FLAG_SUPPORTS_SEARCH or Root.FLAG_SUPPORTS_IS_CHILD)
            }
        }

    /** Where something is on another device. Its top has no name. */
    private data class Place(val on: String, val path: String) {
        val id get() = "$on/$path"
        val name get() = path.substringAfterLast('/')
        val folder get() = Place(on, path.substringBeforeLast('/', ""))
        fun of(e: Entry) = Place(on, if (path.isEmpty()) e.name else "$path/${e.name}")
    }

    private fun place(id: String) = Place(id.substringBefore('/'), id.substringAfter('/', ""))

    override fun isChildDocument(parent: String, id: String) = id.startsWith(parent.removeSuffix("/") + "/")

    override fun queryDocument(id: String, projection: Array<out String>?): Cursor {
        val p = place(id)
        val all = MatrixCursor(projection ?: DOCUMENT)
        if (p.path.isEmpty()) {
            all.newRow().add(Document.COLUMN_DOCUMENT_ID, id)
                .add(Document.COLUMN_DISPLAY_NAME, Wunoo.nameOf(p.on))
                .add(Document.COLUMN_MIME_TYPE, Document.MIME_TYPE_DIR)
                .add(Document.COLUMN_FLAGS, 0)
        } else {
            all.add(p, entry(p))
        }
        return all
    }

    override fun queryChildDocuments(parent: String, projection: Array<out String>?, order: String?): Cursor {
        val p = place(parent)
        return answer(projection) { look(p).forEach { add(p.of(it), it) } }.also {
            it.setNotificationUri(context!!.contentResolver, DocumentsContract.buildChildDocumentsUri(AUTHORITY, parent))
        }
    }

    override fun querySearchDocuments(root: String, query: String, projection: Array<out String>?): Cursor {
        val top = Place(root, "")
        return answer(projection) { Wunoo.look(root, "", query, PATIENCE).entries.forEach { add(top.of(it), it) } }
    }

    /** Whatever went wrong is told in place of the list. */
    private fun answer(projection: Array<out String>?, fill: MatrixCursor.() -> Unit): Cursor {
        val all = object : MatrixCursor(projection ?: DOCUMENT) {
            var error: String? = null
            override fun getExtras() = Bundle().apply { error?.let { putString(DocumentsContract.EXTRA_ERROR, it) } }
        }
        try {
            all.fill()
        } catch (e: WunooException) {
            all.error = e.message?.replaceFirstChar(Char::uppercase)
        } catch (e: IllegalStateException) {
            all.error = "Wunoo is not running"
        }
        return all
    }

    private fun MatrixCursor.add(p: Place, e: Entry) {
        val type = if (e.folder) Document.MIME_TYPE_DIR else type(p.name)
        newRow().add(Document.COLUMN_DOCUMENT_ID, p.id)
            .add(Document.COLUMN_DISPLAY_NAME, p.name)
            .add(Document.COLUMN_MIME_TYPE, type)
            .add(Document.COLUMN_SIZE, if (e.folder) null else e.size.toLong())
            .add(Document.COLUMN_LAST_MODIFIED, e.modifiedMs.toLong().takeIf { it > 0 })
            .add(Document.COLUMN_FLAGS, if (!e.folder && hasPreview(p.name)) Document.FLAG_SUPPORTS_THUMBNAIL else 0)
    }

    /** What was in the folders that were seen last. Whoever opens a file has just seen its folder. */
    private class Seen(val at: Long, val entries: List<Entry>)
    private val seen = LruCache<String, Seen>(20)

    private fun look(p: Place): List<Entry> =
        Wunoo.look(p.on, p.path, "", PATIENCE).entries.also { seen.put(p.id, Seen(System.nanoTime(), it)) }

    private fun entry(p: Place): Entry {
        fun List<Entry>.mine() = find { it.name == p.name }
        val s = seen[p.folder.id]?.takeIf { System.nanoTime() - it.at < FRESH }
        return s?.entries?.mine() ?: missing { look(p.folder).mine() }
    }

    private fun <T : Any> missing(get: () -> T?): T {
        val got = try {
            get()
        } catch (e: WunooException) {
            throw FileNotFoundException(e.message)
        }
        return got ?: throw FileNotFoundException("It is gone")
    }

    override fun openDocument(id: String, mode: String, signal: CancellationSignal?): ParcelFileDescriptor {
        if (mode != "r") throw FileNotFoundException("It can only be read")
        val p = place(id)
        val e = entry(p)
        val file = Wunoo.open(p.on, p.path)
        // One for each, so that nobody waits for what somebody else reads.
        val thread = HandlerThread("far file").apply { start() }
        val reads = object : ProxyFileDescriptorCallback() {
            override fun onGetSize() = e.size.toLong()

            override fun onRead(offset: Long, size: Int, data: ByteArray): Int = try {
                file.readNow(offset.toULong(), size.toUInt(), PATIENCE).also { it.copyInto(data) }.size
            } catch (_: WunooException) {
                throw ErrnoException("read", OsConstants.EIO)
            }

            override fun onRelease() {
                file.close()
                thread.quitSafely()
            }
        }
        val storage = context!!.getSystemService(StorageManager::class.java)
        return storage.openProxyFileDescriptor(ParcelFileDescriptor.MODE_READ_ONLY, reads, Handler(thread.looper))
    }

    override fun openDocumentThumbnail(id: String, size: Point, signal: CancellationSignal?): AssetFileDescriptor {
        val p = place(id)
        val small = missing { Wunoo.small(p.on, p.path, maxOf(size.x, size.y).coerceIn(96, 1024), PATIENCE).takeIf { it.isNotEmpty() } }
        val (read, write) = ParcelFileDescriptor.createReliablePipe()
        // It is more than fits in at once, and whoever reads it waits for this to return.
        Wunoo.scope.launch(Dispatchers.IO) {
            runCatching { ParcelFileDescriptor.AutoCloseOutputStream(write).use { it.write(small) } }
        }
        return AssetFileDescriptor(read, 0, small.size.toLong())
    }

    companion object {
        /** Opens a file where it is, in whatever app does that here. False if there is none. */
        fun open(c: Context, on: String, path: String): Boolean {
            val p = Place(on, path)
            return view(c, DocumentsContract.buildDocumentUri(AUTHORITY, p.id), type(p.name))
        }

        /** Opens the top of a device in Android's own app for files. False if there is none. */
        fun show(c: Context, on: String) = view(c, DocumentsContract.buildRootUri(AUTHORITY, on), Root.MIME_TYPE_ITEM)

        private fun view(c: Context, what: Uri, type: String): Boolean {
            val view = Intent(Intent.ACTION_VIEW).setDataAndType(what, type)
            return runCatching { c.startActivity(view.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)) }.isSuccess
        }

        private fun type(name: String): String {
            val end = name.substringAfterLast('.', "").lowercase()
            return MimeTypeMap.getSingleton().getMimeTypeFromExtension(end) ?: "application/octet-stream"
        }

        private const val AUTHORITY = "app.wunoo.folders"
        /** Nobody wants to wait any longer for a device that does not answer. */
        private const val PATIENCE = 10_000u
        private const val FRESH = 60_000_000_000L

        private val ROOT = arrayOf(Root.COLUMN_ROOT_ID, Root.COLUMN_DOCUMENT_ID, Root.COLUMN_TITLE, Root.COLUMN_ICON, Root.COLUMN_FLAGS)
        private val DOCUMENT = arrayOf(
            Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE, Document.COLUMN_SIZE,
            Document.COLUMN_LAST_MODIFIED, Document.COLUMN_FLAGS,
        )

        /** Android asks again whenever there are others. */
        suspend fun watch(c: Context) =
            Wunoo.state.map { s -> s.online.filter { it.id in s.lends }.map { it.id to it.name } }.distinctUntilChanged()
                .collect { c.contentResolver.notifyChange(DocumentsContract.buildRootsUri(AUTHORITY), null) }
    }
}
