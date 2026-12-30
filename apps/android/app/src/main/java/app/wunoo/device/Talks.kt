package app.wunoo.device

import app.wunoo.say
import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import app.wunoo.CallActivity
import app.wunoo.MainActivity
import app.wunoo.R
import app.wunoo.TalkService
import app.wunoo.Wunoo
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import uniffi.wunoo.CallPhase
import uniffi.wunoo.Msg
import uniffi.wunoo.carried

/**
 * Calls of other phones, talked in on this one. No phone gives another one the sound of its call.
 * But it gives it to a computer by Bluetooth, and that one passes it on over the network.
 */
object Talks {
    /** A call on another phone. [since]: when they began to talk, by the clock of [Media.clock]. [at]: the device that has it, if it is not that phone. */
    data class Call(val phone: String, val who: String, val app: String, val rings: Boolean, val photo: ByteArray?, val since: Long?, val at: String? = null) {
        override fun equals(other: Any?) =
            other is Call && phone == other.phone && who == other.who && app == other.app && rings == other.rings && since == other.since && at == other.at && photo.contentEquals(other.photo)

        override fun hashCode() = phone.hashCode() * 31 + who.hashCode()
    }

    /** Talking in the call of [phone], through the computer [via]. [ready]: it waits for this phone to speak. */
    data class Talk(val id: String, val phone: String, val via: String, val ready: Boolean = false, val on: Boolean = false, val away: Boolean = false)

    private val _calls = MutableStateFlow<Map<String, Call>>(emptyMap())
    val calls: StateFlow<Map<String, Call>> = _calls

    private val _now = MutableStateFlow<Talk?>(null)
    val now: StateFlow<Talk?> = _now

    /** The phones whose calls each computer can bring. */
    private val _ways = MutableStateFlow<Map<String, List<String>>>(emptyMap())
    val ways: StateFlow<Map<String, List<String>>> = _ways

    val muted = MutableStateFlow(false)

    /** As loud as the phone can, and not only at the ear. */
    val loud = MutableStateFlow(false)

    /** Another phone that sleeps may need half a minute until a computer has it. */
    private const val PATIENCE = 45_000L
    private val main = Handler(Looper.getMainLooper())

    fun onCall(peer: String, m: Msg.Call) {
        if (m.phase == CallPhase.IDLE) {
            _calls.update { it - peer }
            held -= peer
            main.post { if (_now.value?.phone == peer) end() }
            return
        }
        val before = _calls.value[peer]
        // Started again during the call, an app no longer knows who it is.
        val who = m.name.ifEmpty { m.number }.ifEmpty { before?.who }.orEmpty().ifEmpty { say("Unknown number") }
        val since = m.talkingMs?.let { Media.clock() - it.toLong() } ?: before?.since
        // It is a little different each time.
        val same = before?.since?.takeIf { since != null && kotlin.math.abs(it - since) < 2_000 } ?: since
        _calls.update { it + (peer to Call(peer, who, m.app, m.phase == CallPhase.RINGING, m.photo ?: before?.photo, same, held[peer]?.second)) }
    }

    /** By phone, the computer that has its sound, and the device that hears it. */
    private val held = ConcurrentHashMap<String, Pair<String, String>>()

    /** A computer has the call of [Msg.CallSound.phone], for itself or for somebody else, or does not any more. */
    fun onSound(peer: String, m: Msg.CallSound) {
        // The one that lets go may speak after the one that took over.
        if (m.here) held[m.phone] = peer to m.at.ifEmpty { peer } else if (held[m.phone]?.first == peer) held -= m.phone
        _calls.update { all -> all[m.phone]?.let { all + (m.phone to it.copy(at = held[m.phone]?.second)) } ?: all }
    }

    fun onWays(peer: String, phones: List<String>) = _ways.update { it + (peer to phones) }

    /** The computer through which it can come here. */
    fun way(phone: String): String? = Wunoo.state.value.online.firstOrNull { it.id != phone && _ways.value[it.id]?.contains(phone) == true }?.id

    /** Takes the call. The microphone may be used by now, and a page of Wunoo is open. */
    fun take(c: Context, phone: String) {
        if (_now.value?.phone == phone) return
        val via = way(phone) ?: return Wunoo.toast(say("No computer near {} can bring its calls here now", Wunoo.nameOf(phone)))
        end()
        muted.value = false
        loud.value = false
        val t = Talk(UUID.randomUUID().toString(), phone, via)
        _now.value = t
        TalkService.begin(c)
        main.postDelayed({ if (_now.value?.let { it.id == t.id && !it.on } == true) end(say("The call did not come here in time")) }, PATIENCE)
    }

    /** Everything is there to hear it. */
    fun ask(t: Talk) {
        if (!Wunoo.send(Msg.CallCarry(t.id, t.phone), t.via)) end(say("{} is not reachable right now", Wunoo.nameOf(t.via)))
    }

    fun onCarried(peer: String, m: Msg.CallCarried) = main.post {
        _now.update { if (it?.id != m.id || it.via != peer) it else if (m.on) it.copy(on = true, ready = true) else it.copy(ready = true) }
    }.let { }

    fun onEnd(peer: String, m: Msg.CallCarryEnd) = main.post {
        val t = _now.value?.takeIf { it.id == m.id && it.via == peer } ?: return@post
        _now.value = null
        if (t.phone in _calls.value) Wunoo.toast(m.why.ifEmpty { say("The call is on {} again", Wunoo.nameOf(t.phone)) })
    }.let { }

    fun away(id: String, on: Boolean) = _now.update { if (it?.id == id) it.copy(away = on) else it }

    /** The phone has its call back, unless it is over anyway. */
    fun end(why: String? = null) {
        val t = _now.value ?: return
        _now.value = null
        Wunoo.send(Msg.CallCarryEnd(t.id, ""), t.via)
        if (why != null) Wunoo.toast(why)
    }

    fun hangUp() {
        val t = _now.value ?: return
        if (!Wunoo.send(Msg.CallEnd, t.phone)) Wunoo.toast(say("{} is not reachable right now", Wunoo.nameOf(t.phone)))
    }

    /** What [Talk.id] is for sound that comes from the computer. */
    fun comes(t: Talk) = carried(t.id)

    /** Somebody at the other phone wants to go on here. */
    fun onOffer(c: Context, peer: String, phone: String) = main.post {
        val call = _calls.value[phone]?.takeIf { peer == phone || Wunoo.state.value.computers.any { p -> p.id == peer } } ?: return@post
        if (_now.value?.phone == phone) return@post
        if (MainActivity.visible) c.startActivity(CallActivity.intent(c, phone))
        else Notices.takeCall(c, say("Take over the call with {}?", call.who), say("It is on {}", Wunoo.nameOf(phone)), phone)
    }.let { }

    fun lost(peer: String) {
        _ways.update { it - peer }
        for ((phone, h) in held) if (h.first == peer) onSound(peer, Msg.CallSound(phone, false, ""))
        // While it is talked in here, the computer still knows how it goes on.
        if (_now.value?.phone != peer) _calls.update { it - peer }
    }

    /** At the ear, or for everybody around. What is plugged in or worn goes before the ear. */
    @SuppressLint("NewApi")
    fun route(c: Context, loud: Boolean) {
        val a = c.getSystemService(AudioManager::class.java)
        if (Build.VERSION.SDK_INT < 31) {
            @Suppress("DEPRECATION")
            a.isSpeakerphoneOn = loud
            return
        }
        val speaker = a.availableCommunicationDevices.find { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
        if (loud && speaker != null) a.setCommunicationDevice(speaker) else a.clearCommunicationDevice()
    }
}
