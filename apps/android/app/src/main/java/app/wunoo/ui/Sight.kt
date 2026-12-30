package app.wunoo.ui

import android.view.SurfaceHolder
import android.view.SurfaceView
import androidx.compose.animation.core.AnimationState
import androidx.compose.animation.core.VectorConverter
import androidx.compose.animation.core.animateDecay
import androidx.compose.animation.splineBasedDecay
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculateCentroidSize
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.isSpecified
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerId
import androidx.compose.ui.input.pointer.PointerInputScope
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChangeIgnoreConsumed
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.input.pointer.util.addPointerInputChange
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.round
import androidx.compose.ui.unit.toIntSize
import androidx.compose.ui.viewinterop.AndroidView
import app.wunoo.device.Eyes
import kotlin.math.abs
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import uniffi.wunoo.Hand
import uniffi.wunoo.MouseButton

/**
 * The picture of another device. With a [hand], what is done on it is done there. [phone]: that
 * device is made for fingers, too. [two]: two fingers are two fingers there. Otherwise they bring
 * the picture closer here.
 *
 * [onTouch] is told when something was done there, and [onTap] of a tap that is meant for nothing
 * but this app.
 */
@Composable
fun Sight(size: Pair<Int, Int>, eyes: Eyes, label: String, hand: Hand?, phone: Boolean, two: Boolean, onTouch: () -> Unit, onTap: () -> Unit) {
    BoxWithConstraints(Modifier.fillMaxSize(), Alignment.Center) {
        val room = Size(constraints.maxWidth.toFloat(), constraints.maxHeight.toFloat())
        val scale = minOf(room.width / size.first, room.height / size.second)
        val look = remember(size, room) { Look(room, Size(size.first * scale, size.second * scale)) }
        AndroidView(
            { c ->
                SurfaceView(c).apply {
                    holder.addCallback(object : SurfaceHolder.Callback {
                        override fun surfaceCreated(h: SurfaceHolder) = eyes.on(h.surface)
                        override fun surfaceChanged(h: SurfaceHolder, f: Int, w: Int, i: Int) = Unit
                        override fun surfaceDestroyed(h: SurfaceHolder) = eyes.on(null)
                    })
                }
            },
            with(LocalDensity.current) { Modifier.size(look.size.width.toDp(), look.size.height.toDp()) }.semantics { contentDescription = label },
        ) {
            it.scaleX = look.zoom
            it.scaleY = look.zoom
            it.translationX = look.at.x
            it.translationY = look.at.y
        }
        Canvas(Modifier.fillMaxSize()) {
            val o = eyes.pointer ?: return@Canvas
            // As large as it is there, but never too small to be found.
            val by = maxOf(scale * look.zoom, .7.dp.toPx())
            val image = o.shape.image
            drawImage(
                image, dstOffset = (look.place(Offset(o.x, o.y)) - o.shape.tip * by).round(),
                dstSize = (Size(image.width.toFloat(), image.height.toFloat()) * by).toIntSize(),
                filterQuality = FilterQuality.Medium,
            )
        }
        val touched by rememberUpdatedState(onTouch)
        val tapped by rememberUpdatedState(onTap)
        if (hand == null) Box(
            Modifier.fillMaxSize()
                .pointerInput(look) { detectTransformGestures { middle, pan, by, _ -> look.change(middle, pan, by) } }
                .pointerInput(look) { detectTapGestures(onDoubleTap = look::closer, onTap = { tapped() }) },
        ) else {
            val scope = rememberCoroutineScope()
            val haptic = LocalHapticFeedback.current
            // It stays the same when this phone is turned.
            val last = remember { mutableStateOf<Offset?>(null) }
            val fingers = remember(look, hand, phone, two) {
                Fingers(look, hand, phone, two, last, scope, { haptic.performHapticFeedback(HapticFeedbackType.LongPress) }, { touched() }, { tapped() })
            }
            // The keyboard comes up over the picture. What was touched last stays in sight.
            val keys = WindowInsets.ime
            val density = LocalDensity.current
            LaunchedEffect(look, fingers) {
                val more = if (phone) 0f else with(density) { MORE_KEYS.toPx() }
                snapshotFlow { keys.getBottom(density) }.collect { look.cover(if (it > 0) it + more else 0f, fingers.last) }
            }
            Box(Modifier.fillMaxSize().pointerInput(fingers) { with(fingers) { follow() } })
        }
    }
}

