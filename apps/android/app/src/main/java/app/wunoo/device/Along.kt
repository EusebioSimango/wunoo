package app.wunoo.device

import android.content.Context
import android.util.Log
import app.wunoo.AlongActivity
import app.wunoo.AlongService
import app.wunoo.Wunoo
import app.wunoo.WunooState
import app.wunoo.mine
import app.wunoo.say
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.wunoo.Choir
import uniffi.wunoo.Msg
import uniffi.wunoo.Peer
import uniffi.wunoo.Picture
import uniffi.wunoo.PointerShape
import uniffi.wunoo.Viewer
import uniffi.wunoo.Watched

/**
 * One sound on several devices at the same moment: from this phone to others, or from another device
 * to this phone. All of them belong to the same person, and nothing is seen or recorded, so nobody
 * is asked at the ones that play along. They say with whom, and stop with one tap.
 */
object Along {
    /** This phone plays what that device does. */
    data class With(val id: String, val peer: String)

    /** Others that play what this phone does: the id of each, by device, and whether it does already. */
    data class Other(val id: String, val joined: Boolean)

    private val _with = MutableStateFlow<With?>(null)
    val with = _with.asStateFlow()
    private val _others = MutableStateFlow<Map<String, Other>>(emptyMap())
    val others = _others.asStateFlow()

    private var hears: Hears? = null
    /** Wi-Fi that naps between two parts would make all of them wait longer. */
    private var hurry: Hurry? = null
    private var choir: Choir? = null

    /** Whether others could play along, and whether they do. */
    fun state(s: WunooState): Boolean? = if (_others.value.isNotEmpty()) true else if (could(s).isEmpty()) null else false

    fun could(s: WunooState): List<Peer> = s.online.filter { it.along }

    // Playing along

    /** Another device wants to be heard here as well. */
    fun onAsk(c: Context, peer: String, id: String) {
        // It would hear itself by way of this one.
        AlongService.stop(c)
        stop(c)
        Wunoo.watchScreen(peer, id, object : Viewer {
            override fun onPicture(picture: Picture, last: Boolean) = true
            override fun onShape(shape: PointerShape) = Unit
            override fun onPointer(x: Float, y: Float, shape: UInt) = Unit
            override fun onQuiet(quiet: Boolean) = Unit
            override fun onEnd() {
                Wunoo.scope.launch(Dispatchers.Main) { if (_with.value?.id == id) stop(c) }
            }
        })
        val ear = Wunoo.playAlong(peer)
        val h = ear?.let { Hears(c, it) { Wunoo.scope.launch(Dispatchers.Main) { if (_with.value?.id == id) stop(c) } } }
        if (h?.begin() != true) {
            Wunoo.stopWatching(id)
            Wunoo.send(Msg.ScreenEnd(id, say("Something else is heard on {} now", Wunoo.state.value.name)), peer)
            return
        }
        hears = h
        hurry = Hurry(c).also { it.begin() }
        _with.value = With(id, peer)
        Wunoo.send(Msg.PlaysAlong(id), peer)
        Notices.along(c, say("Playing along with {}", Wunoo.nameOf(peer)))
    }

    /** This phone no longer does. */
    fun stop(c: Context) {
        hears?.stop()
        hears = null
        hurry?.end()
        hurry = null
        val w = _with.value ?: return
        _with.value = null
        Wunoo.stopWatching(w.id)
        Wunoo.send(Msg.ScreenEnd(w.id, ""), w.peer)
        Notices.cancelAlong(c)
    }

    // Being heard on others

    /** On that device, or on all that can. Android wants a yes for it here. */
    fun play(c: Context, on: String?, yes: Boolean) {
        if (!yes) return if (on == null) AlongService.stop(c) else leave(c, on)
        if (could(Wunoo.state.value).none { on == null || it.id == on }) return Wunoo.toast(say("No other device can play along right now"))
        if (AlongService.runs) ask(on) else c.startActivity(AlongActivity.intent(c, on))
    }

    /** This phone is ready for it. */
    fun begin(c: Choir?, on: String?) {
        choir = c
        ask(on)
    }

    private fun ask(on: String?) {
        for (d in could(Wunoo.state.value)) {
            if (on != null && d.id != on || d.id in _others.value) continue
            val id = UUID.randomUUID().toString()
            _others.update { it + (d.id to Other(id, false)) }
            Wunoo.send(Msg.PlayAlong(id), d.id)
            Wunoo.scope.launch(Dispatchers.Main) {
                delay(PATIENCE)
                if (_others.value[d.id]?.let { it.id == id && !it.joined } != true) return@launch
                Wunoo.toast(say("{} did not answer", d.name))
                leave(Wunoo.context, d.id)
            }
        }
    }

    /** That device is ready. */
    fun onReady(c: Context, peer: String, id: String) {
        val choir = choir
        if (choir == null || _others.value[peer]?.let { it.id == id && !it.joined } != true) {
            Wunoo.send(Msg.ScreenEnd(id, ""), peer)
            return
        }
        val show = Wunoo.showScreen(peer, id, true, object : Watched {
            override fun onKeyWanted() = Unit
            override fun onAway(away: Boolean) = Unit
            override fun onEnd() {
                Wunoo.scope.launch(Dispatchers.Main) { gone(c, peer, id) }
            }
        }) ?: return gone(c, peer, id)
        choir.join(peer, show)
        show.close()
        _others.update { it + (peer to Other(id, true)) }
        Log.d("wunoo", "${_others.value.size} play along")
    }

    private fun leave(c: Context, peer: String) {
        val o = _others.value[peer] ?: return
        Wunoo.send(Msg.ScreenEnd(o.id, ""), peer)
        gone(c, peer, o.id)
    }

    /** Nobody is there any more. */
    private fun gone(c: Context, peer: String, id: String) {
        if (_others.value[peer]?.id != id) return
        choir?.leave(peer)
        _others.update { it - peer }
        if (_others.value.isEmpty()) AlongService.stop(c)
    }

    /** This phone is heard itself again. */
    fun over() {
        for ((peer, o) in _others.value) Wunoo.send(Msg.ScreenEnd(o.id, ""), peer)
        _others.value = emptyMap()
        choir?.close()
        choir = null
    }

    /** Ended or refused there, if it is about any of this. */
    fun onEnd(c: Context, peer: String, id: String, reason: String) {
        val ours = _others.value[peer]?.id == id || _with.value?.let { it.id == id && it.peer == peer } == true
        if (!ours) return
        gone(c, peer, id)
        if (_with.value?.id == id) stop(c)
        if (reason.isNotEmpty()) Wunoo.toast(reason)
    }

    fun unheard(app: String) = Wunoo.toast(say("{} is only heard on this {}: it does not let other apps hear it", app, mine))

    private const val PATIENCE = 12_000L
}
