package app.wunoo.device

import android.media.MediaCodec
import android.media.MediaCodecInfo.CodecCapabilities
import android.media.MediaCodecInfo.EncoderCapabilities
import android.media.MediaFormat
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.SystemClock
import android.util.Log
import android.view.Surface
import java.nio.ByteBuffer
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import uniffi.wunoo.Picture
import uniffi.wunoo.Show
import uniffi.wunoo.Voice
import uniffi.wunoo.Turn
import uniffi.wunoo.Watched

/** What whoever looks can do with. See `ScreenAsk`. */
data class Sees(val hevc: Boolean = false, val halves: Boolean = false)

/** Where the pictures come from: a screen, a camera, or whatever a test draws. */
interface Stage {
    /** In pixels, as it is now. */
    fun size(): Pair<Int, Int>

    /** They are of the world, with grain in them, and not of a screen. */
    val film: Boolean get() = false

    /** Does less while the phone is warm, see [Heat]. Its [size] may be another one then. */
    fun calm(heat: Int) = Unit

    /** Draws there from now on, whenever something changes. */
    fun open(on: Painter, width: Int, height: Int)

    fun resize(width: Int, height: Int)

    /** Nothing was drawn so far, though it should have been. */
    fun nudge() = Unit

    fun close()
}

/** A picture that is being made: the time that the encoder takes it for, when it went in, and what it was told. */
private class Inside(val stamp: Long, val at: Long, val turn: Turn)

/**
 * Takes the pictures: as good, and as many, as get there in time. [away]: whoever looks is out of
 * reach, or back.
 */
