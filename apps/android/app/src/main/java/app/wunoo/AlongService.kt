package app.wunoo

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.Log
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import app.wunoo.device.Along
import app.wunoo.device.Heard
import app.wunoo.device.Hurry
import app.wunoo.device.Notices
import app.wunoo.device.Says
import uniffi.wunoo.Choir

/** While what this phone plays is heard on other devices, all at the same moment. */
class AlongService : Service() {
    private var projection: MediaProjection? = null
    private var says: Says? = null
    private val hurry by lazy { Hurry(this) }

    override fun onStartCommand(i: Intent?, flags: Int, startId: Int): Int {
        due = false
        @Suppress("DEPRECATION") val yes = i?.getParcelableExtra<Intent>("yes")
        if (yes == null) {
            stopSelf()
            return START_NOT_STICKY
        }
        ServiceCompat.startForeground(this, Notices.ID_ALONG, Notices.plays(this), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
        if (never || projection != null) {
            if (never) stopSelf()
            never = false
            return START_NOT_STICKY
        }
        val p = getSystemService(MediaProjectionManager::class.java).getMediaProjection(android.app.Activity.RESULT_OK, yes)
        val choir = Wunoo.choir()
        if (p == null || choir == null) {
            stopSelf()
            return START_NOT_STICKY
        }
        projection = p
        p.registerCallback(object : MediaProjection.Callback() {
            // From the mark in the status bar, or the phone was locked.
            override fun onStop() = stopSelf()
        }, Handler(Looper.getMainLooper()))
        Along.stop(this)
        runs = true
        val s = Says(this, p, Sings(choir), Along::unheard)
        if (s.begin()) {
            says = s
            hurry.begin()
            Along.begin(choir, i.getStringExtra("on"))
        } else {
            Wunoo.toast(say("{} does not let its sound be heard elsewhere", Wunoo.state.value.name))
            stopSelf()
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        runs = false
        if (says != null) hurry.end()
        says?.stop()
        says = null
        Along.over()
        projection?.stop()
        projection = null
        super.onDestroy()
    }

    override fun onBind(i: Intent?): IBinder? = null

    companion object {
        /** Others can be heard along with it. */
        @Volatile var runs = false
            private set

        private val main = Handler(Looper.getMainLooper())

        /** Android was asked for it, but it has not begun yet. And: by now nobody wants it any more. */
        private var due = false
        private var never = false

        /** To be called where activities live. */
        fun begin(c: Context, on: String?, yes: Intent) {
            never = false
            due = runCatching { ContextCompat.startForegroundService(c, Intent(c, AlongService::class.java).putExtra("yes", yes).putExtra("on", on)) }
                .onFailure { Log.w("wunoo", "nobody can play along", it) }.isSuccess
        }

        fun stop(c: Context) {
            // Android does not forgive one that is stopped before it has begun.
            main.post { if (due) never = true else c.stopService(Intent(c, AlongService::class.java)) }
        }
    }
}

/** The thread that hears this phone may be a moment longer there than the choir. */
private class Sings(private val choir: Choir) : Heard {
    override fun say(b: ByteArray): Boolean {
        runCatching { choir.say(b) }.onFailure { return false }
        // It goes on until the service ends, as somebody may join later.
        return true
    }

    override fun isHeard() = runCatching { choir.isHeard() }.getOrDefault(false)
    override fun close() = Unit
}
