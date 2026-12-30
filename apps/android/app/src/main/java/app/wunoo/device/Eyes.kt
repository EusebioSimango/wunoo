package app.wunoo.device

import android.graphics.BitmapFactory
import android.media.MediaCodec
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.util.Log
import android.view.Surface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import app.wunoo.Wunoo
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import kotlinx.coroutines.flow.MutableStateFlow
import uniffi.wunoo.Picture
import uniffi.wunoo.PointerShape
import uniffi.wunoo.Viewer

/** Turns the video from another device into pictures on a surface. */
class Eyes(val id: String) : Viewer {
    /** Of what there is to see. Null before the first picture. */
    val size = MutableStateFlow<Pair<Int, Int>?>(null)

    /** Nothing is heard from there, and the picture is old. */
    val quiet = MutableStateFlow(false)

    override fun onQuiet(quiet: Boolean) {
        this.quiet.value = quiet
    }

    // The pointer. It is drawn here, so that it never has to wait for a picture.

    /** What it looks like, and the point in it that points. */
    class Shape(val image: ImageBitmap, val tip: Offset)

    /** In parts of the width and height. */
    class Pointer(val x: Float, val y: Float, val shape: Shape)

    var pointer by mutableStateOf<Pointer?>(null)
        private set
    private val shapes = mutableMapOf<UInt, Shape>()
    private var pointed = Triple(0f, 0f, 0u)

    override fun onShape(shape: PointerShape) {
        val image = BitmapFactory.decodeByteArray(shape.png, 0, shape.png.size) ?: return
        synchronized(shapes) {
            shapes[shape.id] = Shape(image.asImageBitmap(), Offset(shape.hotX.toFloat(), shape.hotY.toFloat()))
            // On a busy link the pointer overtakes it.
            if (pointed.third == shape.id) point()
        }
    }

    override fun onPointer(x: Float, y: Float, shape: UInt) = synchronized(shapes) {
        pointed = Triple(x, y, shape)
        point()
    }

    private fun point() {
        val (x, y, shape) = pointed
        pointer = if (shape == 0u) null else (shapes[shape] ?: pointer?.shape)?.let { Pointer(x, y, it) }
    }

    // The pictures

    private data class Kind(val width: Int, val height: Int, val hevc: Boolean)

    private var place: Surface? = null
    private var surface: Surface? = null
    private var codec: MediaCodec? = null
    private var kind: Kind? = null
    /** The codec has made a picture. */
    private var begun = AtomicBoolean()

    /** Where it is to be seen now, if anywhere. */
    val shownOn: Surface? get() = synchronized(this) { surface?.takeIf { it.isValid && codec != null } }

    /** What came before there was a place to show it. On a slow link it took its time to get here. */
    private var early: MutableList<Picture>? = mutableListOf()

    /** Where to show it, or nowhere for now. */
    fun on(s: Surface?) {
        synchronized(this) {
            release()
            surface = null
            place = s
        }
        if (s != null) thread(name = "first pictures") { begin(s) }
    }

    @Synchronized private fun begin(s: Surface) {
        if (place !== s) return
        surface = s
        val first = early.orEmpty()
        early = null
        if (first.isEmpty() || !first.all { onPicture(it, false) }) Wunoo.refreshScreen(id)
    }

    @Synchronized override fun onPicture(picture: Picture, last: Boolean): Boolean {
        val now = Kind(picture.width.toInt(), picture.height.toInt(), picture.hevc)
        if (picture.key) size.value = now.width to now.height
        val s = surface?.takeIf { it.isValid }
        if (s == null) {
            early?.let {
                if (picture.key) it.clear()
                it += picture
                if (it.size > MANY) early = null
            }
            // Nobody looks. There will be a new beginning when somebody does.
            return true
        }
        if (picture.key && now != kind) release()
        val c = codec ?: if (!picture.key) return false else runCatching { open(now, s) }.getOrElse {
            Log.e("wunoo", "no way to see video", it)
            return true
        }
        return runCatching {
            // The first one takes its time. To begin anew because of that would only take longer.
            val i = c.dequeueInputBuffer(if (begun.get()) WAIT else WAIT_FIRST)
            // It cannot keep up. What is lost here would be missed by all that follows.
            if (i < 0) {
                Log.i("wunoo", "begins anew, as it cannot keep up")
                release()
                return false
            }
            c.getInputBuffer(i)!!.put(picture.data)
            c.queueInputBuffer(i, 0, picture.data.size, System.nanoTime() / 1000, 0)
            true
        }.getOrElse {
            Log.w("wunoo", "cannot make sense of a picture", it)
            release()
            false
        }
    }

