package app.wunoo.ui

import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalFocusManager
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import android.text.format.Formatter
import app.wunoo.Files
import app.wunoo.R
import app.wunoo.Wunoo
import app.wunoo.WunooState
import app.wunoo.device.Folders
import app.wunoo.device.Received
import app.wunoo.finished
import app.wunoo.isOnline
import app.wunoo.outgoing
import uniffi.wunoo.TransferState
import uniffi.wunoo.TransferUpdate
import kotlin.math.roundToInt

@Composable
fun FilesScreen(s: WunooState, modifier: Modifier = Modifier) {
    s.folder?.takeIf { f -> s.paired.any { it.id == f.on } }?.let { return Browser(it, s.online.none { d -> d.id == it.on }, s.lends[it.on], modifier) }
    val p = palette
    val context = LocalContext.current
    val send = { uris: List<Uri> -> Files.send(context, uris, null) }
    val photos = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(), send)
    val files = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments(), send)
    val only = s.paired.singleOrNull()
    LaunchedEffect(Unit) { Wunoo.lookAtPhotos() }
    val bin by Folders.bin.collectAsState()
    LaunchedEffect(Unit) { withContext(Dispatchers.IO) { runCatching { Folders.lookIntoBin() } } }
    val latest = remember(s.photos) {
        s.photos.flatMap { (on, all) -> all.orEmpty().map { on to it } }.sortedByDescending { it.second.takenMs }.take(24)
    }

    LazyColumn(modifier.fillMaxSize().padding(horizontal = 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        item {
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(28.dp)).background(p.idle).padding(20.dp)) {
                Txt(if (only != null) "Send to ${only.name}" else "Send to any device", style = Type.title, color = p.onIdle)
                Txt(
                    when {
                        only != null && !only.isOnline -> "It waits until ${only.name} is back."
                        else -> "Or use Share, then Wunoo, in any app."
                    },
                    color = p.onIdle,
                )
                Spacer(Modifier.height(18.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Pill("Photos", Modifier.weight(1f), p.onIdle, p.idle) {
                        photos.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
                    }
                    Pill("Files", Modifier.weight(1f), p.onIdle.copy(alpha = .12f), p.onIdle) { files.launch(arrayOf("*/*")) }
                }
            }
        }
        s.copied?.takeIf { c -> s.online.any { it.id == c.on } }?.let { c ->
            item(key = "copied") {
                Row(
                    Modifier.animateItem().fillMaxWidth().padding(top = 6.dp).clip(RoundedCornerShape(24.dp)).background(p.surface).padding(18.dp, 8.dp, 8.dp, 8.dp),
                    Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Txt(c.all, style = Type.strong, lines = 1)
                        Txt("Copied on ${Wunoo.nameOf(c.on)}. Any app that lets you choose a file has it, too.", style = Type.small, color = p.muted)
                    }
                    Pill("Get it", fill = p.here, ink = p.onHere) { Wunoo.fetch(c) }
                }
            }
        }
        if (s.online.isNotEmpty()) item {
            Row(Modifier.fillMaxWidth().padding(top = 10.dp).horizontalScroll(rememberScrollState()), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
                Txt("Look through", Modifier.padding(start = 8.dp), color = p.muted)
                for (d in s.online) Pill(d.name, fill = p.surface) { Wunoo.browse(d.id) }
            }
        }
        if (latest.isNotEmpty()) item {
            Txt("Latest photos on ${latest.map { it.first }.distinct().singleOrNull()?.let(Wunoo::nameOf) ?: "your phones"}", Modifier.padding(start = 8.dp, top = 16.dp, bottom = 10.dp), Type.title, lines = 1)
            LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                items(latest, key = { it.first + it.second.id }) { (on, photo) ->
                    val image = remember(photo.thumb) { BitmapFactory.decodeByteArray(photo.thumb, 0, photo.thumb.size)?.asImageBitmap() }
                    if (image != null) Image(
                        image, "Get ${photo.name}",
                        Modifier.size(112.dp).clip(RoundedCornerShape(18.dp)).clickable(role = Role.Button) { Wunoo.fetchPhoto(on, photo) },
                        contentScale = ContentScale.Crop,
                    )
                }
            }
        }
        if (s.transfers.isEmpty()) {
            item { Txt("Files you receive are saved in Downloads, in the Wunoo folder.", Modifier.padding(20.dp), color = p.muted) }
        } else {
            item {
                Row(Modifier.fillMaxWidth().padding(start = 8.dp, top = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                    Txt("Transfers", Modifier.weight(1f), Type.title)
                    if (s.transfers.any { it.finished }) Pill("Clear finished") { Wunoo.clearTransfers() }
                }
            }
            items(s.transfers, key = { it.id }) { Box(Modifier.animateItem()) { Transfer(it) } }
        }
        if (bin.isNotEmpty()) {
            item { Bin(bin) }
            items(bin, key = { it.at.path }) { Box(Modifier.animateItem()) { Deleted(it) } }
        }
    }
}

