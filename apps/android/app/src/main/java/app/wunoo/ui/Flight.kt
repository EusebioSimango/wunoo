package app.wunoo.ui

import android.view.HapticFeedbackConstants
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.lerp
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.toSize
import androidx.compose.ui.util.lerp
import app.wunoo.Crossing
import app.wunoo.Goods
import app.wunoo.R
import uniffi.wunoo.Player
import java.util.concurrent.ConcurrentHashMap
import kotlin.math.PI
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin

/**
 * What goes from one device to another is seen to go there: it leaves its card, flies to the
 * other one and lands beside the name of that device. What is to play there waits in that place
 * until it does, and then grows out of it.
 */
class Air {
    /** On its way. Devices have the names of [Air.name]. */
    class Flight(
        val from: String, val to: String, val start: Rect, val art: ImageBitmap?, val icon: Int,
        /** It is the cover, and is to play there. */
        val plays: Boolean,
        val title: String = "",
        /** What was on the other device when it left. */
        val before: Player? = null,
    ) {
        /** Nothing came of it, and it goes back to where it was. */
        var turns by mutableStateOf(false)
        /** It is there again. */
        var home by mutableStateOf(false)

        /** Where it is now. */
        @Volatile var place = start

        /** Whether that is what plays there now. Another device may call it something else. */
        fun begun(now: Player?) = now?.playing == true &&
            (now.title == title || before?.playing != true || before.id != now.id || before.title != now.title)
    }

    // As it is now, for each device that has a card.
    val covers = HashMap<String, Rect>()
    val arts = HashMap<String, ImageBitmap?>()
    val players = HashMap<String, Player?>()
    /** Of the icon. Also asked for by others than the page. */
    val homes = ConcurrentHashMap<String, Rect>()

    val aloft = mutableStateListOf<Flight>()
    /** Has arrived, and does not play yet. */
    val guests = mutableStateMapOf<String, Flight>()
    /** How many have arrived. */
    val landings = mutableStateMapOf<String, Int>()

    fun begin(c: Crossing) {
        val (from, to) = name(c.from) to name(c.to)
        if (c.what == null) {
            // It only comes back if it was seen to go.
            aloft.find { it.plays && it.from == to && it.to == from }?.let { it.turns = true }
                ?: guests[from]?.takeIf { it.from == to }?.let(::back)
            return
        }
        val plays = c.what == Goods.Plays
        // Two devices may both say so. And nothing goes where nobody sees it arrive.
        if (homes[to] == null || aloft.any { it.from == from && it.to == to } || (plays && guests[to]?.from == from)) return
        val icon = when (c.what) {
            Goods.Plays -> R.drawable.ic_play
            Goods.Files -> R.drawable.ic_file
            Goods.Page -> R.drawable.ic_show
            Goods.Text -> R.drawable.ic_message
        }
        // What does not play stands back a little.
        val size = if (players[from]?.playing == false) BACK else 1f
        val start = (if (plays) covers[from] else null)?.let { Rect(it.center - Offset(it.width, it.height) * (size / 2), it.size * size) }
            ?: homes[from] ?: return
        aloft += Flight(from, to, start, if (plays) arts[from] else null, icon, plays, c.title, players[to])
    }

    private fun back(f: Flight) {
        guests.remove(f.to)
        val start = homes[f.to] ?: return
        if (homes[f.from] != null) aloft += Flight(f.to, f.from, start, f.art, f.icon, false)
    }

    fun land(f: Flight) {
        aloft -= f
        landings[f.to] = (landings[f.to] ?: 0) + 1
        if (f.plays) guests[f.to] = f
    }

    /** Where that is which comes here from another device, if it can be seen: what opens for it can open out of there. */
    fun coming(from: String) = aloft.find { it.plays && it.from == from && it.to.isEmpty() }?.place ?: homes[""].takeIf { guests[""]?.from == from }

    /** The card of that device is no longer there. */
    fun forget(device: String) {
        for (m in listOf(covers, arts, homes, players)) m.remove(device)
    }

    companion object {
        /** The size of a cover that does not play, compared to one that does. */
        const val BACK = .94f

        /** Of a device, or of this phone. */
        fun name(id: String?) = id.orEmpty()
    }
}

val LocalAir = staticCompositionLocalOf { Air() }

/** Where it is on the page, also if it is moved or cut off. */
fun LayoutCoordinates.place() = Rect(positionInRoot(), size.toSize())

/** The corners of covers, unless they are small. */
val ROUND = 20.dp
private const val ALOFT = 520
private val Swing = CubicBezierEasing(.45f, 0f, .15f, 1f)

/** Everything that is in the air, over all the rest. */
@Composable
fun Flights(air: Air) {
    for (f in air.aloft) key(f) { Flying(air, f) }
}

@Composable
private fun Flying(air: Air, f: Air.Flight) {
    val t = remember { Animatable(0f) }
    val view = LocalView.current
    LaunchedEffect(f.turns) {
        if (!f.turns) {
            t.animateTo(1f, tween(ALOFT, easing = Swing))
            air.land(f)
            view.performHapticFeedback(HapticFeedbackConstants.CONFIRM)
            return@LaunchedEffect
        }
        view.performHapticFeedback(HapticFeedbackConstants.REJECT)
        t.animateTo(0f, tween(ALOFT * 3 / 4, easing = Swing))
        // What was left behind is seen again before this is gone.
        f.home = true
        repeat(2) { withFrameNanos { } }
        air.aloft -= f
    }
    val p = palette
    val icon = painterResource(f.icon)
    val paint = remember { android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG) }
    val edge = remember { Path() }
    // The colour of the device it is going to.
    val (fill, ink) = if (f.to.isEmpty()) p.here to p.onHere else p.there to p.onThere
    Canvas(Modifier.fillMaxSize()) {
        val a = t.value
        val end = air.homes[f.to] ?: f.start
        // Up from one card and down onto the other, which also makes it a little larger.
        val high = sin(a * PI).toFloat()
        val w = lerp(f.start.width, end.width, a) * (1 + .12f * high)
        val h = lerp(f.start.height, end.height, a) * (1 + .12f * high)
        // It swings out to where there is more room.
        val side = if ((f.start.center.x + end.center.x) / 2 < size.width / 2) 1 else -1
        val c = lerp(f.start.center, end.center, a) + Offset(side * 56.dp.toPx() * high, 0f)
        val at = Rect(Offset(c.x - w / 2, c.y - h / 2), Size(w, h))
        f.place = at
        val round = min(min(w, h) / 5, ROUND.toPx())
        paint.color = fill.toArgb()
        paint.setShadowLayer(18.dp.toPx() * high, 0f, 8.dp.toPx() * high, 0x59000000)
        drawIntoCanvas { it.nativeCanvas.drawRoundRect(at.left, at.top, at.right, at.bottom, round, round, paint) }
        if (f.art != null) {
            edge.rewind()
            edge.addRoundRect(RoundRect(at, CornerRadius(round)))
            // The middle of it, as much as fits.
            val k = max(w / f.art.width, h / f.art.height)
            clipPath(edge) {
                withTransform({
                    translate(c.x - f.art.width * k / 2, c.y - f.art.height * k / 2)
                    scale(k, k, Offset.Zero)
                }) { drawImage(f.art) }
            }
        } else {
            val side = min(w, h) * .6f
            translate(c.x - side / 2, c.y - side / 2) {
                with(icon) { draw(Size(side, side), colorFilter = ColorFilter.tint(ink)) }
            }
        }
    }
}
