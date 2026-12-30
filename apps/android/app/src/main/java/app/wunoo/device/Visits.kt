package app.wunoo.device

import app.wunoo.say
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.PowerManager
import android.os.SystemClock
import app.wunoo.HandsActivity
import app.wunoo.R
import app.wunoo.VisitActivity
import app.wunoo.Wunoo
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import uniffi.wunoo.Msg

/**
 * The pointer of a computer comes over to this phone, and what is done there with mouse and
 * keyboard happens here, see [Hands]. Nothing of this screen is seen there.
 */
object Visits {
    data class Guest(val id: String, val peer: String)

    /** Whose pointer is here now. */
    @Volatile var guest: Guest? = null
        private set

    /** Of each computer that has ever wanted to come: whether it may. Whoever holds this phone says so once. */
    private val _known = MutableStateFlow<Map<String, Boolean>>(emptyMap())
    val known: StateFlow<Map<String, Boolean>> = _known

    private var awake: PowerManager.WakeLock? = null
    private var used = 0L

    /** Whoever turns the display off wants to be left alone. */
    private val off = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) = sendHome("")
    }

    private fun prefs(c: Context) = c.getSharedPreferences("guests", Context.MODE_PRIVATE)

    fun start(c: Context) {
        _known.value = prefs(c).all.mapNotNull { (id, may) -> (may as? Boolean)?.let { id to it } }.toMap()
    }

    fun allow(c: Context, peer: String, may: Boolean) {
        prefs(c).edit().putBoolean(peer, may).apply()
        _known.update { it + (peer to may) }
        if (!may && guest?.peer == peer) sendHome("")
    }

    /** It is no longer one of our devices. */
    fun forget(c: Context, peer: String) {
        prefs(c).edit().remove(peer).apply()
        _known.update { it - peer }
        lost(c, peer)
    }

    private fun may(peer: String) = _known.value[peer] == true

    /** It was turned off in the settings. */
    private fun mayNot(peer: String) = _known.value[peer] == false

    /** Whether that pointer may come here, or else what this phone has to allow first. */
    private fun ask(c: Context, peer: String) {
        if (VisitActivity.asks == peer || mayNot(peer)) return
        val page = if (may(peer)) HandsActivity.intent(c, peer, true) else VisitActivity.intent(c, peer)
        if (Screens.mayOpen(c)) c.startActivity(page)
        else Notices.screen(c, say("Let the pointer of {} come here?", Wunoo.nameOf(peer)), say("Tap to answer"), page, R.drawable.ic_pointer)
    }

    /** Whoever sits at that computer has said where this phone lies. */
    fun onBeside(c: Context, peer: String, side: String) {
        if (side.isEmpty() || may(peer) && Hands.on) return
        Wunoo.send(Msg.Problem(first(peer)), peer)
        ask(c, peer)
    }

    /** In words for whoever has the mouse. */
    private fun first(peer: String) = Wunoo.state.value.name.let { me ->
        when {
            may(peer) -> say("Allow on {} first that it can be used from here.", me)
            mayNot(peer) -> say("{} does not let the pointer come. Its settings can change that.", me)
            else -> say("Say on {} that the pointer may come. It asks there now.", me)
        }
    }

    /** The pointer of that computer was pushed over the edge that leads here. */
    fun onVisit(c: Context, peer: String, id: String) {
        if (!may(peer) || !Hands.on) {
            Wunoo.send(Msg.Visited(id, false, 0f, 0f, first(peer)), peer)
            ask(c, peer)
            return
        }
        // There is one pointer here, that of whoever came last.
        guest?.takeIf { it.peer != peer }?.let { sendHome(say("The pointer of {} is on {} now", Wunoo.nameOf(peer), Wunoo.state.value.name)) }
        val before = guest
        guest = Guest(id, peer)
        if (before == null) c.registerReceiver(off, IntentFilter(Intent.ACTION_SCREEN_OFF))
        wake(c)
        Hands.visit(true)
        tell()
    }

    /** How large this display is, so that the pointer goes as far here as it does there. */
    private fun tell() {
        val g = guest ?: return
        val (wide, high) = Hands.size() ?: return
        Wunoo.send(Msg.Visited(g.id, true, wide, high, ""), g.peer)
    }

    /** This phone was turned, or unfolded. */
    fun turned() = tell()

    /** Nobody has to touch the phone first, and it stays on for as long as somebody uses it. */
    @Suppress("DEPRECATION")
    private fun wake(c: Context) {
        awake = awake ?: c.getSystemService(PowerManager::class.java).newWakeLock(
            PowerManager.SCREEN_BRIGHT_WAKE_LOCK or PowerManager.ACQUIRE_CAUSES_WAKEUP or PowerManager.ON_AFTER_RELEASE, "wunoo:visit",
        ).apply { setReferenceCounted(false) }
        used = SystemClock.elapsedRealtime()
        runCatching { awake?.acquire(STAYS) }
    }

    /**
     * Something was done with that mouse or keyboard. If nothing more comes, the display goes off
     * as it does otherwise, and the pointer goes home then.
     */
    fun use() {
        val now = SystemClock.elapsedRealtime()
        if (now - used < OFTEN) return
        used = now
        // Whoever has just turned it off does not want it on again.
        if (!Wunoo.context.getSystemService(PowerManager::class.java).isInteractive) return
        runCatching { awake?.acquire(STAYS) }
    }

    private fun sendHome(why: String) {
        val g = guest ?: return
        Wunoo.send(Msg.VisitEnd(g.id, why), g.peer)
        end(Wunoo.context)
    }

    /** Nobody can use this phone from elsewhere any more. */
    fun handsGone() = sendHome(say("{} can no longer be used from here", Wunoo.state.value.name))

    /** It went back, or on to another device. */
    fun onEnd(c: Context, peer: String, id: String) {
        if (guest?.let { it.id == id && it.peer == peer } == true) end(c)
    }

    fun lost(c: Context, peer: String) {
        if (guest?.peer == peer) end(c)
    }

    private fun end(c: Context) {
        guest = null
        runCatching { c.unregisterReceiver(off) }
        Hands.visit(false)
        runCatching { awake?.takeIf { it.isHeld }?.release() }
        awake = null
    }

    /** How long the display stays on after the last movement, and how often Android is told. */
    private const val STAYS = 120_000L
    private const val OFTEN = 5_000L
}