/** How a picture lies on this display. [size]: as it just fits into the [room]. */
@Stable
private class Look(private val room: Size, val size: Size) {
    // A computer has more on it than fits a hand: two fingers bring it closer.
    var zoom by mutableFloatStateOf(1f)
        private set
    /** Its middle, seen from the middle of the display. */
    var at by mutableStateOf(Offset.Zero)
        private set
    /** So much of the display is covered at the bottom. */
    private var covered = 0f

    private fun inside(o: Offset, z: Float): Offset {
        val x = maxOf(0f, (size.width * z - room.width) / 2)
        val y = maxOf(0f, (size.height * z - room.height) / 2)
        return Offset(o.x.coerceIn(-x, x), o.y.coerceIn(-y - covered, y))
    }

    private val middle get() = Offset(room.width / 2, room.height / 2)

    /** Where that is on the display. [part]: in parts of the picture. */
    fun place(part: Offset) = middle + at + Offset((part.x - .5f) * size.width, (part.y - .5f) * size.height) * zoom

    /** What part of the picture is there. */
    fun part(place: Offset): Offset {
        val o = place - middle - at
        return Offset((o.x / (size.width * zoom) + .5f).coerceIn(0f, 1f), (o.y / (size.height * zoom) + .5f).coerceIn(0f, 1f))
    }

    /** Whether the picture is there, or so close to it that it is meant. */
    fun holds(place: Offset, near: Float): Boolean {
        val o = place - middle - at
        return abs(o.x) <= size.width * zoom / 2 + near && abs(o.y) <= size.height * zoom / 2 + near
    }

    /** What is between the fingers stays there. */
    fun change(between: Offset, pan: Offset, by: Float) {
        val z = (zoom * by).coerceIn(1f, 6f)
        val from = between - middle
        at = inside(from - (from - at) * (z / zoom) + pan, z)
        zoom = z
    }

    /** Two taps bring it closer there, or show all of it again. */
    fun closer(to: Offset) {
        val z = if (zoom > 1f) 1f else 2.5f
        val from = to - middle
        at = if (z == 1f) Offset.Zero else inside(from - from * z, z)
        zoom = z
    }

    /** So much is covered: all of it goes above that if there is room, or else [part] does. */
    fun cover(by: Float, part: Offset?) {
        covered = by
        val free = room.height - by
        if (size.height * zoom <= free) {
            at = at.copy(y = -by / 2)
        } else if (by > 0 && part != null) {
            val y = place(part).y
            if (y > free * .6f) at = at.copy(y = at.y - (y - free * .6f))
        }
        at = inside(at, zoom)
    }
}

/**
 * Does on the other device what fingers do on its picture.
 *
 * On a phone, a finger is a finger. On a computer, a tap is a click, and a finger that moves pulls
 * what is there. One that rests first has the right button, or drags if it moves then.
 */