/** A folder on another device. If it lends its files they can be opened where they are, and with [changes] also be changed there. */
@Composable
private fun Browser(f: WunooState.Folder, away: Boolean, changes: Boolean?, modifier: Modifier) {
    val p = palette
    val lends = changes != null
    val context = LocalContext.current
    val name = f.path.substringAfterLast('/')
    val cut = f.more && f.find.isEmpty()
    // Starts empty in every folder, and when a search ends.
    var typed by remember(f.on, f.path, f.find.isEmpty()) { mutableStateOf(f.find) }
    val focus = LocalFocusManager.current
    LaunchedEffect(typed) {
        delay(350)
        Wunoo.findInFolder(typed)
    }
    BackHandler { Wunoo.browseUp() }
    Column(modifier.fillMaxSize().padding(horizontal = 12.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Round(R.drawable.ic_back, if (f.find.isNotEmpty()) "End the search" else if (name.isEmpty()) "Back to files" else "Up one folder", p.ink) { Wunoo.browseUp() }
            Column(Modifier.weight(1f).padding(start = 4.dp)) {
                Txt(name.ifEmpty { Wunoo.nameOf(f.on) }, style = Type.title, lines = 1)
                if (name.isNotEmpty()) Txt(if (cut) "Too much to show it all" else "On ${Wunoo.nameOf(f.on)}", style = Type.small, color = p.muted, lines = 1)
            }
            Pill("Done") { Wunoo.stopBrowsing() }
        }
        Field(typed, "Find a file or folder", Modifier.fillMaxWidth().padding(top = 8.dp), onDone = { focus.clearFocus(); Wunoo.findInFolder(typed) }) { typed = it }
        if (lends && !away && name.isEmpty() && f.find.isEmpty()) Row(
            Modifier.fillMaxWidth().padding(top = 8.dp).clip(RoundedCornerShape(24.dp)).background(p.surface).padding(18.dp, 8.dp, 8.dp, 8.dp),
            Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Txt("Also in the app Files", style = Type.strong)
                Txt(if (changes == true) "And wherever an app lets you choose a file, or where to save one." else "And wherever an app lets you choose a file.", style = Type.small, color = p.muted)
            }
            Pill("Open there", fill = p.here, ink = p.onHere) { Wunoo.showInFiles(f.on) }
        }
        val hint = when {
            f.entries == null && away -> "${Wunoo.nameOf(f.on)} is out of reach."
            f.problem != null -> "${f.problem}."
            f.entries == null -> if (f.find.isEmpty()) "Opening" else "Looking"
            f.entries.isEmpty() && f.find.isNotEmpty() -> "No file or folder has “${f.find}” in its name."
            f.more && f.find.isNotEmpty() -> "There is more like this. Add a word to narrow it down."
            f.entries.isEmpty() -> "This folder is empty."
            else -> null
        }
        if (hint != null) Txt(hint, Modifier.padding(12.dp, 20.dp), color = p.muted)
        LazyColumn(Modifier.weight(1f).padding(top = 8.dp)) {
            items(f.entries.orEmpty(), key = { it.name }) { e ->
                LaunchedEffect(e.name, f.path) { Wunoo.preview(e) }
                val bytes = f.previews[f.full(e)]
                val image = remember(bytes) { bytes?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }?.asImageBitmap() }
                Row(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp))
                        .clickable(onClickLabel = if (e.folder || lends) "Open" else "Get it", role = Role.Button) { Wunoo.browseInto(e) }.padding(8.dp),
                    Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
                ) {
                    Box(Modifier.size(44.dp).clip(RoundedCornerShape(14.dp)).background(if (e.folder) p.idle else p.surface), Alignment.Center) {
                        if (image != null) Image(image, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
                        else Icon(painterResource(if (e.folder) R.drawable.ic_files else R.drawable.ic_file), null, Modifier.size(20.dp), if (e.folder) p.onIdle else p.muted)
                    }
                    val size = if (e.folder) "" else Formatter.formatShortFileSize(context, e.size.toLong())
                    Column(Modifier.weight(1f)) {
                        val within = e.name.substringBeforeLast('/', "")
                        Txt(e.name.substringAfterLast('/'), lines = 2)
                        val about = listOf(if (within.isEmpty()) "" else "In $within", if (lends) size else "").filter { it.isNotEmpty() }
                        if (about.isNotEmpty()) Txt(about.joinToString(", "), style = Type.small, color = p.muted, lines = 1)
                    }
                    when {
                        e.folder -> {}
                        lends -> Round(R.drawable.ic_down, "Get a copy of ${e.name.substringAfterLast('/')}", p.ink) { Wunoo.fetch(e) }
                        else -> Txt(size, style = Type.small, color = p.muted)
                    }
                }
            }
        }
    }
}

