package app.wunoo

import android.app.Notification
import android.app.PendingIntent
import android.app.RemoteInput
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.provider.Settings
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import android.util.LruCache
import androidx.core.app.NotificationCompat
import androidx.core.graphics.drawable.toBitmap
import app.wunoo.device.AppCalls
import app.wunoo.device.Media
import app.wunoo.device.News
import java.io.ByteArrayOutputStream
import uniffi.wunoo.ChatLine
import uniffi.wunoo.Msg
import uniffi.wunoo.NotificationAction
import uniffi.wunoo.Notification as Mirrored

/** Mirrors notifications to the computer, and carries out what is chosen there. */
class PhoneListener : NotificationListenerService() {
    override fun onListenerConnected() {
        instance = this
        Media.start(this)
        AppCalls.listen(this)
        sendCurrent(null)
    }

    override fun onListenerDisconnected() {
        instance = null
        Media.stop(this)
    }

    override fun onNotificationPosted(sbn: StatusBarNotification) {
        if (AppCalls.take(this, sbn)) return
        val m = mirror(sbn, silent = isQuiet(sbn)) ?: return
        News.onOwn(this, m.title, m.text)
        News.tell(Msg.NotificationPosted(m))
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification) {
        AppCalls.gone(sbn.key)
        News.tell(Msg.NotificationRemoved(sbn.key))
    }

    private fun isQuiet(sbn: StatusBarNotification): Boolean {
        val r = Ranking()
        if (!currentRanking.getRanking(sbn.key, r)) return false
        return r.importance <= android.app.NotificationManager.IMPORTANCE_LOW
    }

    private fun mirror(sbn: StatusBarNotification, silent: Boolean): Mirrored? {
        val n = sbn.notification
        val x = n.extras
        val call = n.category == Notification.CATEGORY_CALL
        val summary = n.flags and Notification.FLAG_GROUP_SUMMARY != 0
        val media = x.containsKey(Notification.EXTRA_MEDIA_SESSION)
        // Progress bars, "running in background" and players are state, not news.
        if (sbn.packageName == packageName || sbn.packageName == "android" || summary || media || (sbn.isOngoing && !call)) return null

        // Phone apps write a missed call like a message from oneself. It is not one.
        val missed = n.category == "missed_call"
        val style = if (missed) null else NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(n)
        val title = (x.getCharSequence(Notification.EXTRA_CONVERSATION_TITLE)
            ?: x.getCharSequence(Notification.EXTRA_TITLE))?.toString().orEmpty()
        val text = (x.getCharSequence(Notification.EXTRA_BIG_TEXT)
            ?: x.getCharSequence(Notification.EXTRA_TEXT))?.toString().orEmpty()
        if (title.isEmpty() && text.isEmpty()) return null

        n.actions?.let { actions.put(sbn.key, it) }
        val me = style?.user?.name?.toString()
        return Mirrored(
            key = sbn.key,
            appId = sbn.packageName,
            app = Media.appName(sbn.packageName),
            // Set by every app that follows Android's rules for conversations.
            chatId = if (style != null) n.shortcutId.orEmpty() else "",
            title = if (style != null) title.replace(COUNTER, "") else title,
            text = text.take(4000),
            timeMs = (if (n.`when` > 0) n.`when` else sbn.postTime).toULong(),
            silent = silent,
            isCall = call,
            actions = n.actions.orEmpty().mapIndexed { i, a ->
                NotificationAction(i.toString(), a.title?.toString().orEmpty(), replyInput(a) != null)
            }.filter { it.title.isNotEmpty() },
            conversation = style?.messages.orEmpty().takeLast(20).map {
                val who = it.person?.name?.toString()
                ChatLine(who.takeIf { name -> name != me }, it.text?.toString().orEmpty(), it.timestamp.toULong())
            },
            icon = icon(sbn),
        )
    }

    private fun icon(sbn: StatusBarNotification): ByteArray? = runCatching {
        val n = sbn.notification
        val d = n.getLargeIcon()?.loadDrawable(this) ?: packageManager.getApplicationIcon(sbn.packageName)
        val b = d.toBitmap(ICON, ICON)
        ByteArrayOutputStream().also { b.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
    }.getOrNull()

    companion object {
        private const val ICON = 96

        /** WhatsApp adds "(3 messages)" to the names of groups. */
        private val COUNTER = Regex("""\s*\(\d+ [^()]*\)$""")
        private var instance: PhoneListener? = null

        /** Kept after a notification is gone: most apps still accept the reply. */
        private val actions = LruCache<String, Array<Notification.Action>>(200)

        fun enabled(context: Context): Boolean {
            val on = Settings.Secure.getString(context.contentResolver, "enabled_notification_listeners").orEmpty()
            val me = ComponentName(context, PhoneListener::class.java)
            return on.split(':').any { ComponentName.unflattenFromString(it) == me }
        }

        /** Shows a device that just connected what is on screen, without alerting. */
        fun sendCurrent(peer: String?) {
            val l = instance ?: return
            val all = runCatching { l.activeNotifications }.getOrNull().orEmpty()
            for (sbn in all.sortedBy { it.postTime }) {
                // With the listener started again during a call. A new device hears of it from `Calls`.
                if (AppCalls.take(l, sbn)) continue
                val m = Msg.NotificationPosted(l.mirror(sbn, silent = true) ?: continue)
                if (peer == null) News.tell(m) else if (News.wanted(peer)) Wunoo.send(m, peer)
            }
        }

        /** For a call that has changed, without waiting to be told. */
        fun look(key: String) {
            val l = instance ?: return
            runCatching { l.getActiveNotifications(arrayOf(key)) }.getOrNull()?.firstOrNull()?.let { AppCalls.take(l, it) }
        }

        fun dismiss(key: String) {
            instance?.cancelNotification(key)
        }

        private fun replyInput(a: Notification.Action) = a.remoteInputs?.find { it.allowFreeFormInput }

        fun act(context: Context, peer: String, key: String, action: String, text: String?) {
            fun done(ok: Boolean) = text?.let { Wunoo.send(Msg.ReplyDone(key, it, ok), peer) }
            val a = actions.get(key)?.getOrNull(action.toIntOrNull() ?: -1)
            if (a == null) {
                val why = if (text != null) say("Not sent. Answer this one on the phone, or wait for a new message") else say("That notification is gone from the phone")
                Wunoo.send(Msg.Problem(why), peer)
                done(false)
                return
            }
            try {
                val input = replyInput(a)
                if (text != null && input != null) {
                    val fill = Intent()
                    val results = Bundle().apply { putCharSequence(input.resultKey, text) }
                    RemoteInput.addResultsToIntent(a.remoteInputs, fill, results)
                    a.actionIntent.send(context, 0, fill)
                } else {
                    a.actionIntent.send()
                }
                done(true)
            } catch (_: PendingIntent.CanceledException) {
                val app = Media.appName(key.split('|').getOrElse(1) { say("The app") })
                Wunoo.send(Msg.Problem(say("{} no longer accepts a reply to that message", app)), peer)
                done(false)
            }
        }
    }
}
