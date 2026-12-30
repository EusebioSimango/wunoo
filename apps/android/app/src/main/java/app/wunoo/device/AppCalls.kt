package app.wunoo.device

import app.wunoo.say
import android.app.ActivityOptions
import android.app.Notification
import android.app.PendingIntent
import android.app.Person
import android.content.Context
import android.content.Intent
import android.content.res.Resources
import android.graphics.drawable.Icon
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.Parcelable
import android.os.SystemClock
import android.service.notification.StatusBarNotification
import android.telecom.TelecomManager
import android.util.Log
import androidx.core.graphics.drawable.toBitmap
import app.wunoo.AnswerActivity
import app.wunoo.PhoneListener
import app.wunoo.Wunoo
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.wunoo.CallPhase
import uniffi.wunoo.Msg

/**
 * Calls inside other apps: WhatsApp, Telegram, Signal. The phone does not count them as calls, so
 * their notification is all there is to go by, and its buttons are how to answer and hang up.
 * Everything here happens on the main thread.
 */
object AppCalls {
    private class Live(
        /** An app has the same key for every call. */
        val id: Int,
        val key: String,
        val msg: Msg.Call,
        val answer: PendingIntent?,
        val end: PendingIntent?,
        /** If it was already told how, while it rang. */
        val hangUp: PendingIntent?,
        /** Opens the page of the call. */
        val open: PendingIntent?,
        val answeredAt: Long?,
    )

    private var live: Live? = null
        set(l) {
            field = l
            _talking.value = l?.takeIf { it.msg.phase == CallPhase.ACTIVE }?.msg?.app
        }

    /** The app in which they talk right now. */
    private val _talking = MutableStateFlow<String?>(null)
    val talking: StateFlow<String?> = _talking

    private var calls = 0

    /** Its notification is, and another may be on its way. */
    private var gone = false

    /** The last call that was hung up from here. It must not be answered by what is still under way. */
    private var ended = 0
    private val main = Handler(Looper.getMainLooper())

    /** Whether it was a call, and so need not be sent as a notification too. */
    fun take(c: Context, sbn: StatusBarNotification): Boolean {
        // Wunoo's own are about calls on other devices, which would get them back as calls on this one.
        if (sbn.packageName == c.packageName) return true
        val n = sbn.notification
        if (n.category != Notification.CATEGORY_CALL || !(sbn.isOngoing || n.fullScreenIntent != null)) return false
        // Those of the phone itself come from `Calls`, if it may.
        if (isPhone(c, sbn.packageName)) return Calls.reported(c)
        val before = live
        // One at a time. The one that is talked on stays until it is over.
        if (before != null && before.key != sbn.key && before.msg.phase == CallPhase.ACTIVE) return true
        main.removeCallbacks(over)
        gone = false

        val x = n.extras
        val actions = n.actions.orEmpty().filter { it.title != null && it.actionIntent != null }
        val ringing = when (x.getInt("android.callType")) {
            INCOMING, SCREENING -> true
            ONGOING -> false
            else -> actions.size >= 2 && c.getSystemService(AudioManager::class.java).mode != AudioManager.MODE_IN_COMMUNICATION
        }
        val person = x.parcel<Person>("android.callPerson")
        val title = person?.name?.toString()?.ifEmpty { null } ?: x.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty()
        // One that rings under another name, or after they talked, is another call.
        val same = before?.takeIf {
            it.key == sbn.key && !(ringing && (it.msg.phase == CallPhase.ACTIVE || it.msg.name != title))
        }
        // While they talk, some have "Ongoing voice call" where the name was.
        val name = same?.msg?.name?.ifEmpty { null } ?: title
        val photo = same?.msg?.photo ?: photo(c, person?.icon ?: n.getLargeIcon())
        val answeredAt = when {
            ringing -> null
            same?.msg?.phase == CallPhase.RINGING -> SystemClock.elapsedRealtime()
            else -> same?.answeredAt
        }
        val msg = Msg.Call(
            if (ringing) CallPhase.RINGING else CallPhase.ACTIVE, "", name, photo, null, Media.appName(sbn.packageName),
        )
        val (yes, no) = if (ringing) choices(actions) else Pair(null, actions.find { says(it, HANG_UP) } ?: actions.singleOrNull())
        val now = Live(
            same?.id ?: ++calls, sbn.key, msg,
            answer = if (ringing) x.parcel<PendingIntent>("android.answerIntent") ?: yes?.actionIntent else null,
            end = x.parcel<PendingIntent>(if (ringing) "android.declineIntent" else "android.hangUpIntent") ?: no?.actionIntent,
            hangUp = x.parcel<PendingIntent>("android.hangUpIntent"),
            open = n.contentIntent ?: n.fullScreenIntent,
            answeredAt,
        )
        live = now
        // They are posted again every second by some, to show the time.
        if (same == null || same.msg != msg) tell()
        return true
    }

