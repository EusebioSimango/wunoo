package app.wunoo

import android.Manifest
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.os.Process
import android.util.Log
import android.view.WindowManager
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import app.wunoo.device.Heard
import app.wunoo.device.Heat
import app.wunoo.device.Hurry
import app.wunoo.device.Notices
import app.wunoo.device.Painter
import app.wunoo.device.Says
import app.wunoo.device.Screens
import app.wunoo.device.Stage
import app.wunoo.device.Video
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import uniffi.wunoo.Msg

/** While another device sees the screen of this phone. */
class ScreenService : Service() {
    private val thread = HandlerThread("screen", Process.THREAD_PRIORITY_DISPLAY)
    private lateinit var handler: Handler
    private var request: Screens.Request? = null
    private var projection: MediaProjection? = null
    private var video: Video? = null
    private var says: Says? = null
    private val hurry by lazy { Hurry(this) }
    private var awake: PowerManager.WakeLock? = null
    /** Watches how warm this phone gets, see [Heat]. */
    private var watch: Job? = null
    /** Whoever sees this knows that it does less because of that. */
    private var warned = false

    override fun onCreate() {
        super.onCreate()
        thread.start()
        handler = Handler(thread.looper)
        watch = Wunoo.scope.launch(Dispatchers.Main) {
            launch { Heat.watch(this@ScreenService) }
            Heat.level.collect(::warm)
        }
    }

    private fun warm(heat: Int) {
        val r = Screens.shown ?: return
        video?.calm(heat)
        if (heat < Heat.HOT || warned) return
        warned = true
        Wunoo.send(Msg.Problem(say("{} is hot and sends fewer pictures until it has cooled down", Wunoo.state.value.name)), r.peer)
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
                due = false
                if (never) {
                    never = false
                    stopSelf()
                    return START_NOT_STICKY
                }
                // One at a time: a new one takes over.
                hush()
                Screens.shown(null)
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
            SHOW -> if (r.id == request?.id) show(r) else if (request == null) stopSelf(startId)
            SOUND -> if (r.id == request?.id) sound(i.getBooleanExtra("on", false)) else if (request == null) stopSelf(startId)
        }
        return START_NOT_STICKY
    }

    private fun show(r: Screens.Request) {
        val p = projection ?: return stopSelf()
        val v = Video(Mirror(this, p, handler), r.sees, handler, Screens::away) { if (video === it) stopSelf() }
        video = v
        hurry.begin()
        if (!v.start { Wunoo.showScreen(r.peer, r.id, true, it) }) return stopSelf()
        Screens.shown(r)
        warned = false
        Heat.look(this)
        warm(Heat.level.value)
        // Nobody needs to touch it here for that. Locked, there would be nothing to see.
        @Suppress("DEPRECATION")
        awake = awake ?: getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.SCREEN_DIM_WAKE_LOCK or PowerManager.ON_AFTER_RELEASE, "wunoo:shown").also { it.acquire(LONGEST) }
    }

    /** What this phone plays is heard there, or no longer. */
    private fun sound(on: Boolean) {
        hush()
        val s = if (on) Says(this, projection ?: return, Heard.By(video?.voice() ?: return), Screens::unheard) else return Screens.says(false)
        if (s.begin()) {
            says = s
            allowed = true
            return Screens.says(true)
        }
        // It worked without on some versions of Android, so that is not asked for before.
        allowed = false
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) Screens.askSound(this)
        else request?.let { Wunoo.send(Msg.Problem(say("{} does not let its sound be heard elsewhere", Wunoo.state.value.name)), it.peer) }.also { Screens.says(false) }
    }

    private fun hush() {
        says?.stop()
        says = null
    }

    /** Turned. */
    override fun onConfigurationChanged(c: Configuration) {
        super.onConfigurationChanged(c)
        video?.turned()
    }

    override fun onDestroy() {
        watch?.cancel()
        hush()
        Screens.shown(null)
        awake?.takeIf { it.isHeld }?.release()
        video?.stop()
        video = null
        projection?.stop()
        projection = null
        Wunoo.shownTo(null)
        Notices.cancelShown(this)
        hurry.end()
        handler.post { thread.quitSafely() }
        super.onDestroy()
    }

    override fun onBind(i: Intent?): IBinder? = null

    companion object {
        private const val RESULT_OK = -1
        /** Only Android needs to know such a time. */
        private const val LONGEST = 12 * 3600_000L
        private const val BEGIN = "begin"
        private const val SHOW = "show"
        private const val SOUND = "sound"

        private fun intent(c: Context, what: String, r: Screens.Request) =
            r.into(Intent(c, ScreenService::class.java)).setAction(what)

        private val main = Handler(Looper.getMainLooper())

        /** Android was asked for it, but it has not begun yet. And: by now nobody wants it any more. */
        private var due = false
        private var never = false

        /** To be called where activities live. */
        fun begin(c: Context, r: Screens.Request, yes: Intent) {
            never = false
            due = runCatching { ContextCompat.startForegroundService(c, intent(c, BEGIN, r).putExtra("yes", yes)) }
                .onFailure { Log.w("wunoo", "cannot show the screen", it) }.isSuccess
        }

        /** The other device looks now. */
        fun show(c: Context, r: Screens.Request) {
            // It runs already, so this is allowed from behind.
            runCatching { c.startService(intent(c, SHOW, r)) }.onFailure { Log.w("wunoo", "cannot show the screen", it) }
        }

        /** Whether it was so the last time that somebody wanted to hear this phone. */
        private var allowed: Boolean? = null

        /** As far as is known without trying, nobody has to allow it first. */
        fun mayBeHeard(c: Context) = allowed == true || c.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

        /** What this phone plays should be heard where its screen is seen, or no longer. */
        fun sound(c: Context, on: Boolean) {
            val r = Screens.shown ?: return
            runCatching { c.startService(intent(c, SOUND, r).putExtra("on", on)) }.onFailure { Log.w("wunoo", "no sound", it) }
        }

        fun stop(c: Context) {
            // Android does not forgive one that is stopped before it has begun.
            main.post { if (due) never = true else c.stopService(Intent(c, ScreenService::class.java)) }
        }
    }
}

/** The screen of this phone. */
private class Mirror(val context: Context, val projection: MediaProjection, val handler: Handler) : Stage {
    private var display: VirtualDisplay? = null
    private var shape = 0 to 0
    private var nudged = 0
    private val density get() = context.resources.configuration.densityDpi

    override fun size() =
        context.getSystemService(WindowManager::class.java).maximumWindowMetrics.bounds.let { it.width() to it.height() }

    override fun open(on: Painter, width: Int, height: Int) {
        shape = width to height
        display = projection.createVirtualDisplay(
            "Wunoo", width, height, density, DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, on.surface, null, handler,
        )
    }

    override fun resize(width: Int, height: Int) {
        shape = width to height
        display?.resize(width, height, density)
    }

    /**
     * Android 14 draws nothing there until a window opens or closes somewhere. If the display
     * changes, that will do as well, and how dense it is makes no difference to what it shows.
     */
    override fun nudge() {
        display?.resize(shape.first, shape.second, density + 1 - nudged++ % 2)
    }

    override fun close() {
        display?.release()
        display = null
    }
}
