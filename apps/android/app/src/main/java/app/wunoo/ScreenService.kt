package app.wunoo

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.graphics.PixelFormat
import android.media.ImageReader
import android.media.MediaCodec
import android.media.MediaCodecInfo.CodecCapabilities
import android.media.MediaCodecInfo.EncoderCapabilities
import android.media.MediaFormat
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.util.Log
import android.view.Surface
import android.view.WindowManager
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import app.wunoo.device.Eyes
import app.wunoo.device.Hurry
import app.wunoo.device.Notices
import app.wunoo.device.Screens
import java.nio.ByteBuffer
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import uniffi.wunoo.Picture
import uniffi.wunoo.Show
import uniffi.wunoo.Watched

/** While another device sees the screen of this phone. */
class ScreenService : Service() {
    private val thread = HandlerThread("screen")
    private lateinit var handler: Handler
    private var request: Screens.Request? = null
    private var projection: MediaProjection? = null
    private var video: Video? = null
    private val hurry by lazy { Hurry(this) }

    override fun onCreate() {
        super.onCreate()
        thread.start()
        handler = Handler(thread.looper)
    }

    override fun onStartCommand(i: Intent?, flags: Int, startId: Int): Int {
        val r = i?.let { Screens.Request.of(it) }
        if (r == null) {
            stopSelf()
            return START_NOT_STICKY
        }
        when (i.action) {
            BEGIN -> {
                ServiceCompat.startForeground(
                    this, Notices.ID_SCREEN, Notices.shown(this, Wunoo.nameOf(r.peer)),
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION,
                )
                // One at a time: a new one takes over.
                video?.stop()
                video = null
                val old = projection
                request = r
                @Suppress("DEPRECATION") val yes = i.getParcelableExtra<Intent>("yes")!!
                projection = getSystemService(MediaProjectionManager::class.java).getMediaProjection(RESULT_OK, yes)?.also {
                    it.registerCallback(object : MediaProjection.Callback() {
                        // From the mark in the status bar, or the phone was locked.
                        override fun onStop() {
                            if (projection === it) stopSelf()
                        }
                    }, handler)
                }
                old?.stop()
                Wunoo.shownTo(r.peer)
                if (!r.offered) show(r)
            }
            SHOW -> if (r.id == request?.id) show(r)
        }
        return START_NOT_STICKY
    }

    private fun show(r: Screens.Request) {
        val p = projection ?: return stopSelf()
        val v = Video(this, handler) { if (video === it) stopSelf() }
        video = v
        hurry.begin()
        if (!v.start(p, r)) stopSelf()
    }

    /** Turned. */
    override fun onConfigurationChanged(c: Configuration) {
        super.onConfigurationChanged(c)
        video?.turned()
    }

    override fun onDestroy() {
        video?.stop()
        video = null
        projection?.stop()
        projection = null
        Wunoo.shownTo(null)
        hurry.end()
        handler.post { thread.quitSafely() }
        super.onDestroy()
    }

    override fun onBind(i: Intent?): IBinder? = null

    companion object {
        private const val RESULT_OK = -1
        private const val BEGIN = "begin"
        private const val SHOW = "show"

        private fun intent(c: Context, what: String, r: Screens.Request) =
            r.into(Intent(c, ScreenService::class.java)).setAction(what)

        fun begin(c: Context, r: Screens.Request, yes: Intent) =
            ContextCompat.startForegroundService(c, intent(c, BEGIN, r).putExtra("yes", yes))

        /** The other device looks now. */
        fun show(c: Context, r: Screens.Request) {
            // It runs already, so this is allowed from behind.
            runCatching { c.startService(intent(c, SHOW, r)) }.onFailure { Log.w("wunoo", "cannot show the screen", it) }
        }

        fun stop(c: Context) {
            c.stopService(Intent(c, ScreenService::class.java))
        }
    }
}