    /**
     * The sound of the phone changes the moment someone answers; the notification says so a while
     * later. To be called again without harm.
     */
    fun listen(c: Context) {
        if (Build.VERSION.SDK_INT < 31 || listening) return
        listening = true
        c.getSystemService(AudioManager::class.java).addOnModeChangedListener(c.mainExecutor) { mode ->
            val l = live
            if (mode != AudioManager.MODE_IN_COMMUNICATION || l == null || l.msg.phase != CallPhase.RINGING) return@addOnModeChangedListener
            // How to hang up comes with the notification, which Android may be slow to pass on.
            for (ms in listOf(300L, 1000L, 3000L, 8000L)) main.postDelayed({ PhoneListener.look(l.key) }, ms)
            live = Live(l.id, l.key, l.msg.copy(phase = CallPhase.ACTIVE), null, l.hangUp, l.hangUp, l.open, SystemClock.elapsedRealtime())
            tell()
        }
    }

    private var listening = false

    /** Some take the notification away and post another when the call is answered. */
    fun gone(key: String) {
        if (live?.key != key) return
        gone = true
        main.removeCallbacks(over)
        main.postDelayed(over, 600)
    }

    private val over = Runnable {
        val m = live?.msg ?: return@Runnable
        live = null
        if (Calls.busy) return@Runnable
        Wunoo.broadcast(m.copy(phase = CallPhase.IDLE, photo = null))
        Wunoo.onCall(null)
        Calls.unsilence(Wunoo.context)
    }

    /** What the other devices should know, unless the phone itself has a call. */
    fun tell() {
        val l = live ?: return
        if (Calls.busy) return
        Wunoo.broadcast(timed(l))
        Wunoo.onCall(l.msg.name.ifEmpty { l.msg.app }.takeIf { l.msg.phase == CallPhase.ACTIVE })
        if (l.msg.phase != CallPhase.RINGING) Calls.unsilence(Wunoo.context)
    }

    /** For a device that connects during a call. */
    fun send(peer: String) = main.post {
        live?.takeIf { !Calls.busy }?.let { Wunoo.send(timed(it), peer) }
    }

    private fun timed(l: Live) =
        l.msg.copy(talkingMs = l.answeredAt?.let { (SystemClock.elapsedRealtime() - it).coerceAtLeast(0).toULong() })

