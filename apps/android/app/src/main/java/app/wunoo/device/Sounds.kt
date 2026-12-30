package app.wunoo.device

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.AudioTimestamp
import android.media.AudioTrack
import android.media.projection.MediaProjection
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.util.Log
import app.wunoo.Wunoo
import kotlin.concurrent.thread
import uniffi.wunoo.Ear
import uniffi.wunoo.Voice

private const val HZ = 48_000
/** Bytes in a millisecond, and samples. */
private const val MS = HZ / 1000 * 4
private const val FRAMES = HZ / 1000

private fun audio(c: Context) = c.getSystemService(AudioManager::class.java)

/** Plays what is heard on another device, until it is stopped. [call]: somebody talks there, and to whoever holds this phone. */
class Hears(c: Context, private val ear: Ear, private val call: Boolean = false, private val over: () -> Unit) {
    private val audio = audio(c)
    private val attributes = AudioAttributes.Builder().setUsage(if (call) AudioAttributes.USAGE_VOICE_COMMUNICATION else AudioAttributes.USAGE_MEDIA)
        .setContentType(if (call) AudioAttributes.CONTENT_TYPE_SPEECH else AudioAttributes.CONTENT_TYPE_UNKNOWN)
        // Whoever sees this phone does not hear it, or that device would hear itself, and that again and again.
        .setAllowedCapturePolicy(AudioAttributes.ALLOW_CAPTURE_BY_NONE).build()
    private val focus = AudioFocusRequest.Builder(if (call) AudioManager.AUDIOFOCUS_GAIN_TRANSIENT else AudioManager.AUDIOFOCUS_GAIN).setAudioAttributes(attributes)
        .setOnAudioFocusChangeListener(::changed, Handler(Looper.getMainLooper())).build()
    @Volatile private var on = true
    @Volatile private var loud = 1f

    /** Whatever plays here pauses for it, as it does for every other player. */
    fun begin(): Boolean {
        if (audio.requestAudioFocus(focus) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            ear.close()
            return false
        }
        thread(name = "sound") {
            runCatching { play() }.onFailure { Log.w("wunoo", "no sound", it) }
            ear.close()
            if (on) over()
        }
        return true
    }

    fun stop() {
        on = false
        audio.abandonAudioFocusRequest(focus)
    }

    private fun changed(focus: Int) {
        when (focus) {
            AudioManager.AUDIOFOCUS_GAIN -> loud = 1f
            // Another player begins.
            AudioManager.AUDIOFOCUS_LOSS -> if (on) over()
            // A call, or the word of a map.
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> loud = 0f
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> loud = .2f
        }
    }

    private fun play() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
        val (channels, coding) = AudioFormat.CHANNEL_OUT_STEREO to AudioFormat.ENCODING_PCM_16BIT
        val least = AudioTrack.getMinBufferSize(HZ, channels, coding)
        val track = AudioTrack.Builder().setAudioAttributes(attributes)
            .setAudioFormat(AudioFormat.Builder().setSampleRate(HZ).setEncoding(coding).setChannelMask(channels).build())
            .setBufferSizeInBytes(maxOf(least, MOST * MS))
            .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY).setTransferMode(AudioTrack.MODE_STREAM).build()
        try {
            // So much waits to be played: as little as goes well.
            var waits = track.setBufferSizeInFrames(maxOf(least / 4, FEW * FRAMES))
            if (Build.VERSION.SDK_INT >= 31) track.startThresholdInFrames = minOf(waits, FEW * FRAMES)
            track.play()
            var (late, parts) = 0 to 0
            var now = 1f
            var written = 0L
            while (on) {
                val part = ear.nextIn(takes(track, written).toUInt())
                if (now != loud) track.setVolume(loud.also { now = it })
                if (track.write(part, 0, part.size) < 0) break
                written += part.size / 4
                if (++parts % 25 == 0 && track.underrunCount != late) {
                    late = track.underrunCount
                    waits = track.setBufferSizeInFrames(waits + 10 * FRAMES)
                }
                if (parts % 500 == 0) Log.d("wunoo", "sound: ${ear.about()}, then ${waits / FRAMES} ms, $late times too late")
            }
        } finally {
            track.release()
        }
    }

    private val stamp = AudioTimestamp()

    /**
     * How long it takes until something is heard that is written after so many samples, in
     * microseconds. It matters where several devices play the same thing.
     */
    private fun takes(track: AudioTrack, written: Long): Long {
        val heard = if (track.getTimestamp(stamp)) stamp.framePosition + (System.nanoTime() - stamp.nanoTime) * HZ / 1_000_000_000
        // Not known yet: what has left for the loudspeaker, and what that takes about.
        else (track.playbackHeadPosition.toLong() and 0xffffffffL) - HZ / 25
        return ((written - heard) * 1_000_000 / HZ).coerceIn(0, 5_000_000)
    }

    private companion object {
        const val FEW = 40
        const val MOST = 160
    }
}

/** Where the sound of this phone goes: to the one that sees its screen, or to several devices. */
interface Heard {
    /** False if nobody hears it any more. */
    fun say(b: ByteArray): Boolean
    fun isHeard(): Boolean
    fun close()

    class By(private val voice: Voice) : Heard {
        override fun say(b: ByteArray) = voice.say(b)
        override fun isHeard() = voice.isHeard()
        override fun close() = voice.close()
    }
}

