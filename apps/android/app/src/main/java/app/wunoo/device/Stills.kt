package app.wunoo.device

import android.content.ContentValues
import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.provider.MediaStore.Images.Media
import android.util.Log
import android.view.PixelCopy
import android.view.Surface
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.coroutines.resume
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext

/** Pictures that somebody keeps of what a screen or a camera shows. They go to the photos of this phone. */
object Stills {
    class Kept(val look: ImageBitmap, val at: Uri)

    /** What is to be seen on [from] now; null if that does not work. */
    suspend fun keep(c: Context, from: Surface, size: Pair<Int, Int>, device: String, camera: Boolean): Kept? {
        val b = runCatching { Bitmap.createBitmap(size.first, size.second, Bitmap.Config.ARGB_8888) }.getOrNull() ?: return null
        val copied = suspendCancellableCoroutine { k ->
            val done = PixelCopy.OnPixelCopyFinishedListener { if (k.isActive) k.resume(it == PixelCopy.SUCCESS) }
            runCatching { PixelCopy.request(from, b, done, Handler(Looper.getMainLooper())) }.onFailure { if (k.isActive) k.resume(false) }
        }
        if (!copied) return null
        return withContext(Dispatchers.IO) {
            runCatching { Kept(small(b).asImageBitmap(), save(c, b, device, camera)) }
                .onFailure { Log.w("wunoo", "cannot keep a picture", it) }.getOrNull()
        }
    }

    private fun small(b: Bitmap): Bitmap {
        val k = (280f / maxOf(b.width, b.height)).coerceAtMost(1f)
        return Bitmap.createScaledBitmap(b, (b.width * k).toInt().coerceAtLeast(1), (b.height * k).toInt().coerceAtLeast(1), true)
    }

    private fun save(c: Context, b: Bitmap, device: String, camera: Boolean): Uri {
        val name = device.map { if (it.isISOControl() || it in "/\\:*?\"<>|") ' ' else it }.joinToString("").trim()
        val all = c.contentResolver
        val v = ContentValues().apply {
            put(Media.DISPLAY_NAME, "$name ${SimpleDateFormat("yyyy-MM-dd HH.mm.ss", Locale.ROOT).format(Date())}.${if (camera) "jpg" else "png"}")
            put(Media.MIME_TYPE, if (camera) "image/jpeg" else "image/png")
            put(Media.RELATIVE_PATH, "${Environment.DIRECTORY_PICTURES}/Wunoo")
            put(Media.IS_PENDING, 1)
        }
        val at = checkNotNull(all.insert(Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY), v)) { "no place for it" }
        runCatching {
            // Letters stay as sharp as they are. In what a camera sees nobody notices, and it is much smaller.
            checkNotNull(all.openOutputStream(at)).use { b.compress(if (camera) Bitmap.CompressFormat.JPEG else Bitmap.CompressFormat.PNG, 93, it) }
            all.update(at, ContentValues().apply { put(Media.IS_PENDING, 0) }, null, null)
        }.onFailure { all.delete(at, null, null) }.getOrThrow()
        return at
    }
}
