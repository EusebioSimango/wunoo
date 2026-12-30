package app.wunoo.device

import app.wunoo.and
import app.wunoo.say
import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.graphics.BitmapFactory
import android.graphics.drawable.Icon
import android.media.MediaScannerConnection
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.widget.Toast
import androidx.core.app.NotificationCompat
import app.wunoo.ActionReceiver
import app.wunoo.CameraActivity
import app.wunoo.CallActivity
import app.wunoo.MainActivity
import app.wunoo.MicrophoneActivity
import app.wunoo.QuickActivity
import app.wunoo.R
import app.wunoo.Wunoo
import app.wunoo.WunooState
import app.wunoo.finished
import app.wunoo.isOnline
import app.wunoo.mine
import app.wunoo.outgoing
import uniffi.wunoo.Handoff
import uniffi.wunoo.TransferState
import uniffi.wunoo.TransferUpdate
import java.util.concurrent.ConcurrentHashMap

/** Every notification Wunoo itself shows on the phone. */
@SuppressLint("MissingPermission", "NotificationPermission") // Without permission nothing is shown.
object Notices {
    const val ID_LINK = 1
    private const val ID_PAIR = 2
    private const val ID_RING = 3
    private const val ID_ARRIVAL = 4
    const val ID_SCREEN = 5
    private const val ID_ASKED = 6
    const val ID_CAMERA = 7
    private const val ID_KEEPS = 8
    const val ID_MICROPHONE = 9
    const val ID_TALK = 10
    const val ID_ALONG = 11
    private const val LINK = "status"
    private const val ELSEWHERE = "elsewhere"
    private const val ARRIVAL = "arrival"
    private const val FILES = "files"
    private const val SCREEN = "screen"

    private fun manager(c: Context) = c.getSystemService(NotificationManager::class.java)

    fun createChannels(c: Context) {
        // Its importance cannot be raised, only replaced.
        manager(c).deleteNotificationChannel("link")
        manager(c).createNotificationChannels(
            listOf(
                NotificationChannel(LINK, say("Your devices"), NotificationManager.IMPORTANCE_LOW).apply { setShowBadge(false) },
                NotificationChannel(ARRIVAL, say("Continue here"), NotificationManager.IMPORTANCE_HIGH),
                NotificationChannel(FILES, say("Files"), NotificationManager.IMPORTANCE_LOW),
                // Among the first, but without a sound: it could be heard in a call.
                NotificationChannel(SCREEN, say("Seen or heard by another device"), NotificationManager.IMPORTANCE_DEFAULT)
                    .apply { setSound(null, null); setShowBadge(false) },
            ),
        )
        // What was on its way when the app ended is not any more.
        manager(c).activeNotifications.filter { it.notification.channelId == FILES && it.isOngoing }.forEach { manager(c).cancel(it.tag, it.id) }
    }

    private const val FLAGS = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT

    fun app(c: Context): PendingIntent =
        PendingIntent.getActivity(c, 0, Intent(c, MainActivity::class.java), FLAGS)

    private fun builder(c: Context, channel: String) = NotificationCompat.Builder(c, channel)
        .setSmallIcon(R.drawable.ic_wunoo)
        .setColor(0xFF2B47D9.toInt())

    fun link(c: Context, s: WunooState): Notification {
        if (s.call != null && (s.callSound != null || Wunoo.talkers(s).isNotEmpty())) return call(c, s)
        Elsewhere.list().firstOrNull()?.let { return elsewhere(c, it, true) }
        val on = s.online.map { it.name }.sorted()
        val b = builder(c, LINK).setContentIntent(app(c)).setOngoing(true).setShowWhen(false).setSilent(true)
        val here = s.here.firstOrNull()?.takeIf { on.isNotEmpty() }
        if (here != null) {
            val art = here.art?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
            b.setContentTitle(here.title)
                .setContentText(if (here.playing) say("Playing on this {}", mine) else say("Paused on this {}", mine))
                .setLargeIcon(art)
                .addAction(0, if (on.size == 1) say("Continue on {}", on[0]) else say("Continue on…"), quick(c, QuickActivity.CONTINUE))
        } else {
            b.setContentTitle(
                when (on.size) {
                    0 -> say("Looking for your devices")
                    1, 2 -> say("Connected to {}", and(on))
                    else -> say("{} devices connected", on.size)
                },
            )
            if (on.size > 2) b.setContentText(on.joinToString())
            // Files wait for a device that is away; the clipboard does not.
            b.addAction(0, say("Send files"), quick(c, QuickActivity.FILES))
        }
        if (on.isNotEmpty()) b.addAction(0, say("Send clipboard"), quick(c, QuickActivity.CLIPBOARD))
        return b.build()
    }

