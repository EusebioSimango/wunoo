package app.wunoo.device

import app.wunoo.say
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import app.wunoo.CameraActivity
import app.wunoo.CameraService
import app.wunoo.MainActivity
import app.wunoo.R
import app.wunoo.Wunoo
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import uniffi.wunoo.Msg

/**
 * Lending a camera of this phone to another device. Whoever holds the phone has to agree every
 * time, and can see for as long as it lasts that it is so.
 */
object Cameras {
    /** [app]: what wants to use it there. Empty if someone looks. */
    data class Request(val id: String, val peer: String, val sees: Sees, val app: String)

    /** The camera, and what the others get of it. */
    class Live(val camera: Camera, val video: Video)

    /** The question that waits for an answer. */
    private val _asked = MutableStateFlow<Request?>(null)
    val asked: StateFlow<Request?> = _asked

    /** Agreed to, until it is over. */
    private val _lent = MutableStateFlow<Request?>(null)
    val lent: StateFlow<Request?> = _lent

    /** Once it runs. */
    val live = MutableStateFlow<Live?>(null)

    /** The link is gone. Whoever has the camera may be back any moment, and goes on without a new question. */
    val away = MutableStateFlow(false)

    private const val PATIENCE = 60_000L

    /** Questions come and go where the page lives that shows them. Otherwise it could close with a new one. */
    private val main = Handler(Looper.getMainLooper())

    fun onAsk(c: Context, r: Request) {
        main.post { ask(c, r) }
    }

    private fun ask(c: Context, r: Request) {
        // It was out of reach for a moment and has not seen anything yet.
        if (_lent.value?.let { it.id == r.id && it.peer == r.peer } == true) return
        // Whoever has it already may want it for something else.
        if (_lent.value?.peer == r.peer) return lend(c, r)
        if (_asked.value?.let { it.id == r.id && it.peer == r.peer } == true) return
        if (_asked.value?.let { it.peer != r.peer } == true) {
            Wunoo.send(Msg.ScreenEnd(r.id, say("Another device asks for the camera of {} right now", Wunoo.state.value.name)), r.peer)
            return
        }
        _asked.value = r
        val open = CameraActivity.intent(c)
        if (MainActivity.visible || Settings.canDrawOverlays(c)) c.startActivity(open)
        else Notices.screen(c, say("Lend this camera to {}?", Wunoo.nameOf(r.peer)), say("Tap to answer"), open, R.drawable.ic_camera)
        Wunoo.scope.launch {
            delay(PATIENCE)
            if (_asked.value?.id == r.id) refuse(say("Nobody answered on {}", Wunoo.state.value.name))
        }
    }

    fun agree(c: Context) {
        val r = _asked.value ?: return
        lend(c, r)
        _asked.value = null
        Notices.cancelScreen(c)
    }

    private fun lend(c: Context, r: Request) {
        val before = _lent.value
        _lent.value = r
        CameraService.lend(c)
        if (before != null && before.peer != r.peer) Wunoo.send(Msg.ScreenEnd(before.id, say("{} lent its camera to another device", Wunoo.state.value.name)), before.peer)
    }

    fun refuse(why: String = say("{} does not lend its camera now", Wunoo.state.value.name)) {
        val r = _asked.value ?: return
        _asked.value = null
        Notices.cancelScreen(Wunoo.context)
        Wunoo.send(Msg.ScreenEnd(r.id, why), r.peer)
    }

    /** Whoever holds this phone has had enough, or the camera has: then [why] says so. */
    fun stop(c: Context, why: String? = null) {
        val r = _lent.value ?: return
        if (why != null) Wunoo.toast(why)
        // Otherwise it would take it for a lost link, and ask again.
        Wunoo.send(Msg.ScreenEnd(r.id, why ?: ""), r.peer)
        over(r)
        CameraService.stop()
    }

    /** Nothing is seen any more. */
    fun over(r: Request) {
        _lent.compareAndSet(r, null)
    }

    // From the other device

    fun onEnd(c: Context, peer: String, id: String) {
        main.post {
            if (_asked.value?.let { it.id == id && it.peer == peer } == true) {
                _asked.value = null
                Notices.cancelScreen(c)
            }
            val r = _lent.value?.takeIf { it.id == id && it.peer == peer } ?: return@post
            over(r)
            CameraService.stop()
        }
    }

    fun lost(c: Context, peer: String) {
        main.post {
            if (_asked.value?.peer != peer) return@post
            _asked.value = null
            Notices.cancelScreen(c)
        }
    }
}