class Video(
    private val stage: Stage, private val sees: Sees, private val handler: Handler,
    private val away: (Boolean) -> Unit = {}, private val over: (Video) -> Unit,
) : Watched {
    private var open = false
    private var codec: MediaCodec? = null
    private var surface: Surface? = null
    private var size = 0 to 0
    private var head = ByteArray(0)
    /** Looks the same with half as much, if both devices know it. */
    private var hevc = false
    /** The encoder can be told how coarse each picture has to be, and was told this last. */
    private var exact = false
    private var coarse = -1
    /** If it cannot: bits per second. */
    private val most = if (stage.film) FILM else MOST
    private var rate = most
    private var painter: Painter? = null
    /** The display has drawn something at all. */
    private var begun = false
    /** It has drawn something since. When that was. */
    private var drawn = 0L
    /** When the encoder got the last one, and how long it has to rest after that, in milliseconds. */
    private var last = 0L
    private var apart = 0L
    /** Those that have not come out yet, and whether the last one that did fills only a quarter. */
    private val inside = ArrayDeque<Inside>()
    private var half = false
    /**
     * What the encoder takes for the time, in nanoseconds. For it all pictures are equally far
     * apart, however long each one really had to wait: it makes what it may use last for a second,
     * so if there were few of them they would get large, and then there would be fewer still.
     */
    private var stamp = 0L
    private val told = Told()
    @Volatile private var show: Show? = null
    @Volatile private var ended = false

    /** For what is heard here, too. */
    fun voice(): Voice? = show?.voice()

    /** [begin] begins to show it to them. */
    fun start(begin: (Watched) -> Show?): Boolean {
        val s = begin(this) ?: return false
        show = s
        hevc = sees.hevc && Eyes.knows(MediaFormat.MIMETYPE_VIDEO_HEVC, true)
        handler.post {
            attempt {
                val (w, h) = fit()
                painter = Painter(w, h, handler) {
                    begun = true
                    if (drawn == 0L) drawn = SystemClock.elapsedRealtime()
                    told.drawn++
                    next()
                }
                encode()
                stage.open(painter!!, size.first, size.second)
                open = true
                handler.postDelayed(nudge, SILENT)
            }
        }
        return true
    }

    /** The phone is so warm, see [Heat]: the warmer, the less is done. */
    fun calm(heat: Int) {
        handler.post {
            apart = (if (stage.film) FILM_APART else APART)[heat]
            stage.calm(heat)
        }
        turned()
    }

    /** The stage may have another shape now. */
    fun turned() {
        handler.post {
            if (!open || ended || fit() == size) return@post
            attempt {
                val (oldCodec, oldSurface) = codec to surface
                encode()
                stage.resize(size.first, size.second)
                oldCodec?.release()
                oldSurface?.release()
            }
        }
    }

    private fun attempt(what: () -> Unit) = runCatching(what).onFailure {
        Log.e("wunoo", "cannot take pictures of the screen", it)
        over(this)
    }

    /** The shape of the stage, in sizes that encoders like. */
    private fun fit(): Pair<Int, Int> {
        val (width, height) = stage.size()
        val (long, short) = max(width, height) to min(width, height)
        // Black bars at the sides show where the shapes differ, so it is the closest one.
        val best = (min(long, LONGEST) / 16 downTo min(long, LONGEST) * 4 / 5 / 16).map { it * 16 }
            .minBy { l -> val s = l.toFloat() * short / long; abs(s - (s / 16 + .5f).toInt() * 16) / s }
        val other = (best.toFloat() * short / long / 16 + .5f).toInt() * 16
        return if (width > height) best to other else other to best
    }

    private fun encode() {
        size = fit()
        val type = if (hevc) MediaFormat.MIMETYPE_VIDEO_HEVC else MediaFormat.MIMETYPE_VIDEO_AVC
        val c = MediaCodec.createEncoderByType(type)
        exact = hevc && Build.VERSION.SDK_INT >= 31 && runCatching { EXACTLY in c.supportedVendorParameters }.getOrDefault(false)
        coarse = -1
        rate = min(show?.rate()?.toInt() ?: most, most)
        val even = runCatching {
            c.codecInfo.getCapabilitiesForType(type).encoderCapabilities.isBitrateModeSupported(EncoderCapabilities.BITRATE_MODE_CBR)
        }.getOrDefault(false)
        val f = MediaFormat.createVideoFormat(type, size.first, size.second).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, if (exact) MOST else rate)
            setInteger(MediaFormat.KEY_FRAME_RATE, if (stage.film) FILM_FPS else FPS)
            // As fast as it can, rather than just in time. But a camera may be on for hours.
            setInteger(MediaFormat.KEY_OPERATING_RATE, if (stage.film) FILM_FPS else FPS * 2)
            // Asked for when needed.
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 3600)
            // All of the same size, if it can do that: whatever is large takes long on its way.
            setInteger(MediaFormat.KEY_BITRATE_MODE, if (even) EncoderCapabilities.BITRATE_MODE_CBR else EncoderCapabilities.BITRATE_MODE_VBR)
            // Nobody sees the difference to what is finer than this, and it takes many times as much.
            setInteger(MediaFormat.KEY_VIDEO_QP_MIN, FINE)
            setInteger(MediaFormat.KEY_VIDEO_QP_MAX, COARSEST)
            if (exact) setInteger(EXACT, 1)
            setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
            setInteger(MediaFormat.KEY_LATENCY, 1)
            setInteger(MediaFormat.KEY_PRIORITY, 0)
            setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709)
            setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED)
            setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO)
        }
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
        inside.clear()
        show?.encoder(size.first.toUInt(), size.second.toUInt(), exact, sees.halves, stage.film)
        c.start()
        painter!!.paintOn(surface!!, size.first, size.second)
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
        // Some encoders leave one out, but the times of two are never close to each other.
        inside.minByOrNull { abs(it.stamp / 1000 - info.presentationTimeUs) }?.let {
            while (inside.first() !== it) inside.removeFirst()
            inside.removeFirst()
            half = it.turn.half
            s.made(it.turn.number, whole.size.toUInt())
            told.made(SystemClock.elapsedRealtime() - it.at, whole.size, half, if (exact) "coarse ${it.turn.coarse}" else "${rate / 1000} kbit/s", s)
        }
        if (!s.send(Picture(size.first.toUShort(), size.second.toUShort(), key, hevc, half, whole))) return over(this)
        next()
    }

    /** Gives the encoder the newest picture, as soon as there is room for it. */
    private fun next() {
        handler.removeCallbacks(ask)
        val s = show ?: return
        if (ended) return
        val now = SystemClock.elapsedRealtime()
        // More of them in there would only wait for each other. One that takes so long never comes.
        if (inside.count { now - it.at < LOST } >= INSIDE) {
            handler.postDelayed(ask, LOST)
            return
        }
        val moves = drawn != 0L
        val wait = s.wait(moves)?.toLong() ?: return tell(s.ready())
        val rest = last + apart - now
        if (wait > 0 || rest > 0) {
            // What is known about the link changes with each answer.
            handler.postDelayed(ask, max(if (moves) min(wait, SOON) else wait, rest))
            return
        }
        last = now
        val turn = s.turn(if (moves) told.looks { painter!!.sight() } else ByteArray(0), painter!!.lines.toUInt())
        if (moves) told.held(now - drawn)
        drawn = 0L
        if (exact) {
            tell(turn.coarse)
        } else {
            // Each step makes it think again, so not for every little change.
            val fits = min(turn.rate.toInt(), most)
            if (fits < rate * .92 || fits > rate * 1.12) {
                rate = fits
                set(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, rate)
            }
        }
        stamp += (1e9 / turn.often).toLong()
        inside += Inside(stamp, now, turn)
        attempt { painter?.paint(stamp, turn.half) }
        next()
    }

    private val ask = Runnable { next() }

    private val nudge = object : Runnable {
        override fun run() {
            if (begun || ended) return
            Log.i("wunoo", "nothing was drawn yet")
            stage.nudge()
            handler.postDelayed(this, SILENT)
        }
    }

    /** How coarse the next ones are. It takes a while, so only if it is not what it was told last. */
    private fun tell(how: Int) {
        if (!exact || how == coarse) return
        coarse = how
        set(EXACTLY, how)
    }

    /** Whether it says itself what kind of video it is. */
    private fun starts(d: ByteArray): Boolean {
        val at = if (d.size > 4 && d[2].toInt() == 1) 3 else 4
        return d.size > at && if (hevc) d[at].toInt() shr 1 and 63 == 32 else d[at].toInt() and 31 == 7
    }

    private fun more() {
        set(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0)
        show?.whole()
        // Also if nothing moves.
        if (drawn == 0L) drawn = SystemClock.elapsedRealtime()
        next()
    }

    private fun set(key: String, value: Int) = runCatching { codec?.setParameters(Bundle().apply { putInt(key, value) }) }

    fun stop() {
        ended = true
        show?.stop()
        handler.post {
            stage.close()
            open = false
            runCatching { codec?.stop() }
            codec?.release()
            codec = null
            surface?.release()
            painter?.close()
            painter = null
            show?.close()
            show = null
        }
    }

    /** Shows on a page of this phone what the others see. Once it returns, the last one is free. */
    fun mirrorOn(s: Surface?) {
        val done = CountDownLatch(1)
        handler.post {
            runCatching { painter?.mirrorOn(s) }.onFailure { Log.w("wunoo", "cannot show here what the others see", it) }
            done.countDown()
        }
        if (s == null) done.await(500, TimeUnit.MILLISECONDS)
    }

    override fun onKeyWanted() {
        handler.post { if (!ended) more() }
    }

    override fun onAway(away: Boolean) {
        handler.post {
            if (ended) return@post
            // A camera would get warm for nobody.
            if (stage.film && painter != null) attempt {
                if (away) stage.close() else stage.open(painter!!, size.first, size.second)
                open = !away
            }
            away(away)
            turned()
        }
    }

    override fun onEnd() {
        if (!ended) handler.post { over(this) }
    }

    private companion object {
        const val LONGEST = 1600
        const val MOST = 24_000_000
        /** Nobody sees what a camera would take beyond this. */
        const val FILM = 6_000_000
        const val FPS = 60
        const val FILM_FPS = 30
        /** Milliseconds between two pictures, by [Heat]. A little less than there are between those of a camera. */
        val APART = longArrayOf(0, 0, 32, 64)
        val FILM_APART = longArrayOf(0, 38, 60, 95)
        const val FINE = 20
        const val COARSEST = 51
        /** More of them in the encoder only wait there. */
        const val INSIDE = 2
        /** Milliseconds. */
        const val LOST = 250L
        const val SOON = 3L
        const val SILENT = 600L

        /**
         * How encoders of MediaTek are told how coarse each picture is to be. There is no common
         * way to say that: all others only learn how much there may be in a second.
         */
        const val EXACT = "vendor.mtk.ext.venc.frame.level.qp.feature-on"
        const val EXACTLY = "vendor.mtk.ext.venc.frame.level.qp.value"
    }
}

