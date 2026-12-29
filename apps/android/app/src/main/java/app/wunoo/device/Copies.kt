package app.wunoo.device

import app.wunoo.say
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.ContentProvider
import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.content.res.AssetFileDescriptor
import android.database.Cursor
import android.database.MatrixCursor
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.CancellationSignal
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelFileDescriptor
import android.os.PersistableBundle
import android.os.ProxyFileDescriptorCallback
import android.os.storage.StorageManager
import android.provider.OpenableColumns
import android.system.ErrnoException
import android.system.OsConstants
import android.util.Log
import app.wunoo.Wunoo
import uniffi.wunoo.Msg
import java.io.ByteArrayOutputStream
import java.io.FileNotFoundException
import kotlin.math.max

/**
 * Pictures that were copied, both ways. The clipboard only has the address of one that comes from
 * another device: the picture itself comes over once somebody pastes it. It is in memory only.
 */
class Copies : ContentProvider() {
    /** One that was copied on [peer]. */
    class Copy(val peer: String, val name: ByteArray, val kind: String, val size: Long, val glimpse: ByteArray) {
        val id = name.joinToString("") { "%02x".format(it) }
        private var all: ByteArray? = null

        /** Waits until it is there. Most apps want it more than once. */
        @Synchronized fun whole(): ByteArray = all ?: Wunoo.copied(peer, name, PATIENCE).also { all = it }
    }

    override fun onCreate() = true
    override fun getType(uri: Uri) = of(uri)?.kind
    override fun getStreamTypes(uri: Uri, filter: String) =
        of(uri)?.kind?.takeIf { ClipDescription.compareMimeTypes(it, filter) }?.let { arrayOf(it) }

