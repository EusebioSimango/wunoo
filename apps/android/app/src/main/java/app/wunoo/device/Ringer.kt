package app.wunoo.device

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.MediaPlayer
import android.media.RingtoneManager
import android.os.Handler
import android.os.Looper

/** Makes the phone findable, even when it is on silent. */
object Ringer {
    private var player: MediaPlayer? = null
    private var volumeBefore = 0
    private var askedBy: String? = null
    private val main = Handler(Looper.getMainLooper())

    fun start(context: Context, peer: String, who: String) = main.post {
        askedBy = peer
        if (player != null) return@post
        val audio = context.getSystemService(AudioManager::class.java)
        volumeBefore = audio.getStreamVolume(AudioManager.STREAM_ALARM)
        audio.setStreamVolume(AudioManager.STREAM_ALARM, audio.getStreamMaxVolume(AudioManager.STREAM_ALARM), 0)
        player = runCatching {
            MediaPlayer().apply {
                // The alarm stream is the one that ignores silent mode.
                setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).build())
                setDataSource(context, RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE))
                isLooping = true
                prepare()
                start()
            }
        }.getOrNull()
        Notices.ringing(context, who)
        main.postDelayed({ stop(context) }, 60_000)
    }

    /** [peer] can only stop what it started; without one, whoever holds the phone can. */
    fun stop(context: Context, peer: String? = null) = main.post {
        if (peer != null && peer != askedBy) return@post
        val p = player ?: return@post
        player = null
        p.release()
        context.getSystemService(AudioManager::class.java).setStreamVolume(AudioManager.STREAM_ALARM, volumeBefore, 0)
        Notices.cancelRinging(context)
    }
}
