package app.wunoo.ui

import android.graphics.BitmapFactory
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import app.wunoo.R
import app.wunoo.Wunoo
import app.wunoo.WunooState
import app.wunoo.device.Media
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.wunoo.MediaAction
import uniffi.wunoo.Player

/** Both devices, one above the other. Things move across the seam between them. */
@Composable
fun NowScreen(s: WunooState, modifier: Modifier = Modifier) {
    val peer = s.peer ?: return
    val remote = s.there[peer.id]
    Column(modifier.fillMaxSize().padding(horizontal = 12.dp), Arrangement.spacedBy(6.dp)) {
        Slab(
            there = true,
            device = peer.name,
            status = when {
                !s.online -> "Out of reach"
                peer.battery != null -> "${peer.battery}%"
                else -> "Connected"
            },
            player = remote?.players?.firstOrNull(),
            readAt = remote?.at ?: 0,
            emptyTitle = if (s.online) "Nothing playing there" else "Waiting for ${peer.name}",
            emptyHint = if (s.online) "Start a video on the computer and pick it up here."
            else "It connects by itself when both devices are on the same network.",
            moveLabel = "Continue here",
            canMove = s.online,
            modifier = Modifier.weight(1f),
        ) { Wunoo.continueHere(it.id) }
        Slab(
            there = false,
            device = "This phone",
            status = "",
            player = s.here.firstOrNull(),
            readAt = Media.clock(),
            emptyTitle = "Nothing playing here",
            emptyHint = "Whatever you play on this phone can move to ${peer.name}. You can also share a link or a file to Wunoo from any app.",
            moveLabel = "Continue on ${peer.name}",
            canMove = s.online && s.moving == null,
            moving = s.moving != null,
            modifier = Modifier.weight(1f),
        ) { Wunoo.continueThere(it.id) }
    }
}

@Composable
private fun Slab(
    there: Boolean,
    device: String,
    status: String,
    player: Player?,
    readAt: Long,
    emptyTitle: String,
    emptyHint: String,
    moveLabel: String,
    canMove: Boolean,
    modifier: Modifier,
    moving: Boolean = false,
    onMove: (Player) -> Unit,
) {
    val p = palette
    val ink = if (there) p.onThere else p.onHere
    val flight = remember { Animatable(0f) }
    val scope = rememberCoroutineScope()
    Column(
        modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(28.dp))
            .background(if (there) p.there else p.here)
            .padding(20.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Txt(device, Modifier.weight(1f), Type.title, ink, 1)
            Txt(status, color = ink, lines = 1)
        }
        Spacer(Modifier.weight(1f))
        if (player == null) {
            Txt(emptyTitle, style = Type.title, color = ink)
            Spacer(Modifier.height(4.dp))
            Txt(emptyHint, color = ink)
            return@Column
        }
        Row(
            Modifier.graphicsLayer {
                // It leaves towards the other device, which is where it is going.
                translationY = flight.value * size.height * (if (there) 2f else -2f)
                alpha = 1f - flight.value * .7f
            },
            Arrangement.spacedBy(14.dp),
            Alignment.CenterVertically,
        ) {
            Art(player, ink)
            Column(Modifier.weight(1f)) {
                Txt(player.app, style = Type.small, color = ink, lines = 1)
                Txt(player.title, style = Type.title, color = ink, lines = 2)
                if (player.artist.isNotEmpty()) Txt(player.artist, style = Type.small, color = ink, lines = 1)
            }
        }
        Spacer(Modifier.height(12.dp))
        Timeline(player, there, if (there) readAt else null, ink)
        Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            fun act(a: MediaAction) = Wunoo.control(there, player.id, a)
            Round(R.drawable.ic_previous, "Previous", ink, enabled = player.canPrevious) { act(MediaAction.Previous) }
            Round(
                if (player.playing) R.drawable.ic_pause else R.drawable.ic_play,
                if (player.playing) "Pause" else "Play", ink, large = true,
            ) { act(MediaAction.PlayPause) }
            Round(R.drawable.ic_next, "Next", ink, enabled = player.canNext) { act(MediaAction.Next) }
        }
        Spacer(Modifier.height(10.dp))
        Pill(
            if (moving) "Moving it over" else moveLabel,
            Modifier.fillMaxWidth(),
            // Painted in the colour of where it goes.
            fill = if (there) p.here else p.there,
            ink = if (there) p.onHere else p.onThere,
            enabled = canMove,
        ) {
            onMove(player)
            scope.launch {
                flight.animateTo(1f, tween(320))
                flight.snapTo(0f)
            }
        }
    }
}

@Composable
private fun Art(player: Player, ink: Color) {
    val bitmap = remember(player.art?.contentHashCode()) {
        player.art?.let { BitmapFactory.decodeByteArray(it, 0, it.size)?.asImageBitmap() }
    }
    Box(
        Modifier.size(84.dp).clip(RoundedCornerShape(16.dp)).background(ink.copy(alpha = .14f)),
        contentAlignment = Alignment.Center,
    ) {
        if (bitmap != null) Image(bitmap, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        else Icon(painterResource(R.drawable.ic_play), null, Modifier.size(28.dp), ink)
    }
}

@Composable
private fun Timeline(player: Player, there: Boolean, readAt: Long?, ink: Color) {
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
                    Wunoo.control(there, player.id, MediaAction.Seek(to.toULong()))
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

fun time(ms: Long): String {
    val s = ms / 1000
    return if (s >= 3600) "%d:%02d:%02d".format(s / 3600, s / 60 % 60, s % 60) else "%d:%02d".format(s / 60, s % 60)
}
