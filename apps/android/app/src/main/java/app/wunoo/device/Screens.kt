package app.wunoo.device

import app.wunoo.say
import android.content.Context
import android.content.Intent
import android.graphics.Point
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.WindowManager
import app.wunoo.HandsActivity
import app.wunoo.MainActivity
import app.wunoo.R
import app.wunoo.ScreenActivity
import app.wunoo.ScreenService
import app.wunoo.ShowActivity
import app.wunoo.SoundActivity
import app.wunoo.Wunoo
import app.wunoo.mine
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import uniffi.wunoo.Msg

/**
 * Seeing the screen of another device, and showing this one. Android asks whoever holds
 * this phone every time, and marks for as long as it lasts that it is being seen.
 */
object Screens {
    /**
     * [offered]: whoever holds this phone wants to show it, rather than being asked to. [sees]: what
     * the other device can do with. [camera]: it is about what its camera sees, not its screen.
     */
    data class Request(val id: String, val peer: String, val offered: Boolean, val sees: Sees = Sees(), val camera: Boolean = false) {
        fun into(i: Intent): Intent =
            i.putExtra("id", id).putExtra("peer", peer).putExtra("offered", offered).putExtra("camera", camera)
                .putExtra("hevc", sees.hevc).putExtra("halves", sees.halves)

        companion object {
            fun of(i: Intent) = Request(
                i.getStringExtra("id")!!, i.getStringExtra("peer")!!,
                i.getBooleanExtra("offered", false),
                Sees(i.getBooleanExtra("hevc", false), i.getBooleanExtra("halves", false)),
                i.getBooleanExtra("camera", false),
            )
        }
    }

    /** The question that waits for an answer. */
    private val _asked = MutableStateFlow<Request?>(null)
    val asked: StateFlow<Request?> = _asked

    /** Agreed to here, and waiting for the other device to look. */
    @Volatile private var offered: Request? = null

    /** The screen that is looked at from here. */
    private val _seen = MutableStateFlow<Request?>(null)
    val seen: StateFlow<Request?> = _seen

    /** Whether the device that is seen can be used from here. Null if it has not said so. */
    private val _usable = MutableStateFlow<Boolean?>(null)
    val usable: StateFlow<Boolean?> = _usable

    /** Whether the device that is seen is heard here. Null if it cannot be. */
    private val _heard = MutableStateFlow<Boolean?>(null)
    val heard: StateFlow<Boolean?> = _heard
    private var hears: Hears? = null
    /** Nobody has to allow it there first. */
    private var mayHear = false
    /** The user wants to hear it here, also if that has to wait. */
    private var wants = false

    /** Who sees this screen now, and whether what this phone plays is heard there. */
    @Volatile var shown: Request? = null
        private set
    @Volatile var says = false
        private set

    /** Nobody sees it now, but that device does again as soon as it is back. */
    @Volatile var away = false
        private set

    /** A question, or an offer, is not open for ever. */
    private const val PATIENCE = 60_000L

    fun newId(): String = java.util.UUID.randomUUID().toString()

    /** Whether Android lets Wunoo open a page by itself. */
    fun mayOpen(c: Context) = MainActivity.visible || Settings.canDrawOverlays(c)

    // Looking

    /** [from]: how its page opens. */
    fun see(c: Context, peer: String, camera: Boolean = false, from: Bundle? = null) = look(c, Request(newId(), peer, false, camera = camera), from)

    private fun look(c: Context, r: Request, from: Bundle? = null) {
        close()
        _usable.value = null
        _heard.value = null
        _seen.value = r
        c.startActivity(ScreenActivity.intent(c, r), from)
    }

    /** Whether [r] can be asked for: the window for it is there. */
    fun ask(r: Request): Boolean {
        val ask = if (r.camera) Msg.CameraAsk(r.id, Eyes.hevc, false, "") else size().let { (w, h) -> Msg.ScreenAsk(r.id, Eyes.hevc, true, false, w, h) }
        if (Wunoo.send(ask, r.peer)) return true
        Wunoo.toast(say("{} is not reachable right now", Wunoo.nameOf(r.peer)))
        return false
    }

    /** Enough seen, or nobody answered. */
    fun close(why: String? = null) {
        val r = _seen.value ?: return
        _seen.value = null
        wants = false
        mute()
        Wunoo.stopWatching(r.id)
        Wunoo.send(Msg.ScreenEnd(r.id, ""), r.peer)
        why?.let(Wunoo::toast)
    }

    /** All of this screen in dots, whichever way it is held now. */
    private fun size(): Pair<UInt, UInt> {
        val w = Wunoo.context.getSystemService(WindowManager::class.java)
        val (x, y) = if (Build.VERSION.SDK_INT >= 30) w.maximumWindowMetrics.bounds.run { width() to height() }
        else @Suppress("DEPRECATION") Point().also(w.defaultDisplay::getRealSize).run { x to y }
        return x.toUInt() to y.toUInt()
    }