    private fun call(c: Context, s: WunooState): Notification {
        val b = builder(c, LINK).setContentIntent(app(c)).setOngoing(true).setShowWhen(false).setSilent(true)
            .setContentTitle(if (s.call.isNullOrEmpty()) say("On a call") else say("On a call with {}", s.call))
        fun talk(id: String?, title: String) = b.addAction(
            0, title,
            PendingIntent.getBroadcast(
                c, "talk$id".hashCode(),
                Intent(c, ActionReceiver::class.java).setAction(ActionReceiver.TALK).putExtra("computer", id), FLAGS,
            ),
        )
        val on = s.paired.find { it.id == (s.callAt ?: s.callSound) }
        b.setContentText(if (on != null) say("You are talking on {}", on.name) else say("It can move to another device"))
        if (on != null) talk(null, say("Talk on this {}", mine))
        Wunoo.talkers(s).take(if (on != null) 2 else 3).forEach { talk(it.id, say("Talk on {}", it.name)) }
        return b.build()
    }

    /** A player, like the ones music apps show, for what plays on another device. */
    private fun elsewhere(c: Context, x: Elsewhere.Shown, main: Boolean): Notification {
        val p = x.player
        fun does(what: String, icon: Int, title: String) = Notification.Action.Builder(
            Icon.createWithResource(c, icon), title,
            PendingIntent.getBroadcast(
                c, "$what|${x.device}".hashCode(),
                Intent(c, ActionReceiver::class.java).setAction(what).putExtra("device", x.device), FLAGS,
            ),
        ).build()
        val actions = buildList {
            if (p.canPrevious) add(does(ActionReceiver.PREVIOUS, R.drawable.ic_previous, say("Previous")))
            add(does(ActionReceiver.PLAY_PAUSE, if (p.playing) R.drawable.ic_pause else R.drawable.ic_play, if (p.playing) say("Pause") else say("Play")))
            if (p.canNext) add(does(ActionReceiver.NEXT, R.drawable.ic_next, say("Next")))
            add(does(ActionReceiver.HERE, R.drawable.ic_here, say("Continue here")))
        }
        return Notification.Builder(c, LINK)
            .setSmallIcon(R.drawable.ic_wunoo)
            .setColor(0xFF2B47D9.toInt())
            .setContentTitle(p.title)
            .setContentText(x.line)
            .setSubText(if (p.playing) p.app else say("Paused"))
            .setLargeIcon(x.art)
            .setContentIntent(app(c))
            .setOngoing(main || p.playing)
            .setShowWhen(false)
            .setOnlyAlertOnce(true)
            .setCategory(Notification.CATEGORY_TRANSPORT)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .apply { actions.forEach(::addAction) }
            .setStyle(
                Notification.MediaStyle().setMediaSession(x.session.sessionToken)
                    .setShowActionsInCompactView(*(actions.indices.toList().takeLast(3).toIntArray())),
            )
            .build()
    }

    private var others = emptySet<String>()

    /** The first device has the permanent notification; any further one gets its own. */
    fun updateOthers(c: Context) {
        val rest = Elsewhere.list().drop(1)
        for (x in rest) manager(c).notify(ELSEWHERE + x.device, 0, elsewhere(c, x, false))
        val now = rest.mapTo(mutableSetOf()) { it.device }
        (others - now).forEach { manager(c).cancel(ELSEWHERE + it, 0) }
        others = now
    }

    private fun quick(c: Context, what: String) = PendingIntent.getActivity(
        c, what.hashCode(), QuickActivity.intent(c, what), FLAGS,
    )

