package app.wunoo.device

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.accessibilityservice.GestureDescription.StrokeDescription
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Path
import android.graphics.Rect
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Process
import android.os.SystemClock
import android.util.Log
import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.ViewConfiguration
import android.view.WindowManager
import android.view.accessibility.AccessibilityEvent
import app.wunoo.Wunoo
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.roundToInt
import kotlin.math.sign
import uniffi.wunoo.Msg

/**
 * Does on this phone what is done on the device that sees its screen, if whoever holds it has
 * allowed that. Android lets no other app touch the screen than a service for accessibility. This
 * one is told nothing about what is on the screen or what is typed here.
 */
class Hands : AccessibilityService() {
    private val thread = HandlerThread("hands", Process.THREAD_PRIORITY_DISPLAY)
    private lateinit var handler: Handler

    override fun onCreate() {
        super.onCreate()
        thread.start()
        handler = Handler(thread.looper)
    }

    override fun onServiceConnected() {
        now = this
        Screens.tellHands()
        Abilities.tell()
    }

    override fun onUnbind(i: Intent?): Boolean {
        gone()
        return super.onUnbind(i)
    }

    override fun onDestroy() {
        gone()
        thread.quitSafely()
        super.onDestroy()
    }

    private fun gone() {
        if (now !== this) return
        Visits.handsGone()
        now = null
        Screens.tellHands()
        Abilities.tell()
    }

    override fun onAccessibilityEvent(e: AccessibilityEvent?) = Unit
    override fun onInterrupt() = Unit

    /** Turned, or unfolded. */
    override fun onConfigurationChanged(c: Configuration) {
        super.onConfigurationChanged(c)
        Visits.turned()
    }

    /** Who does something here now. */
    private var who: Visits.Guest? = null

    /** [guest]: it is the pointer of a computer, and not a finger on the picture of this screen. */
    private fun act(m: Msg, by: Visits.Guest, guest: Boolean) {
        // Each of them counts its own movements.
        if (who?.id != by.id) latest = null
        who = by
        val size by lazy { getSystemService(WindowManager::class.java).maximumWindowMetrics.bounds }
        // Whole pixels, so that a movement goes on exactly where it was.
        fun x(v: Float) = (v * size.width()).roundToInt().coerceIn(0, size.width() - 1)
        fun y(v: Float) = (v * size.height()).roundToInt().coerceIn(0, size.height() - 1)
        when (m) {
            is Msg.ScreenTouch -> touch(m.n, Place(x(m.x), y(m.y)), m.down, m.vx * size.width(), m.vy * size.height(), size)
            is Msg.ScreenMove -> move(m.n, Place(x(m.x), y(m.y)))
            is Msg.ScreenPull -> roll(Place(x(m.x), y(m.y)), m.dx * size.width(), m.dy * size.height(), size.height())
            is Msg.ScreenWheel -> {
                // As far as Android goes for a click of a wheel.
                val click = 64 * resources.displayMetrics.density
                roll(Place(x(m.x), y(m.y)), m.dx * click, m.dy * click, size.height())
            }
            is Msg.ScreenType -> type(m.text)
            is Msg.ScreenKey -> press(m.key.toInt(), m.with.toInt())
            else -> Unit
        }
        if (!guest) return
        Visits.use()
        when (m) {
            is Msg.ScreenTouch -> point(Place(x(m.x), y(m.y)), m.down)
            is Msg.ScreenMove -> point(Place(x(m.x), y(m.y)), held)
            // Whoever types there does not need the keyboard here, which hides half of everything.
            is Msg.ScreenType, is Msg.ScreenKey -> quiet(true)
            else -> Unit
        }
    }

    // The pointer of a computer

    @Volatile private var arrow: Arrow? = null
    /** Where it is, which may be known before there is an arrow. */
    @Volatile private var points: Place? = null
    private var quiet = false

    private fun visit(on: Boolean) {
        points = null
        handler.post {
            drop()
            quiet(false)
        }
        mainExecutor.execute {
            arrow?.hide()
            arrow = null
            if (on) Arrow(this).let {
                arrow = it
                it.show(points?.x ?: -1000, points?.y ?: -1000)
            }
        }
    }

    private fun point(at: Place, down: Boolean) {
        points = at
        arrow?.to(at.x, at.y, down)
    }

    private fun quiet(on: Boolean) {
        if (on == quiet) return
        quiet = on
        runCatching { softKeyboardController.showMode = if (on) SHOW_MODE_HIDDEN else SHOW_MODE_AUTO }
    }