/** Takes the pictures: as good, and as many, as get there in time. */
private class Video(val context: Context, val handler: Handler, val over: (Video) -> Unit) : Watched {
    private var display: VirtualDisplay? = null
    private var codec: MediaCodec? = null
    private var surface: Surface? = null
    private var size = 0 to 0
    private var head = ByteArray(0)
    private var rate = MOST
    /** Looks the same with half as much, if both devices know it. */
    private var hevc = false
    /** Nothing new is made into video until what is on its way has got there. */
    private var resting = false
    private var outputs = 0
    /** Where the display draws when it is not for the video. */
    private var spare: ImageReader? = null
    @Volatile private var show: Show? = null
    @Volatile private var ended = false

    fun start(p: MediaProjection, r: Screens.Request): Boolean {
        val s = Wunoo.showScreen(r.peer, r.id, this) ?: return false
        show = s
        rate = fitting(s)
        hevc = r.hevc && Eyes.knows(MediaFormat.MIMETYPE_VIDEO_HEVC, true)
        handler.post {
            attempt {
                encode()
                display = p.createVirtualDisplay(
                    "Wunoo", size.first, size.second, context.resources.configuration.densityDpi,
                    DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, surface, null, handler,
                )
            }
        }
        return true
    }

    fun turned() {
        handler.post {
            val d = display ?: return@post
            if (ended || fit() == size) return@post
            attempt {
                val (oldCodec, oldSurface) = codec to surface
                encode()
                d.resize(size.first, size.second, context.resources.configuration.densityDpi)
                d.surface = surface
                resting = false
                spare?.close()
                spare = null
                oldCodec?.release()
                oldSurface?.release()
            }
        }
    }

    private fun attempt(what: () -> Unit) = runCatching(what).onFailure {
        Log.e("wunoo", "cannot take pictures of the screen", it)
        over(this)
    }

    /** The shape of the screen, in sizes that encoders like. */
    private fun fit(): Pair<Int, Int> {
        val b = context.getSystemService(WindowManager::class.java).maximumWindowMetrics.bounds
        val (long, short) = max(b.width(), b.height()) to min(b.width(), b.height())
        // Black bars at the sides show where the shapes differ, so it is the closest one.
        val best = (min(long, LONGEST) / 16 downTo min(long, LONGEST) * 4 / 5 / 16).map { it * 16 }
            .minBy { l -> val s = l.toFloat() * short / long; abs(s - (s / 16 + .5f).toInt() * 16) / s }
        val other = (best.toFloat() * short / long / 16 + .5f).toInt() * 16
        return if (b.width() > b.height()) best to other else other to best
    }