    /** Another device wants to be looked at. [monitor]: this one is to be one more monitor of it. */
    fun onOffer(c: Context, peer: String, id: String, monitor: Boolean) {
        val r = Request(id, peer, true)
        if (mayOpen(c)) look(c, r) else Notices.screen(
            c, if (monitor) say("Second monitor of {}", Wunoo.nameOf(peer)) else say("{} shows you its screen", Wunoo.nameOf(peer)),
            if (monitor) say("Tap to begin") else say("Tap to see it"), ScreenActivity.intent(c, r),
        )
    }

    /** From the notification: nothing was opened before the tap. */
    fun opened(r: Request) {
        Notices.cancelScreen(Wunoo.context)
        if (_seen.value?.id == r.id) return
        close()
        _usable.value = null
        _heard.value = null
        _seen.value = r
    }

    // Hearing it

    private fun prefs(c: Context) = c.getSharedPreferences("wunoo", Context.MODE_PRIVATE)

    /** It can be heard, too, and maybe it is. [may]: nobody has to allow that there first. */
    fun onSound(c: Context, peer: String, id: String, may: Boolean, on: Boolean) {
        if (_seen.value?.let { it.id == id && it.peer == peer } != true) return
        val first = _heard.value == null
        mayHear = may
        if (on) {
            if (wants && hears == null) play(c, peer)
        } else {
            // It was not allowed there, or it stops for a while, as for a call on a computer.
            if (!may) wants = false
            mute()
        }
        _heard.value = on && hears != null
        // As it was the last time. But nobody is asked for it unless the user wants that now.
        if (first && may && prefs(c).getBoolean("hear", false)) hear(c, true)
    }

    /** The user wants to hear it here, or no longer. */
    fun wantsSound(c: Context, on: Boolean) {
        prefs(c).edit().putBoolean("hear", on).apply()
        if (on && !mayHear) _seen.value?.let { Wunoo.toast(say("Now allow it on {}", Wunoo.nameOf(it.peer))) }
        hear(c, on)
    }

    private fun hear(c: Context, on: Boolean) {
        val r = _seen.value ?: return
        mute()
        wants = on && play(c, r.peer)
        if (on && !wants) return Wunoo.toast(say("Something else is heard here now"))
        if (!on) _heard.value = false
        Wunoo.send(Msg.ScreenSoundAsk(r.id, on), r.peer)
    }

    @Synchronized
    private fun play(c: Context, peer: String): Boolean {
        // It is over once another player begins here.
        val h = Hears(c, Wunoo.hear(peer) ?: return false) { hear(c, false) }
        return h.begin().also { if (it) hears = h }
    }

    @Synchronized
    private fun mute() {
        hears?.stop()
        hears = null
    }

    // Being heard

    /** Whoever sees this screen wants to hear this phone, or no longer. */
    fun onSoundAsk(c: Context, peer: String, id: String, on: Boolean) {
        if (shown?.let { it.id == id && it.peer == peer } == true) ScreenService.sound(c, on)
    }

    /** Whether it is so now. */
    fun says(on: Boolean) {
        val r = shown ?: return
        says = on
        Wunoo.send(Msg.ScreenSound(r.id, true, on), r.peer)
        Notices.updateShown(Wunoo.context, Wunoo.nameOf(r.peer))
    }

    /** Android wants that whoever holds this phone allows it, once. */
    fun askSound(c: Context) {
        val r = shown ?: return
        val page = SoundActivity.intent(c, r.id, r.peer)
        if (mayOpen(c)) c.startActivity(page)
        else Notices.screen(c, say("Let {} hear this {}?", Wunoo.nameOf(r.peer), mine), say("Tap to allow it"), page, R.drawable.ic_volume)
    }

    fun soundAnswered(c: Context, id: String?, yes: Boolean) {
        val r = shown?.takeIf { it.id == id } ?: return
        if (yes) ScreenService.sound(c, true) else Wunoo.send(Msg.ScreenSound(r.id, false, false), r.peer)
    }

    /** [app] plays something that no other app may hear. */
    fun unheard(app: String) {
        shown?.let { Wunoo.send(Msg.Problem(say("{} is only heard on {}: it does not let other apps hear it", app, Wunoo.state.value.name)), it.peer) }
    }

    // Using it, see [Hands]

    fun onHands(peer: String, id: String, on: Boolean) {
        if (_seen.value?.let { it.id == id && it.peer == peer && !it.camera } == true) _usable.value = on
    }

    /** Nobody knows yet how a computer is used by its picture. */
    fun isNew(c: Context): Boolean {
        val prefs = c.getSharedPreferences("wunoo", Context.MODE_PRIVATE)
        val before = prefs.getInt("used", 0)
        if (before < 3) prefs.edit().putInt("used", before + 1).apply()
        return before < 3
    }

    /** Whoever holds the other device should allow it. */
    fun askHands() {
        val r = _seen.value ?: return
        if (Wunoo.send(Msg.ScreenHandsAsk(r.id), r.peer)) Wunoo.toast(say("Now allow it on {}", Wunoo.nameOf(r.peer)))
    }

