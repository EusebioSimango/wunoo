package app.wunoo

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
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

    override fun onCreate() {
        super.onCreate()
        thread.start()
        handler = Handler(thread.looper)
    }

    override fun onStartCommand(i: Intent?, flags: Int, startId: Int): Int {
        val r = i?.let { Screens.Request(it.getStringExtra("id")!!, it.getStringExtra("peer")!!, it.getBooleanExtra("offered", false)) }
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
        handler.post { thread.quitSafely() }
        super.onDestroy()
    }

    override fun onBind(i: Intent?): IBinder? = null

    companion object {
        private const val RESULT_OK = -1
        private const val BEGIN = "begin"
        private const val SHOW = "show"

        private fun intent(c: Context, what: String, r: Screens.Request) = Intent(c, ScreenService::class.java)
            .setAction(what).putExtra("id", r.id).putExtra("peer", r.peer).putExtra("offered", r.offered)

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

/** Takes the pictures, and sends as many as get there in time. */
private class Video(val context: Context, val handler: Handler, val over: (Video) -> Unit) : Watched {
    private var display: VirtualDisplay? = null
    private var codec: MediaCodec? = null
    private var surface: Surface? = null
    private var size = 0 to 0
    private var head = ByteArray(0)
    private var rate = MOST
    private var changed = 0L
    /** Too many are on their way. The next one to be sent has to stand alone. */
    private var skipping = false
    @Volatile private var show: Show? = null
    @Volatile private var ended = false

    fun start(p: MediaProjection, r: Screens.Request): Boolean {
        show = Wunoo.showScreen(r.peer, r.id, this) ?: return false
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
        val f = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, size.first, size.second).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, rate)
            setInteger(MediaFormat.KEY_FRAME_RATE, 30)
            setFloat(MediaFormat.KEY_MAX_FPS_TO_ENCODER, 30f)
            // Asked for when needed.
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 3600)
            // What stands still gets sharper.
            setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 120_000)
            setInteger(MediaFormat.KEY_BITRATE_MODE, EncoderCapabilities.BITRATE_MODE_VBR)
            setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
            setInteger(MediaFormat.KEY_LATENCY, 1)
            setInteger(MediaFormat.KEY_PRIORITY, 0)
            setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT601_NTSC)
            setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED)
            setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO)
        }
        val c = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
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
        val waiting = s.waiting().toInt()
        if (skipping && !key) return
        if (!key && waiting > BEHIND) {
            skipping = true
            pace(rate * 2 / 3)
            handler.removeCallbacks(catchUp)
            handler.post(catchUp)
            return
        }
        skipping = false
        if (rate < MOST && now() - changed > 5000) pace(rate * 5 / 4)
        // Whoever begins here needs to know what kind of video it is.
        val whole = if (key && !starts(data)) head + data else data
        if (!s.send(Picture(size.first.toUShort(), size.second.toUShort(), key, whole))) over(this)
    }

    /** Whether it says itself what kind of video it is. */
    private fun starts(d: ByteArray): Boolean {
        val at = if (d.size > 4 && d[2].toInt() == 1) 3 else 4
        return d.size > at && d[at].toInt() and 31 == 7
    }

    private fun now() = android.os.SystemClock.elapsedRealtime()

    private fun pace(to: Int) {
        rate = to.coerceIn(LEAST, MOST)
        changed = now()
        set(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, rate)
    }

    /** Until there is a new beginning: what was skipped may have been the last that moved. */
    private val catchUp = object : Runnable {
        override fun run() {
            if (!skipping || ended) return
            val free = (show?.waiting() ?: return) <= 1u
            if (free) more()
            handler.postDelayed(this, if (free) 300 else 30)
        }
    }

    private fun more() {
        set(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0)
        // With nothing moving there would be no next picture.
        display?.let {
            it.surface = null
            it.surface = surface
        }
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
            show?.close()
            show = null
        }
    }

    override fun onSeen(waiting: UInt) = Unit

    override fun onKeyWanted() {
        handler.post { if (!ended) more() }
    }

    override fun onEnd() {
        if (!ended) handler.post { over(this) }
    }

    private companion object {
        const val LONGEST = 1600
        const val MOST = 8_000_000
        const val LEAST = 700_000
        /** Pictures that may wait. More would be old when they are seen. */
        const val BEHIND = 5
    }
}
