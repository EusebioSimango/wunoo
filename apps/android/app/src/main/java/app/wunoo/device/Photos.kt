package app.wunoo.device

import app.wunoo.say
import android.Manifest.permission
import android.content.ContentUris
import android.content.Context
import android.content.pm.PackageManager
import android.database.ContentObserver
import android.graphics.Bitmap
import android.media.ThumbnailUtils
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore.Images.Media
import android.util.Size
import androidx.core.content.ContextCompat
import app.wunoo.Files
import app.wunoo.Wunoo
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import uniffi.wunoo.Msg
import uniffi.wunoo.Photo
import java.io.ByteArrayOutputStream

/** The latest pictures and screenshots, for other devices to look through. */
object Photos {
    /** What to ask for. From Android 14 on, people can also pick just some pictures. */
    val permissions: Array<String> = when {
        Build.VERSION.SDK_INT >= 34 -> arrayOf(permission.READ_MEDIA_IMAGES, permission.READ_MEDIA_VISUAL_USER_SELECTED)
        Build.VERSION.SDK_INT >= 33 -> arrayOf(permission.READ_MEDIA_IMAGES)
        else -> arrayOf(permission.READ_EXTERNAL_STORAGE)
    }

    /** The same, and for what others keep, see [Keep]: videos, and where something was taken. */
    val more: Array<String> = buildList {
        addAll(permissions)
        if (Build.VERSION.SDK_INT >= 33) add(permission.READ_MEDIA_VIDEO)
        add(permission.ACCESS_MEDIA_LOCATION)
    }.toTypedArray()

    fun allowed(c: Context) =
        permissions.any { ContextCompat.checkSelfPermission(c, it) == PackageManager.PERMISSION_GRANTED }

    /** Devices that are looking, until they leave. */
    private val watching = mutableSetOf<String>()
    private var observer: ContentObserver? = null
    private val main = Handler(Looper.getMainLooper())
    private val one = Mutex()

    /** Reading a picture costs time and battery, and most stay the same from one look to the next. */
    private val thumbs = object : LinkedHashMap<Long, ByteArray>(64, .75f, true) {
        override fun removeEldestEntry(e: Map.Entry<Long, ByteArray>) = size > 60
    }

    fun ask(c: Context, peer: String) {
        synchronized(watching) { watching += peer }
        main.post { watch(c) }
        tell(c, listOf(peer))
    }

    fun gone(c: Context, peer: String) {
        val none = synchronized(watching) { watching.remove(peer) && watching.isEmpty() }
        if (none) main.post {
            observer?.let(c.contentResolver::unregisterContentObserver)
            observer = null
        }
    }

    /** The answer changed: something was allowed or no longer is. */
    fun permissionChanged(c: Context) {
        Keep.permissionChanged(c)
        val all = synchronized(watching) { watching.toList() }
        if (all.isEmpty()) return
        main.post { watch(c) }
        tell(c, all)
    }

    fun send(c: Context, peer: String, id: String) {
        val uri = id.toLongOrNull()?.let { ContentUris.withAppendedId(Media.EXTERNAL_CONTENT_URI, it) }
        // Only pictures can be asked for, and only while that is allowed.
        val file = uri?.takeIf { allowed(c) }?.let { Files.open(c, it) }
        if (file == null) Wunoo.send(Msg.Problem(say("That photo is no longer on {}", Wunoo.state.value.name)), peer)
        else Wunoo.answer(listOf(file), peer)
    }

    private fun watch(c: Context) {
        if (observer != null || !allowed(c)) return
        // A picture is announced several times while it is being written.
        val news = Runnable { tell(c, synchronized(watching) { watching.toList() }) }
        observer = object : ContentObserver(main) {
            override fun onChange(self: Boolean) {
                main.removeCallbacks(news)
                main.postDelayed(news, 800)
            }
        }.also { c.contentResolver.registerContentObserver(Media.EXTERNAL_CONTENT_URI, true, it) }
    }

    private fun tell(c: Context, to: List<String>) {
        Wunoo.scope.launch(Dispatchers.IO) {
            one.withLock {
                val ok = allowed(c)
                val msg = Msg.Photos(ok, if (ok) latest(c) else emptyList())
                to.forEach { Wunoo.send(msg, it) }
            }
        }
    }

    private fun latest(c: Context): List<Photo> = buildList {
        val columns = arrayOf(Media._ID, Media.DISPLAY_NAME, Media.DATE_ADDED)
        // What came from another device is there already.
        val where = "${Media.RELATIVE_PATH} NOT LIKE ? AND ${Media.IS_PENDING} = 0"
        c.contentResolver.query(
            Media.EXTERNAL_CONTENT_URI, columns, where, arrayOf("Download/Wunoo/%"), "${Media.DATE_ADDED} DESC, ${Media._ID} DESC",
        )?.use {
            while (size < COUNT && it.moveToNext()) {
                val id = it.getLong(0)
                val thumb = thumbs[id] ?: small(c, id)?.also { t -> thumbs[id] = t } ?: continue
                add(Photo(id.toString(), it.getString(1) ?: "photo", (it.getLong(2) * 1000).toULong(), thumb))
            }
        }
    }

    private fun small(c: Context, id: Long): ByteArray? = runCatching {
        val uri = ContentUris.withAppendedId(Media.EXTERNAL_CONTENT_URI, id)
        val all = c.contentResolver.loadThumbnail(uri, Size(480, 480), null)
        val square = ThumbnailUtils.extractThumbnail(all, SIDE, SIDE)
        ByteArrayOutputStream().also { square.compress(Bitmap.CompressFormat.JPEG, 80, it) }.toByteArray()
    }.getOrNull()

    private const val COUNT = 18
    private const val SIDE = 240
}