    fun shown(r: Request?) {
        if (r == null) Hands.letGo()
        shown = r
        says = false
        away = false
        r?.let {
            Wunoo.send(Msg.ScreenHands(it.id, Hands.on), it.peer)
            Wunoo.send(Msg.ScreenSound(it.id, ScreenService.mayBeHeard(Wunoo.context), false), it.peer)
        }
    }

    fun away(on: Boolean) {
        val r = shown ?: return
        away = on
        Wunoo.shownTo(r.peer, on)
        // It has not heard of what changed meanwhile.
        if (on) Hands.letGo() else Wunoo.send(Msg.ScreenSound(r.id, ScreenService.mayBeHeard(Wunoo.context), says), r.peer)
        tellHands()
    }

    /** Whoever sees this phone can now use it, too, or no longer can. */
    fun tellHands() {
        val r = shown ?: return
        Wunoo.send(Msg.ScreenHands(r.id, Hands.on), r.peer)
        Notices.updateShown(Wunoo.context, Wunoo.nameOf(r.peer))
    }

    fun onHandsAsk(c: Context, peer: String, id: String) {
        if (shown?.let { it.id == id && it.peer == peer } != true) return
        if (Hands.on) return tellHands()
        val page = HandsActivity.intent(c, peer)
        if (mayOpen(c)) c.startActivity(page)
        else Notices.screen(c, say("Use this {} from {}?", mine, Wunoo.nameOf(peer)), say("Tap to see how to allow it"), page, R.drawable.ic_touch)
    }

    // Showing

    fun offer(c: Context, peer: String) = question(c, Request(newId(), peer, true))

    fun onAsk(c: Context, peer: String, id: String, sees: Sees) {
        offered?.takeIf { it.id == id && it.peer == peer }?.let {
            offered = null
            return ScreenService.show(c, it.copy(sees = sees))
        }
        // It was out of reach for a moment, and asks again.
        if (_asked.value?.let { it.id == id && it.peer == peer } == true) return
        val r = Request(id, peer, false, sees)
        if (mayOpen(c)) question(c, r) else {
            _asked.value = r
            Notices.screen(c, say("Show this screen on {}?", Wunoo.nameOf(peer)), say("Tap to answer"), ShowActivity.intent(c, r))
        }
        Wunoo.scope.launch {
            delay(PATIENCE)
            if (_asked.value?.id == id) answered(null, say("Nobody answered on {}", Wunoo.state.value.name))
        }
    }

    private fun question(c: Context, r: Request) {
        _asked.value = r
        c.startActivity(ShowActivity.intent(c, r))
    }

    /** [yes] is what Android gives out when the user agrees. */
    fun answered(yes: Intent?, why: String = say("{} does not show its screen now", Wunoo.state.value.name)) {
        val r = _asked.value ?: return
        _asked.value = null
        Notices.cancelScreen(Wunoo.context)
        if (yes == null) {
            if (!r.offered) Wunoo.send(Msg.ScreenEnd(r.id, why), r.peer)
            return
        }
        if (r.offered) {
            offered = r
            if (!Wunoo.send(Msg.ScreenOffer(r.id, false), r.peer)) {
                offered = null
                return Wunoo.toast(say("{} is not reachable right now", Wunoo.nameOf(r.peer)))
            }
            Wunoo.scope.launch {
                delay(PATIENCE)
                if (offered?.id == r.id) {
                    offered = null
                    ScreenService.stop(Wunoo.context)
                    Wunoo.toast(say("{} did not answer", Wunoo.nameOf(r.peer)))
                }
            }
        }
        // Android wants the service to run before the first picture is taken.
        ScreenService.begin(Wunoo.context, r, yes)
    }

    // From the other device

    fun onEnd(c: Context, peer: String, id: String, reason: String) {
        if (_seen.value?.let { it.id == id && it.peer == peer } == true) return close(reason.ifEmpty { null })
        if (_asked.value?.let { it.id == id && it.peer == peer } == true) {
            _asked.value = null
            Notices.cancelScreen(c)
        }
        if (offered?.let { it.id == id && it.peer == peer } == true) {
            offered = null
            ScreenService.stop(c)
            Wunoo.toast(reason.ifEmpty { say("{} did not want to see this screen", Wunoo.nameOf(peer)) })
        }
        // One that is being shown ends with its pictures.
    }

    fun lost(c: Context, peer: String) {
        if (_asked.value?.peer == peer) {
            _asked.value = null
            Notices.cancelScreen(c)
        }
        if (offered?.peer == peer) {
            offered = null
            ScreenService.stop(c)
        }
    }

    /** No more pictures come, and it was not us who ended it. */
    fun gone(id: String) {
        val r = _seen.value?.takeIf { it.id == id } ?: return
        val name = Wunoo.nameOf(r.peer)
        close(
            if (Wunoo.state.value.online.none { it.id == r.peer }) say("{} is out of reach", name)
            else if (r.camera) say("{} no longer lends its camera", name) else say("{} no longer shows its screen", name),
        )
    }
}
