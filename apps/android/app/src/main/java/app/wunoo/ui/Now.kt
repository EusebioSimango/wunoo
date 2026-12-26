package app.wunoo.ui

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import kotlin.math.roundToInt
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import app.wunoo.Files
import app.wunoo.Parcel
import app.wunoo.R
import app.wunoo.ScreenService
import app.wunoo.Wunoo
import app.wunoo.WunooState
import app.wunoo.device.Hands
import app.wunoo.device.Media
import app.wunoo.device.Screens
import app.wunoo.isOnline
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.wunoo.DeviceKind
import uniffi.wunoo.MediaAction
import uniffi.wunoo.Peer
import uniffi.wunoo.Player
import uniffi.wunoo.tintOfCover

/**
 * Every device, this one at the bottom where the thumb is. Things move across the
 * seams between them.
 */
@Composable
fun NowScreen(s: WunooState, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    var filesFor by rememberSaveable { mutableStateOf<String?>(null) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) {
        Files.send(context, it, filesFor)
    }
    val others = s.paired
    val tints = tintsOf(s)
    val several = others.size > 1
    val plays = others.filter { d -> d.isOnline && !s.there[d.id]?.players.isNullOrEmpty() }
    val busy = plays.size + if (s.here.isEmpty()) 0 else 1
    // Nothing else plays: it gets all the controls.
    val alone = busy <= 1

    @Composable
    fun Other(d: Peer, fills: Boolean, big: Boolean) {
        val remote = s.there[d.id]
        Slab(
            on = d.id,
            kind = d.kind,
            device = d.name,
            status = d.status(),
            online = d.isOnline,
            player = remote?.players?.let { all -> all.find { it.playing } ?: all.firstOrNull() },
            readAt = remote?.at ?: 0,
            empty = when {
                several -> null
                d.isOnline -> "Nothing playing there" to "Start a video there and pick it up here."
                else -> "Waiting for ${d.name}" to "It connects by itself when both devices are on the same network."
            },
            moveLabel = "Continue here",
            canMove = d.isOnline,
            volume = s.volumes[d.id],
            compact = several && !(fills && alone),
            fills = fills,
            big = big,
            tinted = s.coverColors,
            to = tints.here,
            onFiles = {
                filesFor = d.id
                pick.launch(arrayOf("*/*"))
            },
            onScreen = if (d.isOnline) ({ Screens.see(context, d.id) }) else null,
            onCamera = if (d.camera) ({ Screens.see(context, d.id, camera = true) }) else null,
            onPass = if (s.online.size > 1) ({ p -> Wunoo.offer(Parcel.Playing(p, d.id)) }) else null,
        ) { Wunoo.continueHere(d.id, it.id) }
    }

    @Composable
    fun Here(fills: Boolean, big: Boolean) = Slab(
        on = null,
        kind = null,
        device = "This phone",
        status = s.shownTo?.let { "${Wunoo.nameOf(it)} sees ${if (Hands.on) "and can use " else ""}this screen" }.orEmpty(),
        online = true,
        player = s.here.firstOrNull(),
        readAt = Media.clock(),
        empty = "Nothing playing here" to
            "Whatever you play on this phone can move to ${if (several) "any of your devices" else others[0].name}. " +
            "You can also share a link or a file to Wunoo from any app.",
        moveLabel = if (s.online.size > 1) "Continue on…" else "Continue on ${(s.online.firstOrNull() ?: others[0]).name}",
        canMove = s.online.isNotEmpty() && s.moving == null,
        compact = several && !(fills && alone),
        moving = s.moving != null,
        fills = fills,
        big = big,
        tinted = s.coverColors,
        to = tints.there.takeIf { s.online.size == 1 },
        shown = s.shownTo != null,
        onScreen = if (s.online.isEmpty() && s.shownTo == null) null else ({
            if (s.shownTo != null) ScreenService.stop(context) else Wunoo.offer(Parcel.Screen)
        }),
    ) { Wunoo.continueThere(it.id) }

    // Room goes to what plays. With nothing on it, this phone needs but a line.
    val hereFills = busy == 0 || s.here.isNotEmpty()
    BoxWithConstraints(modifier.fillMaxSize().padding(horizontal = 12.dp)) {
        val big = busy == 1 && maxHeight >= (560 + 82 * others.size).dp * LocalDensity.current.fontScale
        // At the bottom, where the thumb is, unless the screen is too low to give up a line.
        val stays = maxHeight >= 420.dp
        Column(Modifier.fillMaxSize(), Arrangement.spacedBy(6.dp)) {
            // Everything is as tall as what is in it, never more. What does not fit scrolls.
            Column(
                Modifier.weight(1f, fill = false).clip(RoundedCornerShape(28.dp)).verticalScroll(rememberScrollState()),
                Arrangement.spacedBy(6.dp),
            ) {
                for (d in others) key(d.id) { Other(d, d in plays || (busy == 0 && !several), big) }
                if (hereFills) Here(true, big) else if (!stays) Here(false, false)
            }
            if (!hereFills && stays) Here(false, false)
        }
    }
}

