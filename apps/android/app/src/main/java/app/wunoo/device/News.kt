package app.wunoo.device

import app.wunoo.say
import android.annotation.SuppressLint
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.graphics.BitmapFactory
import android.graphics.Typeface
import android.os.Handler
import android.os.Looper
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.style.StyleSpan
import android.util.LruCache
import androidx.core.app.NotificationCompat
import androidx.core.app.RemoteInput
import app.wunoo.CallActivity
import app.wunoo.PhoneListener
import app.wunoo.R
import app.wunoo.Wunoo
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import uniffi.wunoo.CallPhase
import uniffi.wunoo.ChatLine
import uniffi.wunoo.DeviceKind
import uniffi.wunoo.Msg
import uniffi.wunoo.Notification

/**
 * What comes in on the other devices, shown here too if somebody wants that, and answered from
 * here. A computer only tells while nobody is at it.
 */
@SuppressLint("MissingPermission", "NotificationPermission") // Without permission nothing is shown.
object News {
    private const val TALK = "news_talk"
    private const val LOUD = "news"
    private const val QUIET = "news_quiet"
    private const val CALLS = "news_calls"

    /** The tags of these notifications begin with it. */
    private const val TAG = "news|"
    private const val MARIGOLD = 0xFFFFB524.toInt()

    private val main = Handler(Looper.getMainLooper())

    private fun manager(c: Context) = c.getSystemService(NotificationManager::class.java)
    private fun tag(peer: String, key: String) = "$TAG$peer|$key"

    fun createChannels(c: Context) = manager(c).createNotificationChannels(
        listOf(
            NotificationChannel(TALK, say("Messages on your other phones"), NotificationManager.IMPORTANCE_HIGH),
            NotificationChannel(LOUD, say("What else comes in on your other devices"), NotificationManager.IMPORTANCE_DEFAULT),
            NotificationChannel(QUIET, say("What is no news on your other devices"), NotificationManager.IMPORTANCE_LOW),
            // The phone that rings is loud enough.
            NotificationChannel(CALLS, say("Calls on your other phones"), NotificationManager.IMPORTANCE_HIGH).apply { setSound(null, null) },
        ),
    )

    // For the others

    /** The phones that want to hear of what comes in here. */
    private val asked: MutableSet<String> = ConcurrentHashMap.newKeySet()

    fun onAsk(peer: String, on: Boolean) {
        if (on) asked += peer else asked -= peer
        if (on) PhoneListener.sendCurrent(peer)
    }

    /** Computers always want to know. */
    fun wanted(peer: String) = peer in asked || Wunoo.state.value.computers.any { it.id == peer }

    fun tell(m: Msg) = Wunoo.state.value.online.forEach { if (wanted(it.id)) Wunoo.send(m, it.id) }

    // From the others

    /** `note`: what it says instead of where it is from. `lost`: what was written here and did not arrive. */
    private class Shown(val news: Notification, val lines: List<ChatLine>, val note: String?, val lost: Written?)
    private val shown = ConcurrentHashMap<String, Shown>()

    /** What this phone has shown itself, and when. Two devices often have the same app. */
    private val own = LruCache<String, Long>(60)

    private fun same(title: String, text: String) = "$title\n$text"

    /** An answer written here, until that device says what became of it. `again`: it may arrive the next time. */
    private class Written(val peer: String, val key: String, val action: String, val text: String, val again: Boolean = true)
    private val written = CopyOnWriteArrayList<Written>()

    fun connected(c: Context, peer: String) {
        if (Wunoo.state.value.showNews) Wunoo.send(Msg.NewsAsk(true), peer)
        // The connection before this one may still say what became of them.
        val w = written.filter { it.peer == peer }
        if (w.isNotEmpty()) main.postDelayed({ w.forEach { notSent(c, it, say("{} was out of reach", Wunoo.nameOf(it.peer))) } }, 3_500)
        // Those that did not arrive can be sent now.
        for (s in shown.values) if (s.lost?.peer == peer && s.note != null) show(c, peer, s.news, s.lines, true, null, s.lost)
    }

    fun disconnected(c: Context, peer: String) = written.filter { it.peer == peer }.forEach { notSent(c, it, say("{} is out of reach", Wunoo.nameOf(it.peer))) }

