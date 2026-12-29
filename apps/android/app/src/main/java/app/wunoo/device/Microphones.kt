package app.wunoo.device

import app.wunoo.say
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioRecordingConfiguration
import android.media.MediaRecorder
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.provider.Settings
import android.util.Log
import app.wunoo.MainActivity
import app.wunoo.MicrophoneActivity
import app.wunoo.MicrophoneService
import app.wunoo.R
import app.wunoo.Wunoo
import kotlin.concurrent.thread
import kotlin.math.abs
import kotlin.math.sqrt
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import uniffi.wunoo.Msg
import uniffi.wunoo.Voice

/**
 * Lending the microphone of this phone to another device. Whoever holds the phone has to agree
 * every time, and can see for as long as it lasts that it is so.
 */
object Microphones {
    /** [app]: what wants to use it there. */
    data class Request(val id: String, val peer: String, val app: String)

    /** The question that waits for an answer. */
    private val _asked = MutableStateFlow<Request?>(null)
    val asked: StateFlow<Request?> = _asked

    /** Agreed to, until it is over. */
    private val _lent = MutableStateFlow<Request?>(null)
    val lent: StateFlow<Request?> = _lent

    /** Whoever holds this phone does not want to be heard for a while. */
    private val _muted = MutableStateFlow(false)
    val muted: StateFlow<Boolean> = _muted

    /** Android lets another app have the microphone for now, such as the one of a call. */
    val silent = MutableStateFlow(false)

    /** The link is gone. Whoever hears it may be back any moment, and goes on without a new question. */
    val away = MutableStateFlow(false)

    /** How loud it is, from 0 to 1. Only measured while somebody looks. */
    val level = MutableStateFlow(0f)

    private const val PATIENCE = 60_000L

    /** Programs often want a camera, too, and ask for it at the same time. One question is enough then. */
    private const val TOGETHER = 700L

    /** Questions come and go where the page lives that shows them. */
    private val main = Handler(Looper.getMainLooper())

    fun any(c: Context) = c.packageManager.hasSystemFeature(PackageManager.FEATURE_MICROPHONE)

    fun onAsk(c: Context, r: Request) {
        main.post { ask(c, r) }
    }

    private fun ask(c: Context, r: Request) {
        // It was out of reach for a moment and has not heard that it has it.
        if (_lent.value?.let { it.id == r.id && it.peer == r.peer } == true) return tell()
        // Whoever has it already may want it for something else.
        if (_lent.value?.peer == r.peer) return lend(c, r)
        if (_asked.value?.let { it.id == r.id && it.peer == r.peer } == true) return
        if (_asked.value?.let { it.peer != r.peer } == true) {
            Wunoo.send(Msg.ScreenEnd(r.id, say("Another device asks for the microphone of {} right now", Wunoo.state.value.name)), r.peer)
            return
        }
        _asked.value = r
        main.postDelayed({ open(c, r) }, TOGETHER)
        Wunoo.scope.launch {
            delay(PATIENCE)
            if (_asked.value?.id == r.id) refuse(say("Nobody answered on {}", Wunoo.state.value.name))
        }
    }

    /** The page of the camera asks for both then. */
    fun asksWithCamera() = _asked.value?.let { it.peer == Cameras.asked.value?.peer } == true

    private fun open(c: Context, r: Request) {
        if (_asked.value != r || asksWithCamera()) return
        val page = MicrophoneActivity.intent(c)
        if (MainActivity.visible || Settings.canDrawOverlays(c)) c.startActivity(page)
        else Notices.screen(c, say("Lend this microphone to {}?", Wunoo.nameOf(r.peer)), say("Tap to answer"), page, R.drawable.ic_mic)
    }

    /** The camera is not wanted any more, but this still is. */
    fun askAlone(c: Context) {
        _asked.value?.let { open(c, it) }
    }

    fun agree(c: Context) {
        val r = _asked.value ?: return
        lend(c, r)
        _asked.value = null
        Notices.cancelScreen(c)
    }

    private fun lend(c: Context, r: Request) {
        val before = _lent.value
        // Whoever muted it before a link was lost still wants it muted after that.
        if (before?.peer != r.peer) _muted.value = false
        _lent.value = r
        MicrophoneService.lend(c)
        if (before != null && before.peer != r.peer) Wunoo.send(Msg.ScreenEnd(before.id, say("{} lent its microphone to another device", Wunoo.state.value.name)), before.peer)
    }