    private fun open(k: Kind, s: Surface): MediaCodec {
        val c = runCatching { open(k, s, true) }.getOrElse {
            Log.w("wunoo", "this phone wants to see video its own way", it)
            open(k, s, false)
        }
        codec = c
        kind = k
        val there = AtomicBoolean().also { begun = it }
        thread(name = "pictures") {
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_DISPLAY)
            val info = MediaCodec.BufferInfo()
            // Until it is released.
            runCatching {
                while (true) {
                    var i = c.dequeueOutputBuffer(info, 100_000)
                    if (i < 0) continue
                    there.set(true)
                    // Of those that come together only the newest is worth the time of the display.
                    while (true) {
                        val newer = c.dequeueOutputBuffer(info, 0)
                        if (newer < 0) break
                        c.releaseOutputBuffer(i, false)
                        i = newer
                    }
                    c.releaseOutputBuffer(i, true)
                }
            }
        }
        return c
    }

    private fun open(k: Kind, s: Surface, atOnce: Boolean): MediaCodec {
        val type = if (k.hevc) MediaFormat.MIMETYPE_VIDEO_HEVC else MediaFormat.MIMETYPE_VIDEO_AVC
        val f = MediaFormat.createVideoFormat(type, k.width, k.height).apply {
            setInteger(MediaFormat.KEY_PRIORITY, 0)
            setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, LARGEST)
            if (atOnce) {
                setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
                // More than there will be, so that each one is done sooner.
                setInteger(MediaFormat.KEY_OPERATING_RATE, 240)
                AT_ONCE.forEach { setInteger(it, 1) }
            }
        }
        val c = MediaCodec.createDecoderByType(type)
        try {
            c.configure(f, s, null, 0)
            c.setOnFrameRenderedListener({ _, us, ns -> shown(ns / 1000 - us) }, Handler(Looper.getMainLooper()))
            c.start()
        } catch (e: Exception) {
            c.release()
            throw e
        }
        Log.i("wunoo", "sees ${k.width}x${k.height} with ${c.name}")
        return c
    }

    /** Microseconds from when a picture got here until it was on the display. */
    private val times = mutableListOf<Long>()

    private fun shown(us: Long) {
        times += us
        if (times.size < 300) return
        times.sort()
        // How fast that is can only be known from real phones.
        Log.d("wunoo", "300 pictures: on the display after ${times[150] / 1000} ms, one of ten after ${times[270] / 1000} ms")
        times.clear()
    }

    private fun release() {
        codec?.let { runCatching { it.stop() }; it.release() }
        codec = null
        kind = null
    }

    override fun onEnd() {
        synchronized(this) { release() }
        Screens.gone(id)
    }

    companion object {
        private const val WAIT = 200_000L
        private const val WAIT_FIRST = 1_000_000L
        private const val MANY = 120
        /** Of one picture. Some decoders make room for less than a large first one takes. */
        private const val LARGEST = 2 shl 20

        /**
         * Decoders like to have a few pictures before they begin. Each maker of chips has another
         * word for not doing so, and they leave alone what they do not know.
         */
        private val AT_ONCE = listOf(
            "vdec-lowlatency",
            "vendor.qti-ext-dec-low-latency.enable",
            "vendor.qti-ext-dec-picture-order.enable",
            "vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-req",
            "vendor.rtc-ext-dec-low-latency.enable",
            "vendor.low-latency.enable",
        )

        /** Whether a chip of this phone does it, rather than its processor. */
        fun knows(type: String, making: Boolean) = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.any { c ->
            c.isEncoder == making && c.isHardwareAccelerated && c.supportedTypes.any { it.equals(type, true) }
        }

        /** Video that takes half as much on its way. */
        val hevc by lazy {
            knows(MediaFormat.MIMETYPE_VIDEO_HEVC, false) || !knows(MediaFormat.MIMETYPE_VIDEO_AVC, false)
        }
    }
}