/** What to know about the last pictures, for the log. Milliseconds. */
private class Told {
    var drawn = 0
    private var since = SystemClock.elapsedRealtime()
    private var out = 0
    private var bytes = 0
    private var making = 0L
    private var slowest = 0L
    private var held = 0L
    private var longest = 0L
    private var halves = 0
    private var looked = 0L

    fun looks(look: () -> ByteArray): ByteArray {
        val from = System.nanoTime()
        return look().also { looked += System.nanoTime() - from }
    }

    fun held(ms: Long) {
        held += ms
        longest = max(longest, ms)
    }

    fun made(ms: Long, size: Int, half: Boolean, how: String, show: Show) {
        out++
        if (half) halves++
        bytes += size
        making += ms
        slowest = max(slowest, ms)
        val over = SystemClock.elapsedRealtime() - since
        if (over < 2000) return
        Log.i("wunoo", "shows: $drawn drawn, $out made in $over ms, $halves of them halves; waited ${held / out}, most $longest; looking took ${looked / out / 1000} us, making ${making / out}, most $slowest; ${bytes / out} bytes each, now $how; ${show.about()}")
        since += over
        drawn = 0
        out = 0
        bytes = 0
        making = 0
        slowest = 0
        held = 0
        longest = 0
        halves = 0
        looked = 0
    }
}