    fun refuse(why: String = say("{} does not lend its microphone now", Wunoo.state.value.name)) {
        val r = _asked.value ?: return
        _asked.value = null
        Notices.cancelScreen(Wunoo.context)
        Wunoo.send(Msg.ScreenEnd(r.id, why), r.peer)
    }

    fun mute(on: Boolean) {
        _muted.value = on
        tell()
    }

    /** They can see there whether anything is to be heard. */
    fun tell() {
        val r = _lent.value ?: return
        Wunoo.send(Msg.ScreenSound(r.id, true, !_muted.value && !silent.value), r.peer)
    }

    /** Whoever holds this phone has had enough, or it does not work: then [why] says so. */
    fun stop(c: Context, why: String? = null) {
        val r = _lent.value ?: return
        if (why != null) Wunoo.toast(why)
        // Otherwise it would take it for a lost link, and ask again.
        Wunoo.send(Msg.ScreenEnd(r.id, why ?: ""), r.peer)
        over(r)
        MicrophoneService.stop()
    }

    /** Nothing is heard any more. */
    fun over(r: Request) {
        _lent.compareAndSet(r, null)
    }

    // From the other device

    fun onEnd(c: Context, peer: String, id: String) {
        main.post {
            if (_asked.value?.let { it.id == id && it.peer == peer } == true) {
                _asked.value = null
                Notices.cancelScreen(c)
            }
            val r = _lent.value?.takeIf { it.id == id && it.peer == peer } ?: return@post
            over(r)
            MicrophoneService.stop()
        }
    }

    fun lost(c: Context, peer: String) {
        main.post {
            if (_asked.value?.peer != peer) return@post
            _asked.value = null
            Notices.cancelScreen(c)
        }
    }
}

/** Listens, and lets another device hear it, until it is stopped or [voice] is no longer wanted. */
class Listens(
    private val voice: Voice,
    private val source: Int = MediaRecorder.AudioSource.MIC,
    private val muted: () -> Boolean = { Microphones.muted.value },
    private val silent: (Boolean) -> Unit,
    private val failed: () -> Unit,
) {
    @Volatile private var on = true

    private val given = object : AudioManager.AudioRecordingCallback() {
        override fun onRecordingConfigChanged(now: List<AudioRecordingConfiguration>) = silent(now.any { it.isClientSilenced })
    }

    @SuppressLint("MissingPermission") // Whoever starts it has made sure of that.
    fun begin() {
        thread(name = "sound") {
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
            val works = runCatching {
                val (channel, coding) = AudioFormat.CHANNEL_IN_MONO to AudioFormat.ENCODING_PCM_16BIT
                val least = AudioRecord.getMinBufferSize(HZ, channel, coding)
                val record = AudioRecord(source, HZ, channel, coding, maxOf(least, 100 * PART))
                try {
                    record.registerAudioRecordingCallback(Runnable::run, given)
                    record.startRecording()
                    record.recordingState == AudioRecord.RECORDSTATE_RECORDING && listen(record)
                } finally {
                    record.unregisterAudioRecordingCallback(given)
                    record.release()
                }
            }.onFailure { Log.w("wunoo", "the microphone does not work", it) }.getOrDefault(false)
            voice.close()
            if (!works && on) failed()
        }
    }

    /** False if the microphone gave up. */
    private fun listen(record: AudioRecord): Boolean {
        val heard = ByteArray(10 * PART)
        val said = ByteArray(2 * heard.size)
        var parts = 0
        var peak = 0
        while (on) {
            val n = record.read(heard, 0, heard.size)
            if (n <= 0) return false
            if (Microphones.level.subscriptionCount.value > 0) {
                for (i in 0 until n / 2 step 4) peak = maxOf(peak, abs((heard[2 * i + 1].toInt() shl 8) or (heard[2 * i].toInt() and 255)))
                if (++parts % 5 == 0) {
                    // Speech at arm's length is far from the loudest there is.
                    Microphones.level.value = if (muted()) 0f else sqrt(peak / 32768f)
                    peak = 0
                }
            }
            // The same on both sides. Nothing at all is said while it is muted, not even noise.
            if (muted()) said.fill(0) else for (i in 0 until n / 2) for (side in 0..1) {
                said[4 * i + 2 * side] = heard[2 * i]
                said[4 * i + 2 * side + 1] = heard[2 * i + 1]
            }
            if (!voice.say(if (n == heard.size) said else said.copyOf(2 * n))) return true
        }
        return true
    }

    fun stop() {
        on = false
    }

    private companion object {
        const val HZ = 48_000

        /** Bytes in a millisecond. */
        const val PART = HZ / 1000 * 2
    }
}