    fun updateLink(c: Context, s: WunooState) = manager(c).notify(ID_LINK, link(c, s))

    fun pairRequest(c: Context, name: String, code: String) = manager(c).notify(
        ID_PAIR,
        builder(c, ARRIVAL).setContentTitle(say("{} wants to pair", name)).setContentText(say("Check that it shows {}", code))
            .setContentIntent(app(c)).setAutoCancel(true).build(),
    )

    fun cancelPairRequest(c: Context) = manager(c).cancel(ID_PAIR)

    fun arrival(c: Context, peer: String, item: Handoff, from: String) {
        val open = PendingIntent.getActivity(c, ID_ARRIVAL, QuickActivity.open(c, peer, item), FLAGS)
        manager(c).notify(
            ID_ARRIVAL,
            builder(c, ARRIVAL)
                .setContentTitle(if (item.playing) say("Tap to continue here") else say("Tap to open"))
                .setContentText(item.title.ifEmpty { item.url })
                .setSubText(from)
                .setContentIntent(open)
                .setAutoCancel(true)
                .setTimeoutAfter(5 * 60_000)
                .build(),
        )
    }

    /** For as long as another device sees this screen. */
    fun shown(c: Context, name: String): Notification {
        val title = if (Screens.away) say("Waiting for {} to come back", name) else if (Hands.on) say("{} sees this screen and can use it", name) else say("{} sees this screen", name)
        val text = if (Screens.away) say("It sees this screen again then, unless you stop")
        else if (Screens.says) say("What this {} plays is heard there", mine) else if (Hands.on) say("Until you stop") else say("Everything on it, until you stop")
        return seen(
            c, if (Hands.on) R.drawable.ic_touch else R.drawable.ic_see, title, text, app(c), ActionReceiver.STOP_SHOWING,
            if (Screens.says) say("Hear it here") to ActionReceiver.HEAR_HERE else null,
        )
    }

    /** Whether it can be used from there, or is heard there, has changed. */
    fun updateShown(c: Context, name: String) = manager(c).notify(ID_SCREEN, shown(c, name))

    /** One that came too late for its service would stay for ever. */
    fun cancelShown(c: Context) = manager(c).cancel(ID_SCREEN)

    /** The same for what a camera of this phone sees. [away]: nobody does right now. */
    fun lent(c: Context, name: String, away: Boolean): Notification = seen(
        c, R.drawable.ic_camera, if (away) say("Waiting for {}", name) else say("{} sees through this camera", name), if (away) say("The camera is off until it is back") else say("Until you stop"),
        PendingIntent.getActivity(c, ID_CAMERA, CameraActivity.intent(c), FLAGS), ActionReceiver.STOP_LENDING,
    )

    /** And for its microphone. [silent]: another app of this phone has it for now. */
    fun heard(c: Context, name: String, away: Boolean, muted: Boolean, silent: Boolean): Notification {
        val (title, text) = when {
            away -> say("Waiting for {}", name) to say("It hears this microphone again when it is back")
            muted -> say("{} hears nothing", name) to say("You have muted this microphone")
            silent -> say("{} hears nothing", name) to say("Another app has the microphone for now")
            else -> say("{} hears through this microphone", name) to say("Until you stop")
        }
        return seen(
            c, if (muted || silent) R.drawable.ic_muted else R.drawable.ic_mic, title, text,
            PendingIntent.getActivity(c, ID_MICROPHONE, MicrophoneActivity.look(c), FLAGS), ActionReceiver.STOP_HEARING,
            if (muted) say("Unmute") to ActionReceiver.UNMUTE else say("Mute") to ActionReceiver.MUTE,
        )
    }

    /** What this phone plays is heard on others. */
    fun plays(c: Context): Notification =
        seen(c, R.drawable.ic_everywhere, say("What plays here is heard on other devices, too"), say("This {} is silent meanwhile", mine), app(c), ActionReceiver.STOP_ALONG)

    /** Or this phone plays what another one does. */
    fun along(c: Context, title: String) =
        manager(c).notify(ID_ALONG, seen(c, R.drawable.ic_everywhere, title, say("At the same moment, until you stop"), app(c), ActionReceiver.STOP_ALONG))

