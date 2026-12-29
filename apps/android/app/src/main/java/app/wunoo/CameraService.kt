package app.wunoo

import android.annotation.SuppressLint
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.Looper
import android.os.Process
import android.util.Log
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import app.wunoo.device.Camera
import app.wunoo.device.Cameras
import app.wunoo.device.Heat
import app.wunoo.device.Hurry
import app.wunoo.device.Notices
import app.wunoo.device.Video
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import uniffi.wunoo.Msg

/** While another device sees through the camera of this phone. */
class CameraService : Service() {
    private val thread = HandlerThread("camera", Process.THREAD_PRIORITY_DISPLAY)
    private lateinit var handler: Handler
    private var request: Cameras.Request? = null
    private var video: Video? = null
    private val hurry by lazy { Hurry(this) }
    private val enough = Runnable { Cameras.stop(this) }
    private val missing = Runnable {
        Cameras.away.value = true
        tell(request)
    }
    /** Watches how warm this phone gets, see [Heat]. */
    private var watch: Job? = null
    /** Whoever sees this knows that it does less because of that. */
    private var warned = false
    /** What the notification says: about whom, and whether they are away. */
    private var said: Pair<String?, Boolean>? = null

    override fun onCreate() {
        super.onCreate()
        thread.start()
        handler = Handler(thread.looper)
        watch = Wunoo.scope.launch(Dispatchers.Main) {
            launch { Heat.watch(this@CameraService) }
            Heat.level.collect(::warm)
        }
    }

    private fun warm(heat: Int) {
        val r = request ?: return
        val me = Wunoo.state.value.name
        // Its hotspot would go, too, and whatever else the system ends then.
        if (heat == Heat.TOO_HOT) return Cameras.stop(this, say("{} got too hot to lend its camera. Give it a few minutes", me))
        video?.calm(heat)
        if (heat < Heat.HOT || warned) return
        warned = true
        Wunoo.send(Msg.Problem(say("{} is hot and sends fewer pictures until it has cooled down", me)), r.peer)
    }

    override fun onStartCommand(i: Intent?, flags: Int, startId: Int): Int {
        due = false
        said = null
        // Android insists on this, also if nothing is lent any more by now.
        val may = tell(Cameras.lent.value)
        now = this
        if (may) take() else {
            Cameras.stop(this, say("Open Wunoo on {} to lend its camera", Wunoo.state.value.name))
            leave()
        }
        return START_NOT_STICKY
    }

    /** False if Android does not let the camera run. */
    private fun tell(r: Cameras.Request?): Boolean {
        val news = r?.peer to Cameras.away.value
        if (news == said) return true
        return runCatching {
            val n = Notices.lent(this, r?.let { Wunoo.nameOf(it.peer) } ?: say("another device"), Cameras.away.value)
            ServiceCompat.startForeground(this, Notices.ID_CAMERA, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA)
            said = news
        }.onFailure { Log.w("wunoo", "Android does not let the camera run", it) }.isSuccess
    }

    /** Shows what is lent now. */
    private fun take() {
        val r = Cameras.lent.value ?: return leave()
        if (r != request) show(r)
    }

    private fun leave() {
        now = null
        stopSelf()
    }

    private fun show(r: Cameras.Request) {
        end()
        request = r
        warned = false
        val camera = Camera(this, handler, front(this)) { why -> main.post { if (request === r) Cameras.stop(this, why) } }
        val v = Video(camera, r.sees, handler, ::away) { main.post { if (video === it) gone() } }
        video = v
        hurry.begin()
        if (!v.start { Wunoo.showScreen(r.peer, r.id, true, it) }) return gone()
        Cameras.live.value = Cameras.Live(camera, v)
        tell(r)
        Heat.look(this)
        warm(Heat.level.value)
    }

    /** The link is gone, and the camera is off until there is another one. */
    private fun away(away: Boolean) {
        main.post {
            Cameras.away.value = away
            tell(request)
        }
    }

    /**
     * No picture gets there any more. The camera is off until they ask again, but not for long.
     * If they have seen enough, they say so in a moment.
     */
    private fun gone() {
        close()
        main.postDelayed(missing, 1000)
        main.postDelayed(enough, PATIENCE)
    }

    private fun close() {
        main.removeCallbacks(missing)
        main.removeCallbacks(enough)
        Cameras.away.value = false
        Cameras.live.value = null
        video?.stop()
        video = null
    }

    private fun end() {
        close()
        request?.let(Cameras::over)
        request = null
    }

    override fun onDestroy() {
        if (now === this) now = null
        watch?.cancel()
        end()
        hurry.end()
        handler.post { thread.quitSafely() }
        super.onDestroy()
    }

    override fun onBind(i: Intent?): IBinder? = null

    companion object {
        private const val PATIENCE = 60_000L
        private val main = Handler(Looper.getMainLooper())

        /** The one that runs, and whether Android was asked for one that has not begun yet. */
        @SuppressLint("StaticFieldLeak")
        private var now: CameraService? = null
        private var due = false

        private fun prefs(c: Context) = c.getSharedPreferences("wunoo", MODE_PRIVATE)

        /** Which camera it was the last time. The other one is better, but nobody sees oneself with it. */
        fun front(c: Context) = prefs(c).getBoolean("front", false)

        fun setFront(c: Context, on: Boolean) = prefs(c).edit().putBoolean("front", on).apply()

        /** Something is lent, see [Cameras.lent]. */
        fun lend(c: Context) {
            main.post {
                val s = now
                // One that runs goes on. While nobody looks at Wunoo, Android would not let it begin.
                if (s != null) return@post s.take()
                due = due || runCatching { ContextCompat.startForegroundService(c, Intent(c, CameraService::class.java)) }
                    .onFailure { Cameras.stop(c, say("Open Wunoo on {} to lend its camera", Wunoo.state.value.name)) }.isSuccess
            }
        }

        /** Nothing is lent any more. */
        fun stop() {
            // If it has not begun yet, it sees that itself: Android does not forgive one that never does.
            main.post { if (!due) now?.leave() }
        }
    }
}
