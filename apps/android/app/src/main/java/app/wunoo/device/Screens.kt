package app.wunoo.device

import android.content.Context
import android.content.Intent
import android.provider.Settings
import app.wunoo.HandsActivity
import app.wunoo.MainActivity
import app.wunoo.R
import app.wunoo.ScreenActivity
import app.wunoo.ScreenService
import app.wunoo.ShowActivity
import app.wunoo.Wunoo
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

    /** Who sees this screen now. */
    @Volatile var shown: Request? = null
        private set

    /** A question, or an offer, is not open for ever. */
    private const val PATIENCE = 60_000L

    fun newId(): String = java.util.UUID.randomUUID().toString()

    private fun mayOpen(c: Context) = MainActivity.visible || Settings.canDrawOverlays(c)

    // Looking

    fun see(c: Context, peer: String, camera: Boolean = false) = look(c, Request(newId(), peer, false, camera = camera))

    private fun look(c: Context, r: Request) {
        close()
        _usable.value = null
        _seen.value = r
        c.startActivity(ScreenActivity.intent(c, r))
    }

    /** Whether [r] can be asked for: the window for it is there. */
    fun ask(r: Request): Boolean {
        val ask = if (r.camera) Msg.CameraAsk(r.id, Eyes.hevc, false, "") else Msg.ScreenAsk(r.id, Eyes.hevc, true, false)
        if (Wunoo.send(ask, r.peer)) return true
        Wunoo.toast("${Wunoo.nameOf(r.peer)} is not reachable right now")
        return false
    }

    /** Enough seen, or nobody answered. */
    fun close(why: String? = null) {
        val r = _seen.value ?: return
        _seen.value = null
        Wunoo.stopWatching(r.id)
        Wunoo.send(Msg.ScreenEnd(r.id, ""), r.peer)
        why?.let(Wunoo::toast)
    }

    /** Another device wants to be looked at. */
    fun onOffer(c: Context, peer: String, id: String) {
        val r = Request(id, peer, true)
        if (mayOpen(c)) look(c, r) else Notices.screen(
            c, "${Wunoo.nameOf(peer)} shows you its screen", "Tap to see it", ScreenActivity.intent(c, r),
        )
    }

    /** From the notification: nothing was opened before the tap. */
    fun opened(r: Request) {
        Notices.cancelScreen(Wunoo.context)
        if (_seen.value?.id == r.id) return
        close()
        _usable.value = null
        _seen.value = r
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
        if (Wunoo.send(Msg.ScreenHandsAsk(r.id), r.peer)) Wunoo.toast("Now allow it on ${Wunoo.nameOf(r.peer)}")
    }

    fun shown(r: Request?) {
        if (r == null) Hands.letGo()
        shown = r
        r?.let { Wunoo.send(Msg.ScreenHands(it.id, Hands.on), it.peer) }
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
        else Notices.screen(c, "Use this phone from ${Wunoo.nameOf(peer)}?", "Tap to see how to allow it", page, R.drawable.ic_touch)
    }

    // Showing

    fun offer(c: Context, peer: String) = question(c, Request(newId(), peer, true))

    fun onAsk(c: Context, peer: String, id: String, sees: Sees) {
        offered?.takeIf { it.id == id && it.peer == peer }?.let {
            offered = null
            return ScreenService.show(c, it.copy(sees = sees))
        }
        val r = Request(id, peer, false, sees)
        if (mayOpen(c)) question(c, r) else {
            _asked.value = r
            Notices.screen(c, "Show this screen on ${Wunoo.nameOf(peer)}?", "Tap to answer", ShowActivity.intent(c, r))
        }
        Wunoo.scope.launch {
            delay(PATIENCE)
            if (_asked.value?.id == id) answered(null, "Nobody answered on ${Wunoo.state.value.name}")
        }
    }

    private fun question(c: Context, r: Request) {
        _asked.value = r
        c.startActivity(ShowActivity.intent(c, r))
    }

    /** [yes] is what Android gives out when the user agrees. */
    fun answered(yes: Intent?, why: String = "${Wunoo.state.value.name} does not show its screen now") {
        val r = _asked.value ?: return
        _asked.value = null
        Notices.cancelScreen(Wunoo.context)
        if (yes == null) {
            if (!r.offered) Wunoo.send(Msg.ScreenEnd(r.id, why), r.peer)
            return
        }
        if (r.offered) {
            offered = r
            if (!Wunoo.send(Msg.ScreenOffer(r.id), r.peer)) {
                offered = null
                return Wunoo.toast("${Wunoo.nameOf(r.peer)} is not reachable right now")
            }
            Wunoo.scope.launch {
                delay(PATIENCE)
                if (offered?.id == r.id) {
                    offered = null
                    ScreenService.stop(Wunoo.context)
                    Wunoo.toast("${Wunoo.nameOf(r.peer)} did not answer")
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
            Wunoo.toast(reason.ifEmpty { "${Wunoo.nameOf(peer)} did not want to see this screen" })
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
            if (Wunoo.state.value.online.none { it.id == r.peer }) "$name is out of reach"
            else if (r.camera) "$name no longer lends its camera" else "$name no longer shows its screen",
        )
    }
}