/** What it is about, and how to be rid of it. */
@Composable
private fun Bin(all: List<Folders.Binned>) {
    val p = palette
    val context = LocalContext.current
    var size by remember { mutableStateOf<Long?>(null) }
    LaunchedEffect(all) {
        // There may be many at once.
        delay(300)
        size = withContext(Dispatchers.IO) { runCatching { Folders.sizeOfBin() }.getOrNull() }
    }
    // Nobody empties it by a tap that was meant for something else.
    var sure by remember { mutableStateOf(false) }
    LaunchedEffect(sure) {
        delay(5000)
        sure = false
    }
    Row(Modifier.fillMaxWidth().padding(start = 8.dp, top = 16.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Txt("In the bin", style = Type.title)
            val takes = size?.let { " It takes up ${Formatter.formatShortFileSize(context, it)}." }.orEmpty()
            Txt("Your other devices deleted this here.$takes", style = Type.small, color = p.muted)
        }
        Pill(if (sure) "For good?" else "Empty", fill = p.surface, ink = p.danger) { if (sure) Wunoo.emptyBin(); sure = !sure }
    }
}

/** Something in the bin of this phone. */
@Composable
private fun Deleted(b: Folders.Binned) {
    val p = palette
    val days = ((b.until - System.currentTimeMillis() / 1000) / (24 * 3600f)).roundToInt()
    val left = when {
        days < 1 -> "Goes for good today"
        days == 1 -> "Goes for good tomorrow"
        else -> "Goes for good in $days days"
    }
    Row(Modifier.fillMaxWidth().padding(8.dp), Arrangement.spacedBy(14.dp), Alignment.CenterVertically) {
        Box(Modifier.size(44.dp).clip(RoundedCornerShape(14.dp)).background(p.surface), Alignment.Center) {
            Icon(painterResource(if (b.folder) R.drawable.ic_files else R.drawable.ic_file), null, Modifier.size(20.dp), p.muted)
        }
        Column(Modifier.weight(1f)) {
            Txt(b.name, lines = 1)
            Txt(if (b.from.isEmpty()) left else "$left. Was in ${b.from}", style = Type.small, color = p.muted, lines = 2)
        }
        Pill("Put back", fill = p.surface) { Wunoo.putBack(b) }
    }
}

@Composable
private fun Transfer(t: TransferUpdate) {
    val p = palette
    val context = LocalContext.current
    val name = Wunoo.nameOf(t.peer)
    fun size(b: ULong) = Formatter.formatShortFileSize(context, b.toLong())
    val came = remember(t.saved) { if (t.saved.isEmpty()) null else Received(t.saved) }
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(18.dp))
            .then(if (came == null) Modifier else Modifier.clickable { came.open(context) }).padding(8.dp),
        Arrangement.spacedBy(14.dp),
        Alignment.CenterVertically,
    ) {
        // The colour of the device it is going to.
        val fill = if (t.outgoing) p.there else p.here
        Box(Modifier.size(44.dp).clip(RoundedCornerShape(14.dp)).background(fill), Alignment.Center) {
            Icon(
                painterResource(if (t.outgoing) R.drawable.ic_up else R.drawable.ic_down), null,
                Modifier.size(20.dp), if (t.outgoing) p.onThere else p.onHere,
            )
        }
        Column(Modifier.weight(1f), Arrangement.spacedBy(4.dp)) {
            Txt(t.title, style = Type.strong, lines = 1)
            if (!t.finished) {
                Box(Modifier.fillMaxWidth().height(6.dp).clip(CircleShape).background(p.line)) {
                    val f = if (t.totalBytes == 0uL) 0f else t.doneBytes.toFloat() / t.totalBytes.toFloat()
                    Box(Modifier.fillMaxWidth(f).fillMaxHeight().background(if (t.outgoing) p.thereWords else p.hereWords))
                }
            }
            Txt(
                when (t.state) {
                    TransferState.WAITING -> "Starts when $name is back"
                    TransferState.PAUSED -> "Paused, resumes by itself"
                    TransferState.ACTIVE -> "${size(t.doneBytes)} of ${size(t.totalBytes)}, ${size(t.bytesPerSecond)}/s"
                    TransferState.DONE -> "${size(t.totalBytes)} ${if (t.outgoing) "sent to" else "from"} $name"
                    TransferState.FAILED -> t.error ?: "It did not work"
                    TransferState.CANCELLED -> "Cancelled"
                },
                style = Type.small,
                color = if (t.state == TransferState.FAILED) p.danger else p.muted,
                lines = 2,
            )
        }
        if (!t.finished) Round(R.drawable.ic_close, "Cancel", p.muted) { Wunoo.cancelTransfer(t.id) }
        else if (came != null) Pill(if (came.file == null) "Show" else "Open", fill = p.surface) { came.open(context) }
    }
}