    override fun query(uri: Uri, columns: Array<String>?, where: String?, args: Array<String>?, order: String?): Cursor? {
        val c = of(uri) ?: return null
        val all = columns ?: arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        return MatrixCursor(all, 1).apply {
            addRow(all.map {
                when (it) {
                    OpenableColumns.DISPLAY_NAME -> say("Picture.") + if (c.kind == "image/jpeg") "jpg" else c.kind.substringAfter('/')
                    OpenableColumns.SIZE -> c.size
                    else -> null
                }
            })
        }
    }

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") throw FileNotFoundException("it can only be read")
        val c = of(uri) ?: throw FileNotFoundException("something else was copied since")
        return hand(c.size) { c.whole() }
    }

    override fun openTypedAssetFile(uri: Uri, filter: String, how: Bundle?, stop: CancellationSignal?): AssetFileDescriptor? {
        // Whoever says how large it should be only shows it, such as the keyboard, which offers it.
        val small = of(uri)?.glimpse?.takeIf { it.isNotEmpty() && how?.containsKey(ContentResolver.EXTRA_SIZE) == true }
        return if (small != null) AssetFileDescriptor(hand(small.size.toLong()) { small }, 0, small.size.toLong())
        else AssetFileDescriptor(openFile(uri, "r"), 0, AssetFileDescriptor.UNKNOWN_LENGTH)
    }

    /** A file that is not there yet: whoever reads it waits, and nobody who only opens it. */
    private fun hand(size: Long, bytes: () -> ByteArray): ParcelFileDescriptor =
        context!!.getSystemService(StorageManager::class.java).openProxyFileDescriptor(
            ParcelFileDescriptor.MODE_READ_ONLY,
            object : ProxyFileDescriptorCallback() {
                override fun onGetSize() = size
                override fun onRelease() = Unit
                override fun onRead(from: Long, much: Int, into: ByteArray): Int {
                    val all = runCatching(bytes).getOrElse {
                        Log.i("wunoo", "what was copied did not come: ${it.message}")
                        throw ErrnoException("read", OsConstants.EIO)
                    }
                    val n = (all.size - from).coerceIn(0, much.toLong()).toInt()
                    if (n > 0) all.copyInto(into, 0, from.toInt(), from.toInt() + n)
                    return n
                }
            },
            readers,
        )

    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, where: String?, args: Array<String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, where: String?, args: Array<String>?) = 0

    companion object {
        private const val PATIENCE = 60_000u
        /** As the core has it. */
        private const val MOST = 16 shl 20
        /** Longer sides are made shorter, if it has to be changed anyway. */
        private const val LONGEST = 4096
        private const val GLIMPSE = 256

        @Volatile private var latest: Copy? = null
        private val readers by lazy { Handler(HandlerThread("copies").apply { start() }.looper) }

        private fun of(uri: Uri) = latest?.takeIf { it.id == uri.lastPathSegment }

        /** Something was copied on another device, and can be pasted here now. */
        fun take(c: Context, peer: String, m: Msg.Copied) {
            val copy = Copy(peer, m.name, m.kind, m.size.toLong(), m.glimpse)
            latest = copy
            val uri = Uri.Builder().scheme("content").authority("${c.packageName}.copies").appendPath(copy.id).build()
            val clip = ClipData(ClipDescription("Wunoo", arrayOf(m.kind)), ClipData.Item(uri))
            // As with text: nobody who holds this phone has copied it.
            if (Build.VERSION.SDK_INT >= 33) clip.description.extras = PersistableBundle().apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
            c.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
        }

        /** What is in the clipboard of this phone, if it is a picture. */
        fun picture(c: Context): Uri? {
            val clip = c.getSystemService(ClipboardManager::class.java).primaryClip ?: return null
            val uri = clip.takeIf { it.itemCount > 0 }?.getItemAt(0)?.uri ?: return null
            val kind = runCatching { c.contentResolver.getType(uri) }.getOrNull() ?: clip.description.takeIf { it.mimeTypeCount > 0 }?.getMimeType(0)
            return uri.takeIf { kind?.startsWith("image/") == true }
        }

        /** Gives it to the other devices. False if it cannot be read, or nobody is there. Not on the main thread. */
        fun send(c: Context, uri: Uri): Boolean = runCatching {
            val all = c.contentResolver.openInputStream(uri)!!.use { it.readNBytes(MOST + 1) }
            var size = 0 to 0
            val source = ImageDecoder.createSource(c.contentResolver, uri)
            val plain = ImageDecoder.decodeBitmap(source) { d, info, _ ->
                size = info.size.width to info.size.height
                d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                val by = max(info.size.width, info.size.height) / LONGEST.toFloat()
                if (by > 1) d.setTargetSize((info.size.width / by).toInt().coerceAtLeast(1), (info.size.height / by).toInt().coerceAtLeast(1))
            }
            // These two are known everywhere, and go as they are.
            val kind = when {
                all.size > MOST -> null
                all.size > 8 && all[0] == 0x89.toByte() && all[1] == 'P'.code.toByte() -> "image/png"
                all.size > 3 && all[0] == 0xff.toByte() && all[1] == 0xd8.toByte() -> "image/jpeg"
                else -> null
            }
            val small = GLIMPSE.toFloat() / max(plain.width, plain.height)
            val glimpse = if (small < 1) Bitmap.createScaledBitmap(plain, (plain.width * small).toInt().coerceAtLeast(1), (plain.height * small).toInt().coerceAtLeast(1), true) else plain
            val (to, bytes) = if (kind != null) kind to all else {
                size = plain.width to plain.height
                if (plain.hasAlpha()) "image/png" to pressed(plain, Bitmap.CompressFormat.PNG, 100) else "image/jpeg" to pressed(plain, Bitmap.CompressFormat.JPEG, 92)
            }
            Wunoo.copy(to, size.first, size.second, bytes, pressed(glimpse, Bitmap.CompressFormat.JPEG, 70))
        }.onFailure { Log.w("wunoo", "cannot send what was copied", it) }.getOrDefault(false)

        private fun pressed(b: Bitmap, how: Bitmap.CompressFormat, quality: Int) =
            ByteArrayOutputStream().also { b.compress(how, quality, it) }.toByteArray()
    }
}