    /** What is gone there may not have been told. It says again what is still there. */
    fun again(c: Context, peer: String) {
        val before = active(c).filter { it.startsWith(tag(peer, "")) }.toMutableSet()
        waiting[peer] = before
        main.postDelayed({ if (waiting.remove(peer, before)) before.forEach { gone(c, it) } }, 10_000)
    }

    private val waiting = ConcurrentHashMap<String, MutableSet<String>>()

    private fun active(c: Context) = runCatching { manager(c).activeNotifications }.getOrNull().orEmpty().mapNotNull { it.tag }

    fun set(c: Context, on: Boolean) {
        Wunoo.state.value.online.forEach { Wunoo.send(Msg.NewsAsk(on), it.id) }
        if (!on) active(c).filter { it.startsWith(TAG) }.forEach { gone(c, it) }
    }

    fun onPosted(c: Context, peer: String, n: Notification) {
        if (!Wunoo.state.value.showNews) return
        val tag = tag(peer, n.key)
        val before = shown[tag]
        val known = waiting[peer]?.remove(tag) == true || before != null
        // On a phone much is only there to be there. And calls are told apart from this.
        if (n.isCall || n.silent && !known && Wunoo.state.value.peers.find { it.id == peer }?.kind?.let(::isPhone) != false) return
        if (!known && own.get(same(n.title, n.text))?.let { System.currentTimeMillis() - it < SAME } == true) return
        // It is told again after a break, or because of what was written here.
        if (before != null && nothingNew(before, n)) return
        // What was just written here is not in it yet.
        val lines = n.conversation + written.filter { w -> w.peer == peer && w.key == n.key && n.conversation.none { it.sender == null && it.text == w.text } }.map { mine(it.text) }
        // Nobody has to be told what they wrote themselves.
        val quiet = n.silent || lines.isNotEmpty() && lines.last().sender == null
        // What did not arrive still did not.
        show(c, peer, n, lines, quiet, lost = before?.lost)
    }

    private fun mine(text: String) = ChatLine(null, text, System.currentTimeMillis().toULong())

    private fun nothingNew(before: Shown, n: Notification): Boolean {
        fun said(l: List<ChatLine>) = l.map { it.sender to it.text }
        return before.news.title == n.title && before.news.actions == n.actions &&
            if (n.conversation.isEmpty()) before.news.text == n.text && before.news.timeMs == n.timeMs
            else said(before.lines) == said(n.conversation)
    }

    fun onRemoved(c: Context, peer: String, key: String) = gone(c, tag(peer, key))

    fun unpaired(c: Context, peer: String) {
        asked -= peer
        active(c).filter { it.startsWith(tag(peer, "")) }.forEach { gone(c, it) }
    }

    private fun gone(c: Context, tag: String) {
        shown -= tag
        manager(c).cancel(tag, 0)
    }

    /** This phone got the same itself. */
    fun onOwn(c: Context, title: String, text: String) {
        own.put(same(title, text), System.currentTimeMillis())
        for ((tag, s) in shown) if (s.news.title == title && s.news.text == text) gone(c, tag)
    }

    private fun isPhone(k: DeviceKind) = k == DeviceKind.PHONE || k == DeviceKind.TABLET