    fun cancelAlong(c: Context) = manager(c).cancel(ID_ALONG)

    private fun act(c: Context, what: String) =
        PendingIntent.getBroadcast(c, what.hashCode(), Intent(c, ActionReceiver::class.java).setAction(what), FLAGS)

    private fun seen(
        c: Context, icon: Int, title: String, text: String, open: PendingIntent, stop: String, more: Pair<String, String>? = null,
    ): Notification = builder(c, SCREEN)
        .setColor(0xFFFFB524.toInt()).setColorized(true)
        .setSmallIcon(icon)
        .setContentTitle(title)
        .setContentText(text)
        .setContentIntent(open)
        .setOngoing(true).setShowWhen(false).setOnlyAlertOnce(true)
        .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
        .addAction(0, say("Stop"), act(c, stop))
        .apply { more?.let { (name, what) -> addAction(0, name, act(c, what)) } }
        .build()

    /** The call of another phone, talked in on this one. */
    fun talks(c: Context, t: Talks.Talk?): Notification {
        val call = t?.let { Talks.calls.value[it.phone] }
        val muted = Talks.muted.value
        val b = builder(c, SCREEN).setSmallIcon(if (muted) R.drawable.ic_muted else R.drawable.ic_call).setColorized(true)
            .setContentTitle(if (call == null) say("On a call") else say("On a call with {}", call.who))
            .setContentText(
                when {
                    t == null || t.on -> if (muted) say("They cannot hear you") else say("You are talking on this {}", mine)
                    else -> say("Bringing it here through {}", Wunoo.nameOf(t.via))
                },
            )
            .setCategory(NotificationCompat.CATEGORY_CALL).setOngoing(true).setOnlyAlertOnce(true)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .addAction(0, say("Hang up"), act(c, ActionReceiver.HANG_UP))
            .addAction(0, if (muted) say("Unmute") else say("Mute"), act(c, if (muted) ActionReceiver.TALK_UNMUTE else ActionReceiver.TALK_MUTE))
        if (t != null) b.setContentIntent(PendingIntent.getActivity(c, ID_TALK, CallActivity.intent(c, t.phone), FLAGS))
            .addAction(0, say("Talk on {}", Wunoo.nameOf(t.phone)), act(c, ActionReceiver.TALK_THERE))
        val since = call?.since
        if (since != null && t?.on == true) b.setUsesChronometer(true).setWhen(System.currentTimeMillis() - (Media.clock() - since)) else b.setShowWhen(false)
        return b.build()
    }

    fun takeCall(c: Context, title: String, text: String, phone: String) {
        fun open(take: Boolean) = PendingIntent.getActivity(c, if (take) ID_TALK else ID_ASKED, CallActivity.intent(c, phone, take), FLAGS)
        manager(c).notify(
            ID_ASKED,
            builder(c, ARRIVAL).setContentTitle(title).setContentText(text).setSmallIcon(R.drawable.ic_call).setCategory(NotificationCompat.CATEGORY_CALL)
                .setContentIntent(open(false)).addAction(0, say("Talk here"), open(true)).setAutoCancel(true).setTimeoutAfter(60_000).build(),
        )
    }

    /** A question or an offer about screens that could not open by itself. */
    fun screen(c: Context, title: String, text: String, open: Intent, icon: Int = R.drawable.ic_see) = manager(c).notify(
        ID_ASKED,
        builder(c, ARRIVAL).setContentTitle(title).setContentText(text).setSmallIcon(icon)
            .setContentIntent(PendingIntent.getActivity(c, ID_ASKED, open, FLAGS)).setAutoCancel(true).setTimeoutAfter(60_000).build(),
    )

    fun cancelScreen(c: Context) = manager(c).cancel(ID_ASKED)

    fun ringing(c: Context, who: String) {
        val stop = PendingIntent.getBroadcast(
            c, ID_RING, Intent(c, ActionReceiver::class.java).setAction(ActionReceiver.STOP_RINGING), FLAGS,
        )
        manager(c).notify(
            ID_RING,
            builder(c, ARRIVAL).setContentTitle(say("{} is looking for this {}", who, mine)).setContentText(say("Tap to stop"))
                .setContentIntent(stop).setDeleteIntent(stop).addAction(0, say("Stop"), stop).setAutoCancel(true).build(),
        )
    }