    /** In millimetres. */
    private fun millimetres(): Pair<Float, Float> {
        val b = getSystemService(WindowManager::class.java).maximumWindowMetrics.bounds
        val m = resources.displayMetrics
        val usual = m.densityDpi.toFloat()
        // Some phones say anything there.
        fun mm(dots: Int, dpi: Float) = 25.4f * dots / if (dpi in usual * .6f..usual * 1.7f) dpi else usual
        return mm(b.width(), m.xdpi) to mm(b.height(), m.ydpi)
    }

    // The finger. Android takes a movement in pieces: each one begins where the last one ended,
    // and in between the finger stays down.

    private data class Place(val x: Int, val y: Int)
    private enum class Do { DOWN, MOVE, LIFT }

    /**
     * [time]: how long it takes, in milliseconds, after a [rest]. [must]: no later one can take
     * its place.
     */
    private class Step(val what: Do, val to: Place, val time: Long = 1, val must: Boolean = false, val rest: Long = 0)

    private val steps = ArrayDeque<Step>()
    /** What the finger did last, if it is down. */
    private var stroke: StrokeDescription? = null
    private var at = Place(0, 0)
    private var since = 0L
    /** Android is at work on a piece. */
    private var busy = false
    /** Of the latest place that was heard of. */
    private var latest: UInt? = null
    private var held = false
    /** Where it went down, and whether it is more than a tap. */
    private var begun = Place(0, 0)
    private var moved = false

    /** One that came later than it should no longer matters. */
    private fun isLate(n: UInt): Boolean {
        val late = latest?.let { (n - it).toInt() <= 0 } ?: false
        if (!late) latest = n
        return late
    }

    /** [vx], [vy]: how fast it was at the end, in pixels per second. */
    private fun touch(n: UInt, to: Place, down: Boolean, vx: Float, vy: Float, size: Rect) {
        isLate(n)
        endRoll(false)
        held = down
        if (down) {
            begun = to
            moved = false
            return add(Step(Do.DOWN, to))
        }
        notice(to)
        if (!moved) return add(Step(Do.LIFT, to))
        // On its way here the movement has got uneven. What Android thinks of the end of it is up
        // to the last piece: that one is as fast as the finger was.
        add(Step(Do.MOVE, to, QUICK, true))
        if (hypot(vx, vy) < ViewConfiguration.get(this).scaledMinimumFlingVelocity) return add(calm(to, STOPS))
        val by = Pair(vx * THROW / 1000, vy * THROW / 1000)
        // It ends where the display does.
        fun room(at: Int, by: Float, end: Int) = if (by > 0) (end - 1 - at) / by else if (by < 0) at / -by else 1f
        val part = minOf(1f, room(to.x, by.first, size.width()), room(to.y, by.second, size.height()))
        val end = Place((to.x + by.first * part).roundToInt(), (to.y + by.second * part).roundToInt())
        add(Step(Do.LIFT, end, (THROW * part).toLong().coerceAtLeast(1)))
    }

    /**
     * Lets go after a [rest]. A hand is never quite still: of a finger that is, Android only knows
     * how fast it was before, and what it held would fly on.
     */
    private fun calm(at: Place, rest: Long = 0) = Step(Do.LIFT, at.copy(x = if (at.x > 0) at.x - 1 else 1), TREMBLE, rest = rest)

    private fun notice(to: Place) {
        val slop = ViewConfiguration.get(this).scaledTouchSlop
        moved = moved || abs(to.x - begun.x) > slop || abs(to.y - begun.y) > slop
    }

    private fun move(n: UInt, to: Place) {
        if (isLate(n) || !held) return
        notice(to)
        add(Step(Do.MOVE, to, QUICK))
    }

    private fun drop() {
        endRoll(false)
        if (held) add(Step(Do.LIFT, at))
        held = false
        latest = null
    }

    private fun add(s: Step) {
        // Of places that wait only the last one counts.
        if (s.what == Do.MOVE && steps.lastOrNull()?.run { what == Do.MOVE && !must } == true) steps.removeAt(steps.lastIndex)
        steps += s
        next()
    }