    private fun show(c: Context, peer: String, n: Notification, lines: List<ChatLine>, quiet: Boolean, note: String? = null, lost: Written? = null) {
        val tag = tag(peer, n.key)
        if (shown.size > MANY) shown.keys.firstOrNull()?.let { shown -= it }
        shown[tag] = Shown(n, lines, note, lost)
        val name = Wunoo.nameOf(peer)
        val picture = n.icon?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
        val reply = n.actions.find { it.reply }
        val group = lines.any { it.sender != null && it.sender != n.title }
        val b = NotificationCompat.Builder(c, if (quiet) QUIET else if (reply != null) TALK else LOUD)
            .setSmallIcon(if (reply != null || lines.isNotEmpty()) R.drawable.ic_message else R.drawable.ic_bell)
            .setColor(MARIGOLD)
            .setContentTitle(n.title)
            // What came in now goes before what did not get out.
            .setContentText(if (lines.isEmpty()) n.text else said(lines.takeLast(1), group, lost.takeIf { quiet || note != null }, true))
            // Android's own style for messages would not say where it comes from.
            .setStyle(NotificationCompat.BigTextStyle().bigText(if (lines.isEmpty()) n.text else said(lines, group, lost)))
            .setSubText(note ?: if (n.app.isEmpty()) name else say("{} on {}", n.app, name))
            .setLargeIcon(picture)
            .setWhen(n.timeMs.toLong())
            .setOnlyAlertOnce(quiet)
            .setSilent(quiet)
            .setAutoCancel(true)
            .setContentIntent(Notices.app(c))
            .setDeleteIntent(does(c, DISMISS, peer, n.key))
        if (lost?.again == true) b.addAction(0, say("Send again"), does(c, AGAIN, peer, n.key, lost.action, lost.text))
        // A computer does not let others press its buttons.
        for (a in n.actions.take(3)) b.addAction(
            NotificationCompat.Action.Builder(0, a.title, does(c, ACT, peer, n.key, a.id))
                .apply { if (a.reply) addRemoteInput(RemoteInput.Builder(TEXT).setLabel(a.title).build()).setAllowGeneratedReplies(false) }
                .build(),
        )
        manager(c).notify(tag, 0, b.build())
    }

    /** The newest at the end, and as much before it as there is room for: the end would be cut off. */
    private fun said(lines: List<ChatLine>, group: Boolean, lost: Written?, short: Boolean = false): CharSequence {
        var room = 300 - (lost?.text?.length ?: 0)
        val last = lines.takeLastWhile { l -> (room > 0).also { room -= maxOf(l.text.length, 40) } }
        return SpannableStringBuilder().apply {
            fun line(who: String?, text: String) {
                if (isNotEmpty()) append('\n')
                if (who != null) append("$who: ", StyleSpan(Typeface.BOLD), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
                append(text)
            }
            if (lost == null || !short) for (l in last) line(if (l.sender == null) say("You") else l.sender.takeIf { group }, l.text)
            if (lost != null) line(say("Not sent"), lost.text)
        }
    }

    // Calls

    fun onCall(c: Context, peer: String, m: Msg.Call) {
        val tag = tag(peer, "call")
        val rings = m.phase == CallPhase.RINGING
        val way = Talks.way(peer) != null
        // One that goes on is only worth a word if it can come here.
        if (!rings && (m.phase == CallPhase.IDLE || !way) || !Wunoo.state.value.showNews || Talks.now.value?.phone == peer) return gone(c, tag)
        val who = m.name.ifEmpty { m.number }.ifEmpty { say("Someone") }
        val on = listOf(m.app, Wunoo.nameOf(peer)).filter { it.isNotEmpty() }.let { if (it.size == 2) say("{} on {}", it[0], it[1]) else it.firstOrNull().orEmpty() }
        fun page(take: Boolean) = PendingIntent.getActivity(c, listOf("call", peer, take).hashCode(), CallActivity.intent(c, peer, take), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        if (!rings) return manager(c).notify(
            tag, 0,
            NotificationCompat.Builder(c, QUIET)
                .setSmallIcon(R.drawable.ic_call).setColor(MARIGOLD).setContentTitle(say("On a call with {}", who)).setContentText(on)
                .setContentIntent(page(false)).setOnlyAlertOnce(true).setShowWhen(false).addAction(0, say("Talk here"), page(true)).build(),
        )
        manager(c).notify(
            tag, 0,
            NotificationCompat.Builder(c, CALLS)
                .setSmallIcon(R.drawable.ic_call).setColor(MARIGOLD).setCategory(NotificationCompat.CATEGORY_CALL)
                .setContentTitle(say("{} is calling", who))
                .setContentText(on)
                .setLargeIcon(m.photo?.let { BitmapFactory.decodeByteArray(it, 0, it.size) })
                .setContentIntent(page(false)).setOngoing(true).setOnlyAlertOnce(true).setTimeoutAfter(90_000)
                .apply { if (way) addAction(0, say("Answer here"), page(true)) }
                .addAction(0, say("Silence"), does(c, SILENCE, peer, "call"))
                .addAction(0, say("Decline"), does(c, DECLINE, peer, "call"))
                .build(),
        )
    }

    // What is done with them here

    private const val DISMISS = "news_dismiss"
    private const val ACT = "news_act"
    private const val AGAIN = "news_again"
    private const val SILENCE = "news_silence"
    private const val DECLINE = "news_decline"
    private const val TEXT = "text"

    /** They count as the same if they have appeared here within that time. */
    private const val SAME = 10 * 60_000L
    private const val MANY = 80

    private fun does(c: Context, what: String, peer: String, key: String, action: String = "", text: String = ""): PendingIntent = PendingIntent.getBroadcast(
        c, listOf(what, peer, key, action).hashCode(),
        Intent(c, Receiver::class.java).setAction(what).putExtra("peer", peer).putExtra("key", key).putExtra("action", action).putExtra(TEXT, text),
        // What somebody writes is put into it.
        PendingIntent.FLAG_UPDATE_CURRENT or if (what == ACT) PendingIntent.FLAG_MUTABLE else PendingIntent.FLAG_IMMUTABLE,
    )

    class Receiver : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) {
            val peer = i.getStringExtra("peer") ?: return
            val key = i.getStringExtra("key") ?: return
            val name = Wunoo.nameOf(peer)
            fun send(m: Msg) = Wunoo.send(m, peer).also { if (!it) Wunoo.toast(say("{} is not reachable right now", name)) }
            when (i.action) {
                DISMISS -> {
                    shown -= tag(peer, key)
                    Wunoo.send(Msg.NotificationDismiss(key), peer)
                }
                SILENCE -> send(Msg.CallSilence)
                DECLINE -> send(Msg.CallEnd)
                AGAIN -> write(c, Written(peer, key, i.getStringExtra("action").orEmpty(), i.getStringExtra(TEXT) ?: return))
                ACT -> {
                    val action = i.getStringExtra("action").orEmpty()
                    val text = RemoteInput.getResultsFromIntent(i)?.getCharSequence(TEXT)?.toString()?.trim().orEmpty()
                    if (text.isNotEmpty()) return write(c, Written(peer, key, action, text))
                    send(Msg.NotificationAct(key, action, null))
                    gone(c, tag(peer, key))
                }
            }
        }
    }

