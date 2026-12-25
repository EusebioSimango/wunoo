package app.wunoo.ui

import android.graphics.BitmapFactory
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
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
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
import androidx.compose.ui.graphics.Color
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
import app.wunoo.Wunoo
import app.wunoo.WunooState
import app.wunoo.device.Media
import app.wunoo.isOnline
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.wunoo.DeviceKind
import uniffi.wunoo.MediaAction
import uniffi.wunoo.Peer
import uniffi.wunoo.Player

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
    val several = others.size > 1

    @Composable
    fun Other(d: Peer, m: Modifier, fills: Boolean) {
        val remote = s.there[d.id]
        Slab(
            on = d.id,
            kind = d.kind,
            device = d.name,
            status = d.status().ifEmpty { if (several) "" else "Connected" },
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
            compact = several,
            fills = fills,
            modifier = m,
            onFiles = {
                filesFor = d.id
                pick.launch(arrayOf("*/*"))
            },
            onPass = if (s.online.size > 1) ({ p -> Wunoo.offer(Parcel.Playing(p, d.id)) }) else null,
        ) { Wunoo.continueHere(d.id, it.id) }
    }

    @Composable
    fun Here(m: Modifier, fills: Boolean) = Slab(
        on = null,
        kind = null,
        device = "This phone",
        status = "",
        online = true,
        player = s.here.firstOrNull(),
        readAt = Media.clock(),
        empty = "Nothing playing here" to
            "Whatever you play on this phone can move to ${if (several) "any of your devices" else others[0].name}. " +
            "You can also share a link or a file to Wunoo from any app.",
        moveLabel = if (s.online.size > 1) "Continue on…" else "Continue on ${(s.online.firstOrNull() ?: others[0]).name}",
        canMove = s.online.isNotEmpty() && s.moving == null,
        compact = several,
        moving = s.moving != null,
        fills = fills,
        modifier = m,
    ) { Wunoo.continueThere(it.id) }

    BoxWithConstraints(modifier.fillMaxSize().padding(horizontal = 12.dp)) {
        val text = LocalDensity.current.fontScale
        val room = maxHeight
        val plays = others.filter { d -> d.isOnline && !s.there[d.id]?.players.isNullOrEmpty() }
        val rest = ((212 + 38).dp * plays.size + 88.dp * (others.size - plays.size)) * text
        val idle = s.here.isEmpty()
        Column(Modifier.fillMaxSize(), Arrangement.spacedBy(6.dp)) {
            // With nothing on it, this phone gives its room to the others first.
            val small = several && idle && rest + 212.dp * text > room
            if (!several || rest + (if (small) 116.dp else 212.dp) * text <= room) {
                for (d in others) key(d.id) {
                    val fills = !several || d in plays
                    Other(d, if (fills) Modifier.weight(1f) else Modifier, fills)
                }
                Here(if (small) Modifier else Modifier.weight(1f), !small)
            } else {
                // This phone stays put; the rest scrolls.
                Column(
                    Modifier.weight(1f).clip(RoundedCornerShape(28.dp)).verticalScroll(rememberScrollState()),
                    Arrangement.spacedBy(6.dp),
                ) { for (d in others) key(d.id) { Other(d, Modifier, false) } }
                Here(Modifier, false)
            }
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
    /** Given more height than it needs; otherwise it is only as tall as its content. */
    fills: Boolean,
    modifier: Modifier,
    moving: Boolean = false,
    /** How loud it is there, if it says. */
    volume: Int? = null,
    onFiles: (() -> Unit)? = null,
    onPass: ((Player) -> Unit)? = null,
    onMove: (Player) -> Unit,
) {
    val p = palette
    val there = on != null
    // Colour means it is there. Out of reach, it has none.
    val ink = if (!there) p.onHere else if (online) p.onThere else p.ink
    val fill = if (!there) p.here else if (online) p.there else p.surface
    val flight = remember { Animatable(0f) }
    val scope = rememberCoroutineScope()
    val fly = Modifier.graphicsLayer {
        // It leaves towards the other device, which is where it is going.
        translationY = flight.value * size.height * (if (there) 2f else -2f)
        alpha = 1f - flight.value * .7f
    }
    Column(
        modifier.fillMaxWidth().clip(RoundedCornerShape(if (compact) 24.dp else 28.dp)).background(fill)
            .padding(20.dp, if (compact) 10.dp else 14.dp, 20.dp, if (compact) 14.dp else 20.dp),
    ) {
        Row(Modifier.heightIn(min = 48.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Icon(painterResource(kind?.let(::kindIcon) ?: R.drawable.ic_phone), null, Modifier.size(24.dp), ink)
            Txt(device, Modifier.weight(1f), Type.title, ink, 1)
            Txt(status, color = ink, lines = 1)
            if (onFiles != null) Round(R.drawable.ic_up, "Send files to $device", ink, onClick = onFiles)
        }
        if (player == null || !online) {
            if (empty == null) return@Column
            if (fills) Spacer(Modifier.weight(1f))
            Txt(empty.first, style = if (fills) Type.title else Type.strong, color = ink)
            if (!fills) return@Column
            Spacer(Modifier.height(4.dp))
            Txt(empty.second, color = ink)
            return@Column
        }
        Spacer(if (fills) Modifier.weight(1f) else Modifier.height(6.dp))
        fun act(a: MediaAction) = Wunoo.control(on, player.id, a)
        val play = if (player.playing) R.drawable.ic_pause else R.drawable.ic_play
        val playLabel = if (player.playing) "Pause" else "Play"
        Row(fly, Arrangement.spacedBy(14.dp), Alignment.CenterVertically) {
            Art(player, ink, if (compact) 56.dp else 84.dp)
            Column(Modifier.weight(1f)) {
                if (compact) {
                    Txt(player.title, style = Type.strong, color = ink, lines = 1)
                    Txt(listOf(player.app, player.artist).filter { it.isNotEmpty() }.joinToString(), style = Type.small, color = ink, lines = 1)
                } else {
                    Txt(player.app, style = Type.small, color = ink, lines = 1)
                    Txt(player.title, style = Type.title, color = ink, lines = 2)
                    if (player.artist.isNotEmpty()) Txt(player.artist, style = Type.small, color = ink, lines = 1)
                }
            }
            if (compact) Round(play, playLabel, ink) { act(MediaAction.PlayPause) }
        }
        if (!compact) {
            Spacer(Modifier.height(12.dp))
            Timeline(player, on, if (there) readAt else null, ink)
            Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Round(R.drawable.ic_previous, "Previous", ink, enabled = player.canPrevious) { act(MediaAction.Previous) }
                Round(play, playLabel, ink, large = true) { act(MediaAction.PlayPause) }
                Round(R.drawable.ic_next, "Next", ink, enabled = player.canNext) { act(MediaAction.Next) }
            }
        }
        if (on != null && volume != null) Volume(on, device, volume, ink)
        Spacer(Modifier.height(if (on != null && volume != null) 4.dp else 10.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (onPass != null) Pill("Send to…", fill = ink.copy(alpha = .12f), ink = ink) { onPass(player) }
            Pill(
                if (moving) "Moving it over" else moveLabel,
                Modifier.weight(1f),
                // Painted in the colour of where it goes.
                fill = if (there) p.here else p.there,
                ink = if (there) p.onHere else p.onThere,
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

@Composable
private fun Art(player: Player, ink: Color, size: Dp) {
    val bitmap = remember(player.art?.contentHashCode()) {
        player.art?.let { BitmapFactory.decodeByteArray(it, 0, it.size)?.asImageBitmap() }
    }
    Box(
        Modifier.size(size).clip(RoundedCornerShape(size / 5)).background(ink.copy(alpha = .14f)),
        contentAlignment = Alignment.Center,
    ) {
        if (bitmap != null) Image(bitmap, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        else Icon(painterResource(R.drawable.ic_play), null, Modifier.size(28.dp), ink)
    }
}

@Composable
private fun Timeline(player: Player, on: String?, readAt: Long?, ink: Color) {
    val total = player.durationMs?.toLong() ?: return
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
    Column {
        Box(
            Modifier.fillMaxWidth().height(24.dp).pointerInput(player.id, total, player.canSeek) {
                if (player.canSeek) detectTapGestures {
                    val to = (it.x / size.width * total).toLong().coerceIn(0, total)
                    Wunoo.control(on, player.id, MediaAction.Seek(to.toULong()))
                }
            },
            Alignment.CenterStart,
        ) {
            Box(Modifier.fillMaxWidth().height(6.dp).clip(CircleShape).background(ink.copy(alpha = .22f))) {
                Box(Modifier.fillMaxWidth(position.toFloat() / total).fillMaxHeight().background(ink))
            }
        }
        Row {
            Txt(time(position), Modifier.weight(1f), Type.small, ink)
            Txt(time(total), style = Type.small, color = ink)
        }
    }
}

/** Android gives the volume keys to other devices only sometimes, so this is always here. */
@Composable
private fun Volume(on: String, device: String, percent: Int, ink: Color) {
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
    Row(Modifier.padding(top = 2.dp), Arrangement.spacedBy(10.dp), Alignment.CenterVertically) {
        Icon(painterResource(R.drawable.ic_volume), null, Modifier.size(20.dp), ink)
        Box(
            Modifier.weight(1f).height(36.dp)
                .semantics {
                    contentDescription = "Volume of $device"
                    progressBarRangeInfo = ProgressBarRangeInfo(shown, 0f..1f)
                    setProgress { set(it); true }
                }
                .pointerInput(on) { detectTapGestures { set(it.x / size.width) } }
                .pointerInput(on) { detectHorizontalDragGestures { c, _ -> set(c.position.x / size.width) } },
            Alignment.CenterStart,
        ) {
            Box(Modifier.fillMaxWidth().height(6.dp).clip(CircleShape).background(ink.copy(alpha = .22f))) {
                Box(Modifier.fillMaxWidth(shown).fillMaxHeight().background(ink))
            }
            Box(Modifier.fillMaxWidth(shown.coerceAtLeast(.05f)), Alignment.CenterEnd) {
                Box(Modifier.size(16.dp).clip(CircleShape).background(ink))
            }
        }
    }
}

fun time(ms: Long): String {
    val s = ms / 1000
    return if (s >= 3600) "%d:%02d:%02d".format(s / 3600, s / 60 % 60, s % 60) else "%d:%02d".format(s / 60, s % 60)
}
