package app.wunoo.device

import app.wunoo.say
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
import app.wunoo.WunooState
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
 * before somebody reads it, and then only that part. If the other device allows it, every app can
 * also save something there.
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
                    .add(Root.COLUMN_FLAGS, Root.FLAG_SUPPORTS_SEARCH or Root.FLAG_SUPPORTS_IS_CHILD or (if (changes(Place(d.id, ""))) Root.FLAG_SUPPORTS_CREATE else 0))
            }
            copied(s)?.let { c ->
                val top = Place(c.on, c.place)
                newRow().add(Root.COLUMN_ROOT_ID, top.id)
                    .add(Root.COLUMN_DOCUMENT_ID, top.id)
                    .add(Root.COLUMN_TITLE, say("Copied on {}", Wunoo.nameOf(c.on)))
                    .add(Root.COLUMN_SUMMARY, c.all)
                    .add(Root.COLUMN_ICON, R.mipmap.ic_launcher)
                    .add(Root.COLUMN_FLAGS, Root.FLAG_SUPPORTS_IS_CHILD)
            }
        }

    /** Whether that device lets this one change what is there. */
    private fun changes(p: Place) = !p.copied && Wunoo.state.value.lends[p.on] == true

    /**
     * Where something is on another device. Its top has no name. Android's own app for files hides
     * whatever has a name with a dot in front of it anywhere in its [id], so `.copied` is not in it.
     */
    private data class Place(val on: String, val path: String) {
        val id get() = if (copied) "$on:${path.removePrefix(COPIED)}" else "$on/$path"
        /** It is among those that were copied there, and nothing can be done with it but reading. */
        val copied get() = path.startsWith(COPIED)
        val isTop get() = path.isEmpty() || (copied && '/' !in path.removePrefix(COPIED))
        val name get() = path.substringAfterLast('/')
        val folder get() = Place(on, path.substringBeforeLast('/', ""))
        fun of(e: Entry) = with(e.name)
        fun with(name: String) = Place(on, if (path.isEmpty()) name else "$path/$name")
    }

    private fun place(id: String): Place {
        val on = id.takeWhile { it != '/' && it != ':' }
        val path = id.drop(on.length + 1)
        return Place(on, if (id.startsWith("$on:")) COPIED + path else path)
    }

    override fun isChildDocument(parent: String, id: String) = id.startsWith(parent.removeSuffix("/") + "/")

    override fun queryDocument(id: String, projection: Array<out String>?): Cursor {
        val p = place(id)
        val all = MatrixCursor(projection ?: DOCUMENT)
        if (p.isTop) {
            all.newRow().add(Document.COLUMN_DOCUMENT_ID, id)
                .add(Document.COLUMN_DISPLAY_NAME, if (p.copied) say("Copied on {}", Wunoo.nameOf(p.on)) else Wunoo.nameOf(p.on))
                .add(Document.COLUMN_MIME_TYPE, Document.MIME_TYPE_DIR)
                .add(Document.COLUMN_FLAGS, if (changes(p)) Document.FLAG_DIR_SUPPORTS_CREATE else 0)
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
            all.error = say("Wunoo is not running")
        }
        return all
    }

    private fun MatrixCursor.add(p: Place, e: Entry) {
        val type = if (e.folder) Document.MIME_TYPE_DIR else type(p.name)
        var can = if (!e.folder && !p.copied && hasPreview(p.name)) Document.FLAG_SUPPORTS_THUMBNAIL else 0
        if (changes(p)) {
            can = can or Document.FLAG_SUPPORTS_DELETE or Document.FLAG_SUPPORTS_RENAME or Document.FLAG_SUPPORTS_MOVE or
                (if (e.folder) Document.FLAG_DIR_SUPPORTS_CREATE else Document.FLAG_SUPPORTS_WRITE or Document.FLAG_SUPPORTS_COPY)
        }
        newRow().add(Document.COLUMN_DOCUMENT_ID, p.id)
            .add(Document.COLUMN_DISPLAY_NAME, p.name)
            .add(Document.COLUMN_MIME_TYPE, type)
            .add(Document.COLUMN_SIZE, if (e.folder) null else e.size.toLong())
            .add(Document.COLUMN_LAST_MODIFIED, e.modifiedMs.toLong().takeIf { it > 0 })
            .add(Document.COLUMN_FLAGS, can)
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
        return got ?: throw FileNotFoundException(say("It is gone"))
    }

    override fun openDocument(id: String, mode: String, signal: CancellationSignal?): ParcelFileDescriptor {
        val p = place(id)
        val how = ParcelFileDescriptor.parseMode(mode)
        val writes = how and ParcelFileDescriptor.MODE_WRITE_ONLY != 0
        var size = entry(p).size.toLong()
        if (how and ParcelFileDescriptor.MODE_TRUNCATE != 0 && size > 0) {
            missing { Wunoo.empty(p.on, p.path, PATIENCE) }
            size = 0
        }
        // One for each, so that nobody waits for what somebody else reads.
        val thread = HandlerThread("far file").apply { start() }
        val handler = Handler(thread.looper)
        val file = object : ProxyFileDescriptorCallback() {
            var reads = Wunoo.open(p.on, p.path)
            val writer = if (writes) Wunoo.write(p.on, p.path) else null
            var written = false

            // Apps write a little at a time. Much of it goes together, but none of it waits for long.
            val some = ByteArray(if (writes) TOGETHER else 0)
            var from = 0L
            var held = 0
            var lost = false
            val rest = Runnable { runCatching { hand() } }

            /** Once some of it is missing over there, nothing more is said to be well. */
            fun hand() {
                handler.removeCallbacks(rest)
                if (lost) throw ErrnoException("write", OsConstants.EIO)
                if (held == 0) return
                lost = true
                writer?.putNow(from.toULong(), if (held == some.size) some else some.copyOf(held), PATIENCE)
                held = 0
                lost = false
            }

            override fun onGetSize() = size

            override fun onRead(offset: Long, much: Int, data: ByteArray): Int = going("read") {
                // What was read before is no longer all that is in it.
                if (written) {
                    onFsync()
                    written = false
                    reads.close()
                    reads = Wunoo.open(p.on, p.path)
                }
                reads.readNow(offset.toULong(), much.toUInt(), PATIENCE).also { it.copyInto(data) }.size
            }

            override fun onWrite(offset: Long, much: Int, data: ByteArray): Int = going("write") {
                if (writer == null) throw ErrnoException("write", OsConstants.EBADF)
                if (offset != from + held || held + much > some.size) hand()
                if (held == 0) {
                    from = offset
                    handler.postDelayed(rest, MOMENT)
                }
                data.copyInto(some, held, 0, much)
                held += much
                if (held == some.size) hand()
                size = maxOf(size, offset + much)
                written = true
                much
            }

            override fun onFsync() = going("fsync") {
                hand()
                writer?.settleNow(PATIENCE) ?: Unit
            }

            override fun onRelease() {
                if (writer != null) {
                    // The app has long closed it, and thinks that all is well.
                    runCatching { onFsync() }.onFailure { Wunoo.toast(say("{} is not complete on {}. Save it again.", p.name, Wunoo.nameOf(p.on))) }
                    writer.close()
                    changed(p.folder)
                }
                reads.close()
                thread.quitSafely()
            }
        }
        val storage = context!!.getSystemService(StorageManager::class.java)
        // Reading, writing, or both: nothing else is of use here.
        return storage.openProxyFileDescriptor(how and ParcelFileDescriptor.MODE_READ_WRITE, file, handler)
    }

    private fun <T> going(what: String, does: () -> T): T = try {
        does()
    } catch (_: WunooException) {
        throw ErrnoException(what, OsConstants.EIO)
    }

    // Changes

    override fun createDocument(parent: String, type: String, name: String): String {
        val folder = type == Document.MIME_TYPE_DIR
        return put(place(parent), if (folder) name else named(name, type)) { Wunoo.make(it.on, it.path, folder, PATIENCE) }
    }

    override fun renameDocument(id: String, name: String): String {
        val p = place(id)
        val to = p.folder.with(plain(name))
        if (!missing { Wunoo.move(p.on, p.path, to.path, PATIENCE) }) throw FileNotFoundException(say("Something is called so there"))
        changed(p.folder)
        return to.id
    }

    override fun moveDocument(id: String, parent: String, target: String): String {
        val p = place(id)
        if (!target.startsWith("${p.on}/")) throw FileNotFoundException(say("It can only be copied to another device"))
        return put(place(target), p.name) { Wunoo.move(p.on, p.path, it.path, PATIENCE) }.also { changed(p.folder) }
    }

    /** That device does it by itself. If it cannot, whoever wants it reads the file and writes a new one. */
    override fun copyDocument(id: String, target: String): String {
        val p = place(id)
        if (!target.startsWith("${p.on}/")) throw FileNotFoundException(say("It can only be copied to another device"))
        val modified = entry(p).modifiedMs.takeIf { it > 0u }
        return put(place(target), p.name) { Wunoo.copy(p.on, p.path, it.path, modified, PATIENCE) }
    }

    override fun deleteDocument(id: String) {
        val p = place(id)
        missing { Wunoo.bin(p.on, p.path, PATIENCE) }
        revokeDocumentPermission(id)
        changed(p.folder)
    }

    /** With a number behind its name if something is called so there already. */
    private fun put(folder: Place, name: String, does: (Place) -> Boolean): String {
        val own = plain(name)
        val end = own.substringAfterLast('.', "").let { if (it.isEmpty() || own.startsWith(".$it")) "" else ".$it" }
        val all = generateSequence(0) { it + 1 }.take(100).map { folder.with(if (it == 0) own else "${own.removeSuffix(end)} ($it)$end") }
        val p = all.firstOrNull { missing { does(it) } } ?: throw FileNotFoundException(say("Too many are called so there"))
        changed(folder)
        return p.id
    }

    /** Apps say what is in it, and not always by the end of its name. */
    private fun named(name: String, type: String): String {
        val end = MimeTypeMap.getSingleton().getExtensionFromMimeType(type) ?: return name
        return if (type(name) == type || type == ANY) name else "$name.$end"
    }

    /** What has a meaning in the names of files. */
    private fun plain(name: String) = name.map { if (it == '/' || it == '\\' || it < ' ') '_' else it }.joinToString("").trim()

    /** Whoever shows that folder looks again. */
    private fun changed(folder: Place) {
        seen.remove(folder.id)
        context!!.contentResolver.notifyChange(DocumentsContract.buildChildDocumentsUri(AUTHORITY, folder.id), null)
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
            // So that whoever opens a document can also save it again, where that is allowed.
            val may = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
            return runCatching { c.startActivity(view.addFlags(may or Intent.FLAG_ACTIVITY_NEW_TASK)) }.isSuccess
        }

        private fun type(name: String): String {
            val end = name.substringAfterLast('.', "").lowercase()
            return MimeTypeMap.getSingleton().getMimeTypeFromExtension(end) ?: ANY
        }

        private const val ANY = "application/octet-stream"

        private const val AUTHORITY = "app.wunoo.folders"
        /** As the places of what was copied begin, see `copied.rs` in the core. */
        private const val COPIED = ".copied/"
        /** Nobody wants to wait any longer for a device that does not answer. */
        private const val PATIENCE = 10_000u
        private const val FRESH = 60_000_000_000L

        /** So much of what is written goes together, or what came within so many milliseconds. */
        private const val TOGETHER = 256 * 1024
        private const val MOMENT = 300L

        private val ROOT = arrayOf(Root.COLUMN_ROOT_ID, Root.COLUMN_DOCUMENT_ID, Root.COLUMN_TITLE, Root.COLUMN_SUMMARY, Root.COLUMN_ICON, Root.COLUMN_FLAGS)
        private val DOCUMENT = arrayOf(
            Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE, Document.COLUMN_SIZE,
            Document.COLUMN_LAST_MODIFIED, Document.COLUMN_FLAGS,
        )

        /** Files that were copied on a device that is there. */
        private fun copied(s: WunooState) = s.copied?.takeIf { c -> s.online.any { it.id == c.on } }

        /** Android asks again whenever there are others. */
        suspend fun watch(c: Context) =
            Wunoo.state.map { s -> s.online.filter { it.id in s.lends }.map { Triple(it.id, it.name, s.lends[it.id]) } to copied(s) }.distinctUntilChanged()
                .collect { c.contentResolver.notifyChange(DocumentsContract.buildRootsUri(AUTHORITY), null) }
    }
}