    /** False if there is no such call. */
    fun answer(c: Context, peer: String): Boolean {
        val l = live?.takeIf { !Calls.busy } ?: return false
        fun rings() = live?.id == l.id && canAnswer()
        if (!rings()) return true
        wanted = l.id
        // Android holds a page back for seconds if whoever asks for it has nothing on screen.
        val page = l.answer != null && (Build.VERSION.SDK_INT < 31 || l.answer.isActivity)
        val shown = page && runCatching {
            c.startActivity(Intent(c, AnswerActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }.isSuccess
        if (!shown) pressAnswer(c)
        // Ours may be held back just the same; then there is nothing to lose.
        else main.postDelayed({ if (rings()) pressAnswer(c) }, 1500)
        // An app may refuse without a word, and the caller would hang on.
        main.postDelayed({
            if (rings()) Wunoo.send(Msg.Problem(say("{} has to be answered on the phone this time", l.msg.app)), peer)
        }, if (l.answer == null) 0 else 7500)
        return true
    }

    private fun canAnswer() = !gone && live?.let { it.msg.phase == CallPhase.RINGING && it.id != ended } == true

    fun pressAnswer(c: Context) {
        if (canAnswer() && live?.id == wanted) press(c, live?.answer)
    }

    /** The call that the user said to answer, and no other. */
    private var wanted = 0

    fun end(c: Context, peer: String): Boolean {
        val l = live?.takeIf { !Calls.busy } ?: return false
        ended = l.id
        if (!press(c, l.end)) Wunoo.send(Msg.Problem(say("{} has to be hung up on the phone this time", l.msg.app)), peer)
        return true
    }

    /** Back to the page of the call. */
    fun open(c: Context) = press(c, live?.open)

    private fun press(c: Context, button: PendingIntent?): Boolean {
        // Answering often opens the app, which Android has to be asked for.
        val o = when {
            Build.VERSION.SDK_INT < 34 -> null
            else -> ActivityOptions.makeBasic()
                .setPendingIntentBackgroundActivityStartMode(ActivityOptions.MODE_BACKGROUND_ACTIVITY_START_ALLOWED).toBundle()
        }
        return runCatching { button!!.send(c, 0, null, null, null, null, o) }
            .onFailure { Log.w("wunoo", "a call button did not work", it) }.isSuccess
    }

    /** Which button answers and which declines. Never a guess: they are opposites. */
    private fun choices(all: List<Notification.Action>): Pair<Notification.Action?, Notification.Action?> {
        val yes = all.filter { says(it, ANSWER) }.singleOrNull()
        val no = all.filter { says(it, DECLINE) }.singleOrNull()
        if (all.size != 2 || yes === no) return if (yes === no) Pair(null, null) else Pair(yes, no)
        return Pair(yes ?: all.first { it !== no }, no ?: all.first { it !== yes })
    }

    private fun says(a: Notification.Action, w: Words): Boolean {
        val t = a.title.toString().trim()
        return w.system.any { t.equals(it, ignoreCase = true) } || w.known.containsMatchIn(t)
    }

    /** Android has these words in the language of the phone; apps sometimes use others. */
    private class Words(known: String, vararg names: String) {
        val known = Regex(known, RegexOption.IGNORE_CASE)
        val system = names.mapNotNull {
            val r = Resources.getSystem()
            val id = r.getIdentifier("call_notification_${it}_action", "string", "android")
            if (id == 0) null else r.getString(id)
        }
    }

    private val ANSWER = Words(
        "answer|accept|join|atender|aceitar|contest|acept|répond|accepter|annehmen|rispondi|accetta|beantwoord|opnemen|odbierz|ответ|принять|接听|接受|応答|수락|قبول|رد|जवाब|yanıtla",
        "answer", "answer_video",
    )
    private val DECLINE = Words(
        "decline|reject|ignore|dismiss|recusar|rejeitar|rechaz|refuser|ablehnen|rifiuta|weiger|odrzu|отклон|拒|拒否|거절|رفض|अस्वीकार|reddet",
        "decline",
    )
    private val HANG_UP = Words(
        "hang|end|leave|deslig|encerrar|terminar|colgar|finalizar|raccrocher|auflegen|beenden|riaggancia|ophangen|rozłącz|заверш|挂断|終了|끊기|إنهاء|kapat",
        "hang_up",
    )

    /** Of the phone's own calls. Some makers show them from another app than the one that dials. */
    private fun isPhone(c: Context, app: String) =
        app == c.getSystemService(TelecomManager::class.java).defaultDialerPackage ||
            app.endsWith(".incallui") || app.endsWith(".dialer") || app == "com.android.server.telecom" || app == "com.android.phone"

    private fun photo(c: Context, i: Icon?): ByteArray? = runCatching {
        i?.loadDrawable(c)?.let { Media.jpeg(it.toBitmap(), 480) }
    }.getOrNull()

    @Suppress("DEPRECATION")
    private inline fun <reified T : Parcelable> android.os.Bundle.parcel(key: String): T? =
        runCatching { getParcelable<Parcelable>(key) as? T }.getOrNull()

    private const val INCOMING = 1
    private const val ONGOING = 2
    private const val SCREENING = 3
}
