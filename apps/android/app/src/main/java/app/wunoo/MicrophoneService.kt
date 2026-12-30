package app.wunoo

import android.annotation.SuppressLint
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.Log
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import app.wunoo.device.Hurry
import app.wunoo.device.Listens
import app.wunoo.device.Microphones
import app.wunoo.device.Notices
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch
import uniffi.wunoo.Show
import uniffi.wunoo.Watched

/** While another device hears through the microphone of this phone. */
class MicrophoneService : Service() {
    private var request: Microphones.Request? = null
    private var show: Show? = null
    private var listens: Listens? = null
    private val hurry by lazy { Hurry(this) }
    private val enough = Runnable { Microphones.stop(this) }
    private var watch: Job? = null

    /** What the notification is about: who hears it, and whether they do right now. */
    private data class News(val peer: String?, val away: Boolean, val muted: Boolean, val silent: Boolean)
    private var said: News? = null

    override fun onCreate() {
        super.onCreate()
        watch = Wunoo.scope.launch(Dispatchers.Main) {
            combine(Microphones.muted, Microphones.silent) { _, _ -> }.collect { if (request != null) tell(request) }
        }
    }

    override fun onStartCommand(i: Intent?, flags: Int, startId: Int): Int {
        due = false
        said = null
        // Android insists on this, also if nothing is lent any more by now.
        val may = tell(Microphones.lent.value)
        now = this
        if (may) take() else {
            Microphones.stop(this, say("Open Wunoo on {} to lend its microphone", Wunoo.state.value.name))
            leave()
        }
        return START_NOT_STICKY
    }

    /** False if Android does not let it listen. */
    private fun tell(r: Microphones.Request?): Boolean {
        val news = News(r?.peer, Microphones.away.value, Microphones.muted.value, Microphones.silent.value)
        if (news == said) return true
        return runCatching {
            val n = Notices.heard(this, r?.let { Wunoo.nameOf(it.peer) } ?: say("another device"), news.away, news.muted, news.silent)
            ServiceCompat.startForeground(this, Notices.ID_MICROPHONE, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
            said = news
        }.onFailure { Log.w("wunoo", "Android does not let the microphone run", it) }.isSuccess
    }

    /** Lets whoever has it now hear. */
    private fun take() {
        val r = Microphones.lent.value ?: return leave()
        if (r != request) hear(r)
    }

    private fun leave() {
        now = null
        stopSelf()
    }

    private fun hear(r: Microphones.Request) {
        end()
        request = r
        hurry.begin()
        val s = Wunoo.showScreen(r.peer, r.id, true, object : Watched {
            override fun onKeyWanted() = Unit
            override fun onAway(away: Boolean) {
                main.post { if (request === r) gone(away) }
            }

            // If they have heard enough, they say so in a moment. If not, they ask again.
            override fun onEnd() {
                main.post { if (request === r && show != null) lost() }
            }
        }) ?: return lost()
        show = s
        listens = Listens(
            s.microphone(),
            silent = { main.post { if (request === r) silent(it) } },
            failed = { main.post { if (request === r) Microphones.stop(this, say("The microphone of {} does not work now", Wunoo.state.value.name)) } },
        ).also { it.begin() }
        Microphones.tell()
        tell(r)
    }

    private fun silent(on: Boolean) {
        if (Microphones.silent.value == on) return
        Microphones.silent.value = on
        Microphones.tell()
    }

    /** The link is gone, or there is another one. */
    private fun gone(on: Boolean) {
        Microphones.away.value = on
        tell(request)
        // They have not heard of what changed meanwhile.
        if (!on) Microphones.tell()
    }

    /** Nobody hears it any more. They may be back in a moment, and go on without a new question. */
    private fun lost() {
        close()
        gone(true)
        main.postDelayed(enough, PATIENCE)
    }

    private fun close() {
        main.removeCallbacks(enough)
        Microphones.away.value = false
        Microphones.silent.value = false
        listens?.stop()
        listens = null
        show?.let {
            it.stop()
            it.close()
        }
        show = null
    }

    private fun end() {
        close()
        request?.let(Microphones::over)
        request = null
    }

    override fun onDestroy() {
        if (now === this) now = null
        watch?.cancel()
        end()
        hurry.end()
        super.onDestroy()
    }

    override fun onBind(i: Intent?): IBinder? = null

    companion object {
        private const val PATIENCE = 60_000L
        private val main = Handler(Looper.getMainLooper())

        /** The one that runs, and whether Android was asked for one that has not begun yet. */
        @SuppressLint("StaticFieldLeak")
        private var now: MicrophoneService? = null
        private var due = false

        /** It is lent, see [Microphones.lent]. */
        fun lend(c: Context) {
            main.post {
                val s = now
                // One that runs goes on. While nobody looks at Wunoo, Android would not let it begin.
                if (s != null) return@post s.take()
                due = due || runCatching { ContextCompat.startForegroundService(c, Intent(c, MicrophoneService::class.java)) }
                    .onFailure { Microphones.stop(c, say("Open Wunoo on {} to lend its microphone", Wunoo.state.value.name)) }.isSuccess
            }
        }

        /** It is not lent any more. */
        fun stop() {
            // If it has not begun yet, it sees that itself: Android does not forgive one that never does.
            main.post { if (!due) now?.leave() }
        }
    }
}