    private fun next() {
        while (!busy) {
            val s = steps.removeFirstOrNull() ?: return
            val before = stroke.takeIf { s.what != Do.DOWN }
            // Whoever holds the phone has touched it, and that goes first.
            if (before == null && s.what != Do.DOWN) continue
            if (s.what == Do.MOVE && s.to == at) continue
            val from = if (before == null) s.to else at
            val path = Path().apply {
                moveTo(from.x.toFloat(), from.y.toFloat())
                if (s.to != from) lineTo(s.to.x.toFloat(), s.to.y.toFloat())
            }
            val stays = s.what != Do.LIFT
            val now = SystemClock.uptimeMillis()
            if (s.what == Do.DOWN) since = now
            // Some take what is shorter for a mistake.
            val time = if (stays) s.time else maxOf(s.time, since + TAP - now)
            runCatching {
                val piece = before?.continueStroke(path, s.rest, time, stays) ?: StrokeDescription(path, s.rest, time, stays)
                busy = dispatchGesture(GestureDescription.Builder().addStroke(piece).build(), done, handler)
                stroke = piece.takeIf { stays && busy }
                at = s.to
            }.onFailure {
                Log.w("wunoo", "cannot touch the screen", it)
                stroke = null
            }
        }
    }

    private val done = object : GestureResultCallback() {
        override fun onCompleted(g: GestureDescription?) {
            busy = false
            next()
        }

        override fun onCancelled(g: GestureDescription?) {
            busy = false
            stroke = null
            next()
        }
    }

    // A wheel, or a finger that only pulls. It is one more finger here, which holds what is there
    // until nothing more comes, so that it does not fly on.

    private var rolls: Place? = null

    private fun roll(from: Place, dx: Float, dy: Float, high: Int) {
        if (held) return
        handler.removeCallbacks(rest)
        val room = high / 10..high - high / 10
        val by = Place(dx.roundToInt(), dy.roundToInt())
        var on = rolls
        if (on == null || on.y + by.y !in room) {
            // Too close to the edge. A hand would also let go there, and take it again.
            endRoll(false)
            val begin = Place(from.x, from.y.coerceIn(room))
            add(Step(Do.DOWN, begin))
            // Up to here Android takes it for a finger that trembles.
            val slop = ViewConfiguration.get(this).scaledTouchSlop + 1
            on = if (abs(by.y) >= abs(by.x)) Place(begin.x, begin.y + slop * by.y.sign) else Place(begin.x + slop * by.x.sign, begin.y)
            add(Step(Do.MOVE, on, QUICK, true))
        }
        val to = Place((on.x + by.x).coerceIn(0, Int.MAX_VALUE), (on.y + by.y).coerceIn(0, high - 1))
        rolls = to
        add(Step(Do.MOVE, to, ROLL))
        handler.postDelayed(rest, 3 * ROLL)
    }

    private val rest = Runnable { endRoll(true) }

    private fun endRoll(calm: Boolean) {
        handler.removeCallbacks(rest)
        val on = rolls ?: return
        rolls = null
        add(if (calm) calm(on) else Step(Do.LIFT, on))
    }

    // Keys

    /** A key was pressed, and may still be on its way. */
    private var keyed = false

    private fun type(text: String) {
        if (Build.VERSION.SDK_INT < 33) return cannot("Typing there from here needs Android 13 or newer")
        val field = inputMethod?.currentInputConnection ?: return
        // Letters overtake keys on their way. Whatever answers from there has got the keys before.
        if (keyed) field.getCursorCapsMode(0)
        keyed = false
        field.commitText(text, 1, null)
    }