    fun cancelRinging(c: Context) = manager(c).cancel(ID_RING)

    /** Said once. Whoever holds this phone may not have been the one who asked for it. */
    fun keeps(c: Context, peer: String, name: String) {
        val stop = Intent(c, ActionReceiver::class.java).setAction(ActionReceiver.STOP_KEEPING).putExtra("computer", peer)
        manager(c).notify(
            peer, ID_KEEPS,
            builder(c, FILES).setContentTitle(say("New photos go to {}", name)).setContentText(say("Whatever you take from now on is kept there, too."))
                .setContentIntent(app(c)).setAutoCancel(true)
                .addAction(0, say("Don't"), PendingIntent.getBroadcast(c, peer.hashCode(), stop, FLAGS)).build(),
        )
    }

    fun cancelKeeps(c: Context, peer: String) = manager(c).cancel(peer, ID_KEEPS)

    /** Since when each of them is on its way. */
    private val began = ConcurrentHashMap<String, Long>()

    /** What is there sooner would only flicker in the status bar. */
    private const val SOON = 1500L

    fun transfer(c: Context, u: TransferUpdate, peer: String) {
        val id = u.id.hashCode()
        val goes = u.state == TransferState.ACTIVE
        if (!goes) began.remove(u.id)
        if (u.state == TransferState.CANCELLED || (u.outgoing && u.state == TransferState.DONE)) {
            manager(c).cancel(id)
            return
        }
        val b = builder(c, FILES).setContentTitle(u.title).setContentIntent(app(c)).setOnlyAlertOnce(true)
        if (!u.finished) {
            val percent = if (u.totalBytes == 0uL) 0 else (u.doneBytes * 100uL / u.totalBytes).toInt()
            val lasts = goes && SystemClock.elapsedRealtime() - began.getOrPut(u.id, SystemClock::elapsedRealtime) > SOON
            val cancel = Intent(c, ActionReceiver::class.java).setAction(ActionReceiver.CANCEL).putExtra("transfer", u.id)
            b.setContentText(
                when (u.state) {
                    TransferState.WAITING -> say("Starts when {} is back", peer)
                    TransferState.PAUSED -> if (percent > 0) say("Paused at {}%, resumes by itself", percent) else say("Paused, resumes by itself")
                    else -> if (u.outgoing) say("Sending to {}", peer) else say("Receiving from {}", peer)
                },
            )
                // Folded together, there is room for either that or the words.
                .setStyle(if (goes) NotificationCompat.ProgressStyle().setProgress(percent) else null)
                .addAction(0, say("Cancel"), PendingIntent.getBroadcast(c, id, cancel, FLAGS))
                .setSilent(true)
                .setOngoing(goes)
                // Newer phones then show it in the status bar, too, and on the locked screen.
                .setShortCriticalText(if (goes) "$percent%" else null)
                .setRequestPromotedOngoing(lasts)
            manager(c).notify(id, b.build())
            return
        }
        if (u.state == TransferState.FAILED) {
            manager(c).notify(id, b.setContentText(u.error).setAutoCancel(true).build())
            return
        }
        // Tells the gallery and other apps.
        MediaScannerConnection.scanFile(c, u.saved.toTypedArray(), null) { path, _ ->
            if (path != u.saved.first()) return@scanFile
            b.setContentIntent(PendingIntent.getActivity(c, id, QuickActivity.received(c, Received(u.saved)), FLAGS))
            val what = if (u.fileCount == 1u) say("From {}, saved in Downloads", peer) else say("{} files from {}, saved in Downloads", u.fileCount, peer)
            manager(c).notify(id, b.setContentText(what).setAutoCancel(true).build())
        }
    }

    private var said: Toast? = null

    fun systemToast(c: Context, text: String) {
        Handler(Looper.getMainLooper()).post {
            // Otherwise it would come only once the last one has gone.
            said?.cancel()
            said = Toast.makeText(c, text, Toast.LENGTH_LONG).also { it.show() }
        }
    }
}