/** Lets others hear what this phone plays, which is then silent itself. [unheard]: this app lets nobody hear it. */
class Says(private val c: Context, projection: MediaProjection, private val voice: Heard, private val unheard: (String) -> Unit) {
    private val audio = audio(c)
    private val record: AudioRecord?
    @Volatile private var on = true
    /** The phone is silent, or whoever holds it has turned it on again. */
    private var hushed = false
    /** Bytes since that last changed, and how many of them were not silent. */
    private var since = 0
    private var heard = 0
    /** The sound ended with it. */
    private var doubt = false
    private var silent = 0
    private var told: String? = null
    /** Somebody is there to hear it, as of the last time that was looked up. */
    private var there = true
    private var turns = 0

    init {
        val heard = AudioPlaybackCaptureConfiguration.Builder(projection)
            .addMatchingUsage(AudioAttributes.USAGE_MEDIA).addMatchingUsage(AudioAttributes.USAGE_GAME)
            .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN).excludeUid(Process.myUid()).build()
        val format = AudioFormat.Builder().setSampleRate(HZ).setEncoding(AudioFormat.ENCODING_PCM_16BIT)
            .setChannelMask(AudioFormat.CHANNEL_IN_STEREO).build()
        @SuppressLint("MissingPermission") // Some versions of Android do not need it, and the others say so.
        record = runCatching {
            AudioRecord.Builder().setAudioFormat(format).setAudioPlaybackCaptureConfig(heard).setBufferSizeInBytes(200 * MS).build()
                .also { it.startRecording() }
        }.onFailure { Log.i("wunoo", "this phone cannot be heard yet: $it") }.getOrNull()
            ?.let { r -> r.takeIf { it.recordingState == AudioRecord.RECORDSTATE_RECORDING } ?: null.also { r.release() } }
    }

    /** False if whoever holds this phone has to allow it first. */
    fun begin(): Boolean {
        val r = record ?: return false.also { voice.close() }
        thread(name = "sound") {
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
            val b = ByteArray(10 * MS)
            while (on) {
                val n = r.read(b, 0, b.size)
                if (n <= 0) break
                listen(b, n)
                if (!voice.say(if (n == b.size) b else b.copyOf(n))) break
            }
            r.release()
            voice.close()
            if (hushed) Hush.end(c, this)
        }
        return true
    }

    fun stop() {
        on = false
    }

    private fun listen(b: ByteArray, n: Int) {
        since += n
        if (++turns % 20 == 0) there = voice.isHeard()
        if (hushed && !there) {
            Hush.end(c, this)
            hush(false)
        }
        if (!isSilent(b, n)) {
            // It came back at once, too: a phone that has nothing to hear while it is silent.
            if (doubt && since < 600 * MS) Hush.works = false
            doubt = false
            silent = 0
            told = null
            heard += n
            // Not before something is heard there.
            if (!hushed && there && Hush.works) {
                Hush.begin(c, this)
                hush(true)
            }
            return
        }
        silent += n
        // Some apps let nobody else hear them. They are heard here, at least.
        if (silent % (200 * MS) >= n || silent < 1000 * MS || !audio.isMusicActive) return
        if (hushed) {
            Hush.end(c, this)
            doubt = heard < 500 * MS
            hush(false)
        }
        val app = Wunoo.state.value.here.firstOrNull { it.playing }?.app ?: return
        if (silent > 2000 * MS && told != app) {
            told = app
            unheard(app)
        }
    }

    /** A hundred times a second, so nothing is left behind by it. */
    private fun isSilent(b: ByteArray, n: Int): Boolean {
        var i = 0
        while (i + 1 < n) {
            if ((b[i + 1].toInt() shl 8 or (b[i].toInt() and 255)) !in -1..1) return false
            i += 2
        }
        return true
    }

    private fun hush(on: Boolean) {
        hushed = on
        since = 0
        heard = 0
    }
}

/** This phone is silent while what it plays is heard elsewhere. */
object Hush {
    /** Others can hear this phone although it is silent. */
    @Volatile var works = true

    private fun prefs(c: Context) = c.getSharedPreferences("wunoo", Context.MODE_PRIVATE)

    /** The last one who wanted it. The one before may end later than that one begins. */
    private var last: Says? = null

    @SuppressLint("ApplySharedPref") // Should Wunoo end before its time, it has to know this.
    @Synchronized
    fun begin(c: Context, by: Says) {
        val a = audio(c)
        if (last == null) {
            if (a.isStreamMute(AudioManager.STREAM_MUSIC) || a.getStreamVolume(AudioManager.STREAM_MUSIC) == 0) return
            prefs(c).edit().putBoolean("hushed", true).commit()
            runCatching { a.adjustStreamVolume(AudioManager.STREAM_MUSIC, AudioManager.ADJUST_MUTE, 0) }
        }
        last = by
    }

    /** By nobody when Wunoo begins, as it may have ended before. */
    @Synchronized
    fun end(c: Context, by: Says? = null) {
        if (last !== by || !prefs(c).getBoolean("hushed", false)) return
        last = null
        prefs(c).edit().remove("hushed").apply()
        runCatching { audio(c).adjustStreamVolume(AudioManager.STREAM_MUSIC, AudioManager.ADJUST_UNMUTE, 0) }
    }
}
