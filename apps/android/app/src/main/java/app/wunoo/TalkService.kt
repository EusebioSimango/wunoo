package app.wunoo

import android.annotation.SuppressLint
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.AudioManager
import android.media.MediaRecorder
import android.os.IBinder
import android.util.Log
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import app.wunoo.device.Hears
import app.wunoo.device.Hurry
import app.wunoo.device.Listens
import app.wunoo.device.Notices
import app.wunoo.device.Talks
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch
import uniffi.wunoo.Picture
import uniffi.wunoo.PointerShape
import uniffi.wunoo.Show
import uniffi.wunoo.Viewer
import uniffi.wunoo.Watched

/** While this phone is talked on in a call of another one, see [Talks]. */
class TalkService : Service() {
    private var scope: CoroutineScope? = null
    private var talk: Talks.Talk? = null
    private var show: Show? = null
    private var hears: Hears? = null
    private var listens: Listens? = null
    private val hurry by lazy { Hurry(this) }
    private val audio by lazy { getSystemService(AudioManager::class.java) }

    override fun onStartCommand(i: Intent?, flags: Int, startId: Int): Int {
        // Android insists on this, also if the call is over by now.
        if (!tell(Talks.now.value)) {
            Talks.end(say("Open Wunoo to talk on this {}", mine))
            stopSelf()
            return START_NOT_STICKY
        }
        if (scope == null) scope = MainScope().also { s ->
            s.launch(Dispatchers.Main.immediate) { Talks.now.collect(::changed) }
            s.launch(Dispatchers.Main.immediate) { Talks.loud.collect { if (talk != null) Talks.route(this@TalkService, it) } }
            s.launch(Dispatchers.Main.immediate) { combine(Talks.muted, Talks.calls) { _, _ -> }.collect { talk?.let(::tell) } }
        }
        return START_NOT_STICKY
    }

    private fun tell(t: Talks.Talk?) = runCatching {
        ServiceCompat.startForeground(this, Notices.ID_TALK, Notices.talks(this, t), ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
    }.onFailure { Log.w("wunoo", "Android does not let this phone take the call", it) }.isSuccess

    private fun changed(t: Talks.Talk?) {
        if (t?.id != talk?.id) {
            close()
            talk = t
            if (t == null) return stopSelf()
            begin(t)
        }
        talk = t
        if (t != null) {
            tell(t)
            if (t.ready && show == null) speak(t)
        }
    }

    /** From here on the call can come. It is not heard before this phone was asked for its side. */
    private fun begin(t: Talks.Talk) {
        hurry.begin()
        audio.mode = AudioManager.MODE_IN_COMMUNICATION
        Talks.route(this, Talks.loud.value)
        Wunoo.watchScreen(t.via, Talks.comes(t), object : Viewer {
            override fun onPicture(picture: Picture, last: Boolean) = true
            override fun onShape(shape: PointerShape) = Unit
            override fun onPointer(x: Float, y: Float, shape: UInt) = Unit
            override fun onQuiet(quiet: Boolean) = Unit
            override fun onEnd() = over(t)
        })
        val ear = Wunoo.listen(t.via) ?: return Talks.end(say("Wunoo is not running"))
        hears = Hears(this, ear, call = true) { over(t, say("Another app needs the sound of this {}", mine)) }
        if (hears?.begin() != true) return Talks.end(say("Another app needs the sound of this {}", mine))
        Talks.ask(t)
    }

    private fun speak(t: Talks.Talk) {
        val s = Wunoo.showScreen(t.via, t.id, true, object : Watched {
            override fun onKeyWanted() = Unit
            override fun onAway(away: Boolean) = Talks.away(t.id, away)
            override fun onEnd() = over(t)
        }) ?: return Talks.end(say("{} is not reachable right now", Wunoo.nameOf(t.via)))
        show = s
        // This source leaves out what the phone itself plays, or whoever calls would hear themselves.
        listens = Listens(s.microphone(), MediaRecorder.AudioSource.VOICE_COMMUNICATION, { Talks.muted.value }, silent = {}) {
            over(t, say("The microphone of this {} does not work now", mine))
        }.also { it.begin() }
    }

    private fun over(t: Talks.Talk, why: String? = null) {
        scope?.launch { if (Talks.now.value?.id == t.id) Talks.end(why) }
    }

    private fun close() {
        val t = talk ?: return
        Wunoo.stopWatching(Talks.comes(t))
        hears?.stop()
        listens?.stop()
        show?.let {
            it.stop()
            it.close()
        }
        hears = null
        listens = null
        show = null
        Talks.route(this, false)
        audio.mode = AudioManager.MODE_NORMAL
        hurry.end()
    }

    override fun onDestroy() {
        scope?.cancel()
        scope = null
        close()
        talk = null
        super.onDestroy()
    }

    override fun onBind(i: Intent?): IBinder? = null

    companion object {
        /** Only while a page of Wunoo is open: Android gives nobody else the microphone. */
        fun begin(c: Context) {
            runCatching { ContextCompat.startForegroundService(c, Intent(c, TalkService::class.java)) }
                .onFailure { Talks.end(say("Open Wunoo to talk on this {}", mine)) }
        }
    }
}
