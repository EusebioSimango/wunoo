package app.wunoo.device

import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.media.MediaScannerConnection
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import androidx.core.app.NotificationCompat
import app.wunoo.ActionReceiver
import app.wunoo.MainActivity
import app.wunoo.QuickActivity
import app.wunoo.R
import app.wunoo.WunooState
import app.wunoo.finished
import app.wunoo.outgoing
import uniffi.wunoo.Handoff
import uniffi.wunoo.PeerStatus
import uniffi.wunoo.TransferState
import uniffi.wunoo.TransferUpdate

/** Every notification Wunoo itself shows on the phone. */
@SuppressLint("MissingPermission", "NotificationPermission") // Without permission nothing is shown.
object Notices {
    const val ID_LINK = 1
    private const val ID_PAIR = 2
    private const val ID_RING = 3
    private const val ID_ARRIVAL = 4
    private const val LINK = "link"
    private const val ARRIVAL = "arrival"
    private const val FILES = "files"

    private fun manager(c: Context) = c.getSystemService(NotificationManager::class.java)

    fun createChannels(c: Context) {
        manager(c).createNotificationChannels(
            listOf(
                NotificationChannel(LINK, "Connection", NotificationManager.IMPORTANCE_MIN),
                NotificationChannel(ARRIVAL, "Continue here", NotificationManager.IMPORTANCE_HIGH),
                NotificationChannel(FILES, "Files", NotificationManager.IMPORTANCE_LOW),
            ),
        )
    }

    private const val FLAGS = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT

    private fun app(c: Context) =
        PendingIntent.getActivity(c, 0, Intent(c, MainActivity::class.java), FLAGS)

    private fun builder(c: Context, channel: String) = NotificationCompat.Builder(c, channel)
        .setSmallIcon(R.drawable.ic_wunoo)
        .setColor(0xFF2B47D9.toInt())

    fun link(c: Context, s: WunooState): Notification {
        val on = s.paired.filter { it.status == PeerStatus.CONNECTED }.joinToString { it.name }
        return builder(c, LINK)
            .setContentTitle(if (on.isEmpty()) "Looking for your devices" else "Connected to $on")
            .setContentIntent(app(c))
            .setOngoing(true)
            .setShowWhen(false)
            .addAction(0, "Continue elsewhere", quick(c, QuickActivity.CONTINUE))
            .addAction(0, "Send clipboard", quick(c, QuickActivity.CLIPBOARD))
            .build()
    }

    private fun quick(c: Context, what: String) = PendingIntent.getActivity(
        c, what.hashCode(), QuickActivity.intent(c, what), FLAGS,
    )

    fun updateLink(c: Context, s: WunooState) = manager(c).notify(ID_LINK, link(c, s))

    fun pairRequest(c: Context, name: String, code: String) = manager(c).notify(
        ID_PAIR,
        builder(c, ARRIVAL).setContentTitle("$name wants to pair").setContentText("Check that it shows $code")
            .setContentIntent(app(c)).setAutoCancel(true).build(),
    )

    fun cancelPairRequest(c: Context) = manager(c).cancel(ID_PAIR)

    fun arrival(c: Context, peer: String, item: Handoff, from: String) {
        val open = PendingIntent.getActivity(c, ID_ARRIVAL, QuickActivity.open(c, peer, item), FLAGS)
        manager(c).notify(
            ID_ARRIVAL,
            builder(c, ARRIVAL)
                .setContentTitle(if (item.playing) "Tap to continue here" else "Tap to open")
                .setContentText(item.title.ifEmpty { item.url })
                .setSubText(from)
                .setContentIntent(open)
                .setAutoCancel(true)
                .setTimeoutAfter(5 * 60_000)
                .build(),
        )
    }

    fun ringing(c: Context, who: String) {
        val stop = PendingIntent.getBroadcast(
            c, ID_RING, Intent(c, ActionReceiver::class.java).setAction(ActionReceiver.STOP_RINGING), FLAGS,
        )
        manager(c).notify(
            ID_RING,
            builder(c, ARRIVAL).setContentTitle("$who is looking for this phone").setContentText("Tap to stop")
                .setContentIntent(stop).setDeleteIntent(stop).addAction(0, "Stop", stop).setAutoCancel(true).build(),
        )
    }

    fun cancelRinging(c: Context) = manager(c).cancel(ID_RING)

    fun transfer(c: Context, u: TransferUpdate, peer: String) {
        val id = u.id.hashCode()
        if (u.state == TransferState.CANCELLED || (u.outgoing && u.state == TransferState.DONE)) {
            manager(c).cancel(id)
            return
        }
        val b = builder(c, FILES).setContentTitle(u.title).setContentIntent(app(c)).setOnlyAlertOnce(true)
        if (!u.finished) {
            val percent = if (u.totalBytes == 0uL) 0 else (u.doneBytes * 100uL / u.totalBytes).toInt()
            b.setContentText(if (u.outgoing) "Sending to $peer" else "Receiving from $peer")
                .setProgress(100, percent, u.state == TransferState.WAITING)
                .setSilent(true)
            manager(c).notify(id, b.build())
            return
        }
        if (u.state == TransferState.FAILED) {
            manager(c).notify(id, b.setContentText(u.error).setAutoCancel(true).build())
            return
        }
        // Tells the gallery and other apps, and yields the address to open it with.
        MediaScannerConnection.scanFile(c, u.saved.toTypedArray(), null) { path, uri ->
            if (path != u.saved.first()) return@scanFile
            if (u.saved.size == 1 && uri != null) {
                val view = Intent(Intent.ACTION_VIEW).setDataAndType(uri, c.contentResolver.getType(uri))
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
                b.setContentIntent(PendingIntent.getActivity(c, id, view, FLAGS))
            }
            val what = if (u.fileCount == 1u) "From $peer, saved in Downloads" else "${u.fileCount} files from $peer, saved in Downloads"
            manager(c).notify(id, b.setContentText(what).setAutoCancel(true).build())
        }
    }

    fun systemToast(c: Context, text: String) {
        Handler(Looper.getMainLooper()).post { Toast.makeText(c, text, Toast.LENGTH_LONG).show() }
    }
}