    private fun press(key: Int, with: Int) {
        val global = when (key) {
            0x1008_ff26, 0xff1b -> GLOBAL_ACTION_BACK
            0x1008_ff18 -> GLOBAL_ACTION_HOME
            0x1008_ff7f -> GLOBAL_ACTION_RECENTS
            else -> 0
        }
        if (global != 0) {
            performGlobalAction(global)
            return
        }
        if (Build.VERSION.SDK_INT < 33) return cannot("Typing there from here needs Android 13 or newer")
        val field = inputMethod?.currentInputConnection
        if (field == null) {
            // Moves through what can be chosen.
            when (key) {
                0xff52 -> GLOBAL_ACTION_DPAD_UP
                0xff54 -> GLOBAL_ACTION_DPAD_DOWN
                0xff51 -> GLOBAL_ACTION_DPAD_LEFT
                0xff53 -> GLOBAL_ACTION_DPAD_RIGHT
                0xff0d -> GLOBAL_ACTION_DPAD_CENTER
                else -> null
            }?.let(::performGlobalAction)
            return
        }
        val code = codes[key] ?: when (key) {
            in 'a'.code..'z'.code -> KeyEvent.KEYCODE_A + (key - 'a'.code)
            in '0'.code..'9'.code -> KeyEvent.KEYCODE_0 + (key - '0'.code)
            in 0xffbe..0xffc9 -> KeyEvent.KEYCODE_F1 + (key - 0xffbe)
            else -> return
        }
        var meta = 0
        if (with and 1 != 0) meta = meta or KeyEvent.META_SHIFT_ON or KeyEvent.META_SHIFT_LEFT_ON
        if (with and 2 != 0) meta = meta or KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON
        if (with and 4 != 0) meta = meta or KeyEvent.META_ALT_ON or KeyEvent.META_ALT_LEFT_ON
        val t = SystemClock.uptimeMillis()
        for (action in listOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP)) field.sendKeyEvent(
            KeyEvent(
                t, SystemClock.uptimeMillis(), action, code, 0, meta, KeyCharacterMap.VIRTUAL_KEYBOARD, 0,
                KeyEvent.FLAG_SOFT_KEYBOARD or KeyEvent.FLAG_KEEP_TOUCH_MODE, InputDevice.SOURCE_KEYBOARD,
            ),
        )
        keyed = true
    }

    /** Said once, or every letter would say it. */
    private fun cannot(why: String) {
        val r = who ?: return
        if (said == r.id) return
        said = r.id
        Wunoo.send(Msg.Problem(why), r.peer)
    }

    private var said: String? = null

    companion object {
        /** While Android has it running. */
        @Volatile private var now: Hands? = null
        val on get() = now != null

        fun off() {
            now?.disableSelf()
        }

        /** Whoever wants to go on needs the finger, face or code of its owner. */
        fun lock() = now?.performGlobalAction(GLOBAL_ACTION_LOCK_SCREEN) == true

        /** A piece that only follows, and one that goes as fast as a page should. */
        private const val QUICK = 4L
        private const val ROLL = 50L
        /** How long a finger stays down at least. */
        private const val TAP = 40L
        /** After so long Android takes a finger for one that has stopped. */
        private const val STOPS = 45L
        private const val TREMBLE = 24L
        /** Long enough to see how fast it is. */
        private const val THROW = 40L

        /** By their numbers in X11. */
        private val codes = mapOf(
            0xff08 to KeyEvent.KEYCODE_DEL,
            0xff09 to KeyEvent.KEYCODE_TAB,
            0xff0d to KeyEvent.KEYCODE_ENTER,
            0xffff to KeyEvent.KEYCODE_FORWARD_DEL,
            0xff52 to KeyEvent.KEYCODE_DPAD_UP,
            0xff54 to KeyEvent.KEYCODE_DPAD_DOWN,
            0xff51 to KeyEvent.KEYCODE_DPAD_LEFT,
            0xff53 to KeyEvent.KEYCODE_DPAD_RIGHT,
            0xff50 to KeyEvent.KEYCODE_MOVE_HOME,
            0xff57 to KeyEvent.KEYCODE_MOVE_END,
            0xff55 to KeyEvent.KEYCODE_PAGE_UP,
            0xff56 to KeyEvent.KEYCODE_PAGE_DOWN,
            0xff63 to KeyEvent.KEYCODE_INSERT,
        )

        /**
         * Whether [msg] is about using this phone. It only counts from whoever sees its screen, or
         * whose pointer is here.
         */
        fun take(peer: String, msg: Msg): Boolean {
            val id = when (msg) {
                is Msg.ScreenTouch -> msg.id
                is Msg.ScreenMove -> msg.id
                is Msg.ScreenPull -> msg.id
                is Msg.ScreenWheel -> msg.id
                is Msg.ScreenType -> msg.id
                is Msg.ScreenKey -> msg.id
                else -> return false
            }
            val h = now ?: return true
            val by = Visits.Guest(id, peer)
            val guest = Visits.guest == by
            if (guest || Screens.shown?.let { it.id == id && it.peer == peer } == true) h.handler.post {
                // It may say what makes no sense, such as a place that is no number.
                runCatching { h.act(msg, by, guest) }.onFailure { Log.w("wunoo", "cannot do what another device wants", it) }
            }
            return true
        }

        /** The pointer of a computer comes, or goes. */
        fun visit(on: Boolean) {
            now?.visit(on)
        }

        /** Of the display, in millimetres. */
        fun size() = now?.millimetres()

        /** Whoever held something with it no longer sees this phone. */
        fun letGo() {
            now?.run { handler.post(::drop) }
        }
    }
}