private class Fingers(
    private val look: Look,
    private val hand: Hand,
    private val phone: Boolean,
    private val two: Boolean,
    /** What was touched last, in parts of the picture. */
    last: MutableState<Offset?>,
    private val scope: CoroutineScope,
    private val buzz: () -> Unit,
    private val touched: () -> Unit,
    /** Somebody tapped beside the picture. */
    private val beside: () -> Unit,
) {
    private enum class Does { NOTHING_YET, RESTS, HOLDS, PULLS, ZOOMS, BOTH }

    var last by last
        private set
    private var tapped = 0L
    private var flight: Job? = null

    private fun touch(at: Offset, down: Boolean, b: MouseButton = MouseButton.LEFT) = hand.touch(at.x, at.y, b, down)

    private fun click(at: Offset, time: Long, near: Float, b: MouseButton = MouseButton.LEFT) {
        // No finger hits the same place twice, but only then is it a double click.
        val again = last?.takeIf { !phone && b == MouseButton.LEFT && time - tapped < TWICE && (look.place(it) - look.place(at)).getDistance() < near }
        val to = again ?: at
        last = to
        tapped = time
        touch(to, true, b)
        touch(to, false, b)
    }

    /** So much of the display, in parts of the picture. */
    private fun part(by: Offset) = Offset(by.x / (look.size.width * look.zoom), by.y / (look.size.height * look.zoom))

    private fun pull(at: Offset, by: Offset) = part(by).let { hand.pull(at.x, at.y, it.x, it.y) }

    suspend fun PointerInputScope.follow() = awaitEachGesture {
        val first = awaitFirstDown()
        flight?.cancel()
        if (!look.holds(first.position, 12.dp.toPx())) {
            if (waitForUpOrCancellation() != null) beside()
            return@awaitEachGesture
        }
        touched()
        val from = look.part(first.position)
        val slop = viewConfiguration.touchSlop
        val speed = VelocityTracker().apply { addPointerInputChange(first) }
        var does = Does.NOTHING_YET
        // Which way it pulls: most mean only one.
        var ways = Offset(1f, 1f)
        var time = first.uptimeMillis
        // What two fingers did so far, until it is clear that they mean it.
        var (pan, zoom) = Offset.Zero to 1f
        var sure = false
        // Those that are two there.
        var pair = emptyList<PointerId>()
        try {
            while (true) {
                val rest = first.uptimeMillis + (if (phone) SOON else LONG) - time
                val e = when {
                    does != Does.NOTHING_YET -> awaitPointerEvent()
                    rest <= 0 -> null
                    else -> withTimeoutOrNull(rest) { awaitPointerEvent() }
                }
                if (e == null) {
                    // On a phone it is up to the phone what that means.
                    if (phone) touch(from, true) else buzz()
                    does = if (phone) Does.HOLDS else Does.RESTS
                    continue
                }
                time = e.changes.first().uptimeMillis
                val down = e.changes.filter { it.pressed }
                if (two && (down.size > 1 || does == Does.BOTH)) {
                    does = Does.BOTH
                    e.changes.forEach { it.consume() }
                    val now = down.take(2)
                    if (now.map { it.id } != pair) hand.bothUp()
                    pair = now.map { it.id }
                    if (now.size > 1) {
                        val (a, b) = now.map { look.part(it.position) }
                        hand.both(a.x, a.y, b.x, b.y)
                        last = (a + b) / 2f
                    }
                    if (down.isEmpty()) break
                    continue
                }
                if (down.size > 1 && does != Does.HOLDS) does = Does.ZOOMS
                if (does == Does.ZOOMS) {
                    e.changes.forEach { it.consume() }
                    if (down.isEmpty()) {
                        if (!sure && !phone && time - first.uptimeMillis < LONG) click(from, time, 0f, MouseButton.RIGHT)
                        break
                    }
                    val (p, z) = e.calculatePan() to e.calculateZoom()
                    if (sure) {
                        e.calculateCentroid().let { if (it.isSpecified) look.change(it, p, z) }
                    } else {
                        pan += p
                        zoom *= z
                        sure = pan.getDistance() > slop || abs(1 - zoom) * e.calculateCentroidSize(false) > slop
                    }
                    continue
                }
                val c = e.changes.firstOrNull { it.id == first.id } ?: break
                c.consume()
                speed.addPointerInputChange(c)
                val now = look.part(c.position)
                if (!c.pressed) {
                    val fast = speed.calculateVelocity().let { Offset(it.x, it.y) }
                    when (does) {
                        Does.NOTHING_YET -> click(from, time, 24.dp.toPx())
                        Does.RESTS -> click(from, time, 0f, MouseButton.RIGHT)
                        Does.HOLDS -> { part(fast).let { hand.fling(now.x, now.y, it.x, it.y) }; last = now }
                        Does.PULLS -> fly(from, Offset(fast.x * ways.x, fast.y * ways.y))
                        Does.ZOOMS, Does.BOTH -> Unit
                    }
                    does = Does.NOTHING_YET
                    break
                }
                val way = c.position - first.position
                when (does) {
                    Does.HOLDS -> hand.go(now.x, now.y)
                    Does.PULLS -> pull(from, c.positionChangeIgnoreConsumed().let { Offset(it.x * ways.x, it.y * ways.y) })
                    else -> if (way.getDistance() > slop) {
                        if (phone || does == Does.RESTS) {
                            touch(from, true)
                            hand.go(now.x, now.y)
                            does = Does.HOLDS
                        } else {
                            ways = if (abs(way.y) > 2 * abs(way.x)) Offset(0f, 1f) else if (abs(way.x) > 2 * abs(way.y)) Offset(1f, 0f) else ways
                            does = Does.PULLS
                        }
                    }
                }
            }
        } finally {
            // Whatever ends this, nothing stays held there.
            if (does == Does.HOLDS || does == Does.BOTH) hand.letGo()
        }
    }

    /** What was pulled goes on for a while, as everywhere on a phone. */
    private fun PointerInputScope.fly(at: Offset, v: Offset) {
        if (v.getDistance() < 80.dp.toPx()) return
        flight = scope.launch {
            var before = Offset.Zero
            AnimationState(Offset.VectorConverter, Offset.Zero, v).animateDecay(splineBasedDecay(this@fly)) {
                pull(at, value - before)
                before = value
            }
        }
    }

    private companion object {
        /** A second finger can still come, before the first one means anything on a phone. */
        const val SOON = 90L
        const val LONG = 400L
        /** Two clicks within this are a double click. */
        const val TWICE = 400L
    }
}