/** One device: what it plays, and the button that moves it. [on] is null for this phone. */
@Composable
private fun Slab(
    on: String?,
    kind: DeviceKind?,
    device: String,
    status: String,
    online: Boolean,
    player: Player?,
    readAt: Long,
    empty: Pair<String, String>?,
    moveLabel: String,
    canMove: Boolean,
    compact: Boolean,
    /** With all it has to say; otherwise, when nothing plays, it is a line. */
    fills: Boolean,
    /** The only one that plays, with room for a picture. */
    big: Boolean,
    tinted: Boolean,
    /** The colour of what plays where the button leads, if that is wanted. */
    to: Color?,
    moving: Boolean = false,
    /** How loud it is there, if it says. */
    volume: Int? = null,
    onFiles: (() -> Unit)? = null,
    /** Whether another device sees this screen. */
    shown: Boolean = false,
    /** To see the screen there, or show the one here. */
    onScreen: (() -> Unit)? = null,
    /** To see through the camera there, if it has one. */
    onCamera: (() -> Unit)? = null,
    onPass: ((Player) -> Unit)? = null,
    onMove: (Player) -> Unit,
) {
    val p = palette
    val there = on != null
    // Colour means it is there. Out of reach, it has none.
    val cover = held(player?.art, player != null && online)
    val art = rememberArt(cover)
    // Unless the user would rather have the colour of the cover.
    val tint = remember(art, tinted) { if (tinted && online) tintOf(cover) else null }
    val ink = if (tint != null) Color.White else if (!there) p.onHere else if (online) p.onThere else p.ink
    val fill by animateColorAsState(tint ?: if (!there) p.here else if (online) p.there else p.surface, tween(300))
    val end by animateColorAsState(tint?.let { lerp(it, Color.Black, .48f) } ?: fill, tween(300))
    val flight = remember { Animatable(0f) }
    // What begins to play comes from where the other device is. Not what was there already.
    val plays = player != null
    val played = remember { booleanArrayOf(plays) }
    // Decided at once, or it would be seen in its place before it moves.
    val arrival = remember(plays) { Animatable(if (plays && !played[0]) 1f else 0f).also { played[0] = plays } }
    LaunchedEffect(arrival) { arrival.animateTo(0f, tween(360)) }
    val scope = rememberCoroutineScope()
    // One wants to see something there, and is asked what.
    var looks by remember { mutableStateOf(false) }
    val fly = Modifier.graphicsLayer {
        // It leaves towards the other device, which is where it is going.
        // Arriving, the cover and the title keep together.
        translationY = (flight.value * 2f * size.height + arrival.value * 56.dp.toPx()) * (if (there) 1f else -1f)
        alpha = (1f - flight.value * .7f) * (1f - arrival.value)
    }
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(if (compact) 24.dp else 28.dp)).background(Brush.verticalGradient(listOf(fill, end)))
            // The card makes room for what is in it.
            .animateContentSize(tween(280))
            .padding(20.dp, if (compact) 10.dp else 14.dp, 20.dp, if (!fills && player == null) (if (compact) 10.dp else 14.dp) else if (compact) 14.dp else 20.dp),
    ) {
        Row(Modifier.heightIn(min = 48.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Icon(painterResource(kind?.let(::kindIcon) ?: R.drawable.ic_phone), null, Modifier.size(24.dp), ink)
            Column(Modifier.weight(1f)) {
                Txt(device, style = Type.title, color = ink, lines = 1)
                val word = if (fills || !online) status else status.ifEmpty { "Nothing playing" }
                if (word.isNotEmpty()) Txt(word, style = Type.small, color = ink, lines = 1)
            }
            // The edge of the buttons reaches to the edge of the card.
            Row(Modifier.offset(x = 8.dp)) {
                if (onScreen != null) Round(
                    if (there) R.drawable.ic_see else if (shown) R.drawable.ic_close else R.drawable.ic_show,
                    if (onCamera != null) "See the screen or the camera of $device" else if (there) "See the screen of $device"
                    else if (shown) "Stop showing this screen" else "Show this screen on another device",
                    ink, onClick = { if (onCamera != null) looks = !looks else onScreen() },
                )
                if (onFiles != null) Round(R.drawable.ic_up, "Send files to $device", ink, onClick = onFiles)
            }
        }
        if (looks && onScreen != null && onCamera != null) Row(Modifier.padding(vertical = 8.dp), Arrangement.spacedBy(8.dp)) {
            for ((word, icon, see) in listOf(
                Triple("Its screen", R.drawable.ic_see, onScreen), Triple("Its camera", R.drawable.ic_camera, onCamera),
            )) Pill(word, Modifier.weight(1f), ink.copy(alpha = .12f), ink, icon) {
                looks = false
                see()
            }
        }
        if (player == null || !online) {
            if (empty == null || !fills) return@Column
            Spacer(Modifier.height(8.dp))
            Txt(empty.first, style = Type.title, color = ink)
            Spacer(Modifier.height(4.dp))
            Txt(empty.second, color = ink)
            return@Column
        }
        // Not a local function: Compose takes references to one for equal, whatever player they
        // hold, and would go on telling the last player what is meant for this one.
        val act: (MediaAction) -> Unit = { Wunoo.control(on, player.id, it) }
        // Videos have wide pictures, and the sides of those matter.
        val wide = art != null && art.width > art.height * 1.3f
        val credit = listOf(player.artist, player.app).filter { it.isNotEmpty() }.joinToString()
        Spacer(Modifier.height(6.dp))
        if (big) {
            Art(art, ink, fly.fillMaxWidth(if (wide) 1f else .6f).aspectRatio(if (wide) 16 / 9f else 1f), 20.dp)
            Spacer(Modifier.height(14.dp))
            Txt(player.title, fly, Type.title, ink, 2)
            Txt(credit, fly, Type.small, ink, 1)
        } else Row(fly, Arrangement.spacedBy(14.dp), Alignment.CenterVertically) {
            val side = if (compact) 56.dp else 76.dp
            Art(art, ink, Modifier.size(if (wide && !compact) side * 16 / 9 else side, side), side / 5)
            Column(Modifier.weight(1f)) {
                Txt(player.title, style = if (compact) Type.strong else Type.title, color = ink, lines = if (compact) 1 else 2)
                Txt(credit, style = Type.small, color = ink, lines = 1)
            }
            if (compact) PlayPause(player, ink, fill, large = false) { act(MediaAction.PlayPause) }
        }
        Spacer(Modifier.height(if (compact) 8.dp else 12.dp))
        if (compact) {
            if (on != null && volume != null) Volume(on, device, volume, ink, Modifier.fillMaxWidth().height(40.dp))
        } else {
            // Where a finger put it, until the player has followed.
            val held = remember(player.id, player.title) { mutableStateOf<Long?>(null) }
            val running = position(player, if (there) readAt else null)
            val position = held.value ?: running
            Timeline(player, position, held, ink, act)
            Transport(player, position, held, ink, fill, on, device, volume, act)
        }
        Spacer(Modifier.height(if (compact) 8.dp else 12.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (onPass != null) Pill("Send to…", fill = ink.copy(alpha = .12f), ink = ink) { onPass(player) }
            Pill(
                if (moving) "Moving it over" else moveLabel,
                Modifier.weight(1f),
                // Painted in the colour of where it goes.
                fill = to ?: if (!there) p.there else if (tint != null) Bright else p.here,
                ink = if (to != null) Color.White else if (there) p.onHere else p.onThere,
                enabled = canMove,
            ) {
                onMove(player)
                // Not when it asks where to first: nothing has left yet.
                if (Wunoo.state.value.sending == null) scope.launch {
                    flight.animateTo(1f, tween(320))
                    flight.snapTo(0f)
                }
            }
        }
    }
}

/** The blue of this phone on a card with the colour of a cover, which is dark. */
private val Bright = Color(0xFF4A64F0)

private val tints = LruCache<Int, Color>(50)

/** The colour of the cover, if there is one. */
private fun tintOf(art: ByteArray?): Color? {
    art ?: return null
    val key = art.contentHashCode()
    tints[key]?.let { return it }
    val b = BitmapFactory.decodeByteArray(art, 0, art.size) ?: return null
    val px = IntArray(32 * 32).also { Bitmap.createScaledBitmap(b, 32, 32, true).getPixels(it, 0, 32, 0, 0, 32, 32) }
    val rgb = ByteArray(px.size * 3) { (px[it / 3] shr (16 - it % 3 * 8)).toByte() }
    return tintOfCover(rgb)?.let { Color(0xFF000000 or it.toLong()) }?.also { tints.put(key, it) }
}

/** What the covers lend to this phone and to what is elsewhere, when the user wants that. */
data class Tints(val here: Color?, val there: Color?)

@Composable
fun tintsOf(s: WunooState): Tints {
    if (!s.coverColors) return Tints(null, null)
    val here = s.here.firstOrNull()
    val all = s.online.mapNotNull { d -> s.there[d.id]?.players?.let { p -> p.find { it.playing } ?: p.firstOrNull() } }
    val there = all.find { it.playing && it.art != null } ?: all.find { it.art != null }
    val a = held(here?.art, here != null)
    val b = held(there?.art, all.isNotEmpty())
    return remember(a?.contentHashCode(), b?.contentHashCode()) { Tints(tintOf(a), tintOf(b)) }
}

/** Behind everything: a little of both, from the other devices at the top to this one below. */
@Composable
fun Ambient(t: Tints, content: @Composable BoxScope.() -> Unit) {
    val p = palette
    val dark = p.ground.luminance() < .5f
    fun with(c: Color?) = if (c == null) p.ground else lerp(c, p.ground, if (dark) .66f else .78f)
    val top by animateColorAsState(with(t.there), tween(400))
    val end by animateColorAsState(with(t.here), tween(400))
    // What is written on it stands out more in return.
    val on = if (t.here == null && t.there == null) p else p.copy(muted = if (dark) Color(0xFFC3C8E2) else Color(0xFF41465F))
    CompositionLocalProvider(LocalPalette provides on) {
        Box(Modifier.fillMaxSize().background(Brush.verticalGradient(listOf(top, end))), content = content)
    }
}

/**
 * The cover of something new takes a moment. Until then the last one stays, so that they can
 * follow each other.
 */
@Composable
private fun held(art: ByteArray?, playing: Boolean): ByteArray? {
    var last by remember { mutableStateOf(art) }
    LaunchedEffect(art?.contentHashCode(), playing) {
        if (art == null && playing) delay(1200)
        last = art
    }
    return if (playing) art ?: last else null
}

@Composable
private fun rememberArt(art: ByteArray?) = remember(art?.contentHashCode()) {
    art?.let { BitmapFactory.decodeByteArray(it, 0, it.size)?.asImageBitmap() }
}

@Composable
private fun Art(image: ImageBitmap?, ink: Color, modifier: Modifier, corner: Dp) {
    Box(modifier.clip(RoundedCornerShape(corner)).background(ink.copy(alpha = .14f)), Alignment.Center) {
        Crossfade(image, animationSpec = tween(340), label = "cover") {
            Box(Modifier.fillMaxSize(), Alignment.Center) {
                if (it != null) Image(it, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
                else Icon(painterResource(R.drawable.ic_play), null, Modifier.size(28.dp), ink)
            }
        }
    }
}

/** Where the player is by now. [readAt] is when it said so, if it is on another device. */
@Composable
private fun position(player: Player, readAt: Long?): Long {
    val total = player.durationMs?.toLong() ?: Long.MAX_VALUE
    var position by remember { mutableLongStateOf(0) }
    LaunchedEffect(player.id, player.title, player.playing, player.positionMs, readAt) {
        while (true) {
            val base = player.positionMs?.toLong() ?: 0
            position = when {
                !player.playing -> base
                readAt != null -> base + Media.clock() - readAt
                else -> Media.now(player).positionMs?.toLong() ?: 0
            }.coerceIn(0, total)
            if (!player.playing) break
            delay(500)
        }
    }
    return position
}

@Composable
private fun Timeline(player: Player, position: Long, hold: MutableState<Long?>, ink: Color, act: (MediaAction) -> Unit) {
    var held by hold
    var dragging by remember { mutableStateOf(false) }
    LaunchedEffect(held, dragging) {
        if (held != null && !dragging) {
            delay(900)
            held = null
        }
    }
    val total = player.durationMs?.toLong() ?: return
    fun seek(to: Long) {
        held = to
        act(MediaAction.Seek(to.toULong()))
    }
    val go by rememberUpdatedState<(Long) -> Unit> { seek(it) }
    Column {
        Box(
            Modifier.fillMaxWidth().height(28.dp)
                .pointerInput(player.id, total, player.canSeek) {
                    if (player.canSeek) detectTapGestures { go((it.x / size.width * total).toLong().coerceIn(0, total)) }
                }
                .pointerInput(player.id, total, player.canSeek) {
                    fun at(x: Float) = (x / size.width * total).toLong().coerceIn(0, total)
                    if (player.canSeek) detectHorizontalDragGestures(
                        onDragStart = { dragging = true; held = at(it.x) },
                        onDragEnd = { held?.let { go(it) }; dragging = false },
                        onDragCancel = { held = null; dragging = false },
                    ) { c, _ -> held = at(c.position.x) }
                },
            Alignment.CenterStart,
        ) {
            val part = position.toFloat() / total.coerceAtLeast(1)
            Box(Modifier.fillMaxWidth().height(if (dragging) 8.dp else 4.dp).clip(CircleShape).background(ink.copy(alpha = .22f))) {
                Box(Modifier.fillMaxWidth(part).fillMaxHeight().background(ink))
            }
        }
        Row {
            Txt(time(position), Modifier.weight(1f), Type.small, ink)
            Txt(time(total), style = Type.small, color = ink)
        }
    }
}

@Composable
private fun PlayPause(player: Player, ink: Color, fill: Color, large: Boolean, onClick: () -> Unit) = Round(
    if (player.playing) R.drawable.ic_pause else R.drawable.ic_play, if (player.playing) "Pause" else "Play",
    fill, large = large, solid = ink, onClick = onClick,
)

@Composable
private fun Transport(
    player: Player, position: Long, held: MutableState<Long?>, ink: Color, fill: Color,
    on: String?, device: String, volume: Int?, act: (MediaAction) -> Unit,
) {
    val loud = on != null && volume != null
    // A single video has no next one, but there is always something to hear again.
    val skips = !player.canPrevious && !player.canNext && player.canSeek
    fun skip(by: Long) {
        val to = (position + by).coerceIn(0, player.durationMs?.toLong() ?: Long.MAX_VALUE)
        held.value = to
        act(MediaAction.Seek(to.toULong()))
    }
    Row(
        Modifier.fillMaxWidth().padding(top = 6.dp),
        Arrangement.spacedBy(if (loud) 4.dp else 16.dp, Alignment.CenterHorizontally), Alignment.CenterVertically,
    ) {
        if (skips) Round(R.drawable.ic_back10, "Back 10 seconds", ink) { skip(-10_000) }
        else Round(R.drawable.ic_previous, "Previous", ink, enabled = player.canPrevious) { act(MediaAction.Previous) }
        PlayPause(player, ink, fill, large = true) { act(MediaAction.PlayPause) }
        if (skips) Round(R.drawable.ic_ahead10, "Ahead 10 seconds", ink) { skip(10_000) }
        else Round(R.drawable.ic_next, "Next", ink, enabled = player.canNext) { act(MediaAction.Next) }
        if (loud) Volume(on!!, device, volume!!, ink, Modifier.weight(1f).padding(start = 8.dp).height(48.dp))
    }
}

/**
 * How loud another device is: a bar one fills, so that nobody takes it for the time.
 * Android gives the volume keys to other devices only sometimes, so this is always here.
 */
@Composable
private fun Volume(on: String, device: String, percent: Int, ink: Color, modifier: Modifier) {
    // What the finger says, until the device agrees.
    var held by remember { mutableStateOf<Float?>(null) }
    val now by rememberUpdatedState(percent)
    LaunchedEffect(percent, held) {
        if (held != null) {
            delay(1500)
            held = null
        }
    }
    fun set(f: Float) {
        val to = (f.coerceIn(0f, 1f) * 100).roundToInt()
        if (to != held?.let { (it * 100).roundToInt() } ?: now) Wunoo.setVolume(on, to)
        held = f.coerceIn(0f, 1f)
    }
    val shown = held ?: (percent / 100f)
    Box(
        modifier.clip(CircleShape).background(ink.copy(alpha = .12f))
            .semantics {
                contentDescription = "Volume of $device"
                progressBarRangeInfo = ProgressBarRangeInfo(shown, 0f..1f)
                setProgress { set(it); true }
            }
            .pointerInput(on) { detectTapGestures { set(it.x / size.width) } }
            .pointerInput(on) { detectHorizontalDragGestures { c, _ -> set(c.position.x / size.width) } },
        Alignment.CenterStart,
    ) {
        Box(Modifier.fillMaxWidth(shown).fillMaxHeight().background(ink.copy(alpha = .24f)))
        Icon(painterResource(R.drawable.ic_volume), null, Modifier.padding(start = 14.dp).size(22.dp), ink)
        if (held != null) Txt("${(shown * 100).roundToInt()}%", Modifier.align(Alignment.CenterEnd).padding(end = 16.dp), Type.small, ink, 1)
    }
}

fun time(ms: Long): String {
    val s = ms / 1000
    return if (s >= 3600) "%d:%02d:%02d".format(s / 3600, s / 60 % 60, s % 60) else "%d:%02d".format(s / 60, s % 60)
}