    private fun encode() {
        size = fit()
        val type = if (hevc) MediaFormat.MIMETYPE_VIDEO_HEVC else MediaFormat.MIMETYPE_VIDEO_AVC
        val f = MediaFormat.createVideoFormat(type, size.first, size.second).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, rate)
            setInteger(MediaFormat.KEY_FRAME_RATE, FPS)
            setFloat(MediaFormat.KEY_MAX_FPS_TO_ENCODER, FPS.toFloat())
            // As fast as it can, rather than just in time.
            setInteger(MediaFormat.KEY_OPERATING_RATE, FPS * 2)
            // Asked for when needed.
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 3600)
            // What stands still gets sharper.
            setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 120_000)
            setInteger(MediaFormat.KEY_BITRATE_MODE, EncoderCapabilities.BITRATE_MODE_VBR)
            setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
            setInteger(MediaFormat.KEY_LATENCY, 1)
            setInteger(MediaFormat.KEY_PRIORITY, 0)
            setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709)
            setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED)
            setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO)
        }
        val c = MediaCodec.createEncoderByType(type)
        c.setCallback(object : MediaCodec.Callback() {
            override fun onInputBufferAvailable(c: MediaCodec, i: Int) = Unit
            override fun onOutputBufferAvailable(c: MediaCodec, i: Int, info: MediaCodec.BufferInfo) {
                if (c !== codec) return
                runCatching {
                    c.getOutputBuffer(i)?.let { out(it, info) }
                    c.releaseOutputBuffer(i, false)
                }
            }
            override fun onOutputFormatChanged(c: MediaCodec, f: MediaFormat) = Unit
            override fun onError(c: MediaCodec, e: MediaCodec.CodecException) {
                Log.e("wunoo", "video of the screen failed", e)
                if (c === codec) over(this@Video)
            }
        }, handler)
        c.configure(f, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        surface = c.createInputSurface()
        codec = c
        head = ByteArray(0)
        c.start()
    }

    private fun out(b: ByteBuffer, info: MediaCodec.BufferInfo) {
        if (info.size == 0) return
        b.position(info.offset).limit(info.offset + info.size)
        val data = ByteArray(info.size).also { b.get(it) }
        if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0) {
            head = data
            return
        }
        val key = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
        val s = show ?: return
        // Whoever begins here needs to know what kind of video it is.
        val whole = if (key && !starts(data)) head + data else data
        if (!s.send(Picture(size.first.toUShort(), size.second.toUShort(), key, hevc, whole))) return over(this)
        // Each step makes the encoder think again, so not for every little change.
        val fits = fitting(s)
        if (fits < rate * .92 || fits > rate * 1.12) {
            rate = fits
            set(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, rate)
        }
        outputs++
        if (!resting && s.wait() > PAUSE) {
            resting = true
            set(MediaCodec.PARAMETER_KEY_SUSPEND, 1)
            handler.postDelayed(resume, s.wait().toLong())
        }
    }

    private fun fitting(s: Show) = s.rate().toInt().coerceAtMost(MOST)

    private val resume = object : Runnable {
        override fun run() {
            val s = show ?: return
            if (!resting || ended) return
            val left = s.wait().toLong()
            if (left > 0) {
                handler.postDelayed(this, left)
                return
            }
            resting = false
            set(MediaCodec.PARAMETER_KEY_SUSPEND, 0)
            // What was missed may have been the last that moved.
            unlessMoving()
        }
    }

    /** Whether it says itself what kind of video it is. */
    private fun starts(d: ByteArray): Boolean {
        val at = if (d.size > 4 && d[2].toInt() == 1) 3 else 4
        return d.size > at && if (hevc) d[at].toInt() shr 1 and 63 == 32 else d[at].toInt() and 31 == 7
    }

    private fun more() {
        set(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0)
        unlessMoving()
    }

    /** Takes the screen as it is now, if nothing moves on it that would do so. */
    private fun unlessMoving() {
        val before = outputs
        handler.postDelayed({ if (outputs == before && !resting) again() }, 40)
    }

    /**
     * A display draws all of its picture when it gets another surface. Without any it would go
     * off, and begin with black.
     */
    private fun again() {
        val d = display ?: return
        val aside = spare ?: ImageReader.newInstance(size.first, size.second, PixelFormat.RGBA_8888, 2).also { spare = it }
        d.surface = aside.surface
        handler.postDelayed({
            if (display === d && !ended) d.surface = surface
        }, 30)
    }

    private fun set(key: String, value: Int) = runCatching { codec?.setParameters(Bundle().apply { putInt(key, value) }) }

    fun stop() {
        ended = true
        show?.stop()
        handler.post {
            display?.release()
            display = null
            runCatching { codec?.stop() }
            codec?.release()
            codec = null
            surface?.release()
            spare?.close()
            show?.close()
            show = null
        }
    }

    override fun onKeyWanted() {
        handler.post { if (!ended) more() }
    }

    override fun onEnd() {
        if (!ended) handler.post { over(this) }
    }

    private companion object {
        const val LONGEST = 1600
        const val MOST = 24_000_000
        const val FPS = 60
        /** Milliseconds that are worth a pause. Pictures are not all equally far apart. */
        const val PAUSE = 14u
    }
}