    private fun write(c: Context, w: Written) {
        written += w
        if (!Wunoo.send(Msg.NotificationAct(w.key, w.action, w.text), w.peer)) return notSent(c, w, say("{} is out of reach", Wunoo.nameOf(w.peer)), quiet = true)
        val s = shown[tag(w.peer, w.key)] ?: return
        // As long as it does not change, it looks as if it was still on its way.
        show(c, w.peer, s.news, s.lines.ifEmpty { listOf(ChatLine(s.news.title, s.news.text, s.news.timeMs)) } + mine(w.text), true)
        main.postDelayed({
            if (w in written) shown[tag(w.peer, w.key)]?.let { show(c, w.peer, it.news, it.lines, true, say("Still sending")) }
        }, 4_000)
    }

    /** It must not look as if it had been sent. Whoever wrote it may be looking elsewhere by now. */
    private fun notSent(c: Context, w: Written, why: String?, quiet: Boolean = false) {
        if (!written.remove(w)) return
        val s = shown[tag(w.peer, w.key)] ?: return Wunoo.toast(if (why != null) say("Not sent: {}", why) else say("Not sent"))
        val i = s.lines.indexOfLast { it.sender == null && it.text == w.text }
        val lines = s.lines.filterIndexed { j, _ -> j != i }.ifEmpty { listOf(ChatLine(s.news.title, s.news.text, s.news.timeMs)) }
        show(c, w.peer, s.news, lines, quiet, why, if (why != null) w else Written(w.peer, w.key, w.action, w.text, again = false))
    }

    fun onReplyDone(c: Context, peer: String, m: Msg.ReplyDone) {
        val w = written.find { it.peer == peer && it.key == m.key && it.text == m.text } ?: return
        if (!m.ok) return notSent(c, w, null)
        written -= w
        shown[tag(peer, m.key)]?.let { if (it.note != null) show(c, peer, it.news, it.lines, true) }
    }
}
