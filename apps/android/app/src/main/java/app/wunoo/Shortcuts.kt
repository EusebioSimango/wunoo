package app.wunoo

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.graphics.Canvas
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import android.system.Os
import android.system.OsConstants
import android.util.Patterns
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.core.content.ContextCompat
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.createBitmap
import androidx.core.graphics.drawable.IconCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.wunoo.device.Media
import app.wunoo.device.Opener
import app.wunoo.device.Ringer
import app.wunoo.ui.SendSheet
import app.wunoo.ui.WunooTheme
import app.wunoo.ui.kindIcon
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.wunoo.FileSource
import uniffi.wunoo.Handoff

/** Invisible, until it has to ask which device. */
abstract class AskingActivity : ComponentActivity() {
    protected fun ask() {
        enableEdgeToEdge()
        setContent {
            WunooTheme {
                val s by Wunoo.state.collectAsStateWithLifecycle()
                SendSheet(s)
                LaunchedEffect(s.sending) { if (s.sending == null) finish() }
            }
        }
    }
}

/** Wunoo, and each device by name, in the share sheet of every app. */
class ShareActivity : AskingActivity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        handle(intent)
    }

    /** Shared again while the previous files are still being opened. */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handle(intent)
    }

    private var busy = 0

    private fun handle(intent: Intent) {
        val files = files(intent)
        val text = intent.getStringExtra(Intent.EXTRA_TEXT)
        // A device picked in the share sheet itself.
        val to = intent.getStringExtra(Intent.EXTRA_SHORTCUT_ID)?.takeIf { id -> Wunoo.state.value.paired.any { it.id == id } }
        var asking = false
        when {
            files.isNotEmpty() -> {
                // Access to the files ends with this activity, so open them before it does.
                busy++
                Wunoo.scope.launch {
                    val sources = withContext(Dispatchers.IO) { files.mapNotNull { Files.open(this@ShareActivity, it) } }
                    val asks = if (sources.isEmpty()) false.also { Wunoo.toast("That could not be read") }
                    else Wunoo.offer(Parcel.Files(sources), to)
                    runOnUiThread {
                        busy--
                        if (asks) ask() else if (busy == 0 && Wunoo.state.value.sending == null) finish()
                    }
                }
                return
            }
            text != null -> {
                val m = Patterns.WEB_URL.matcher(text)
                val link = generateSequence { if (m.find()) m.group() else null }.firstOrNull { it.startsWith("http") }
                val from = referrer?.takeIf { it.scheme == "android-app" }?.host
                asking = if (link != null) Wunoo.sendLink(link, intent.getStringExtra(Intent.EXTRA_SUBJECT).orEmpty(), from, to)
                else Wunoo.offer(Parcel.Text(text), to)
            }
        }
        if (asking) ask() else if (busy == 0) finish()
    }

    @Suppress("DEPRECATION")
    private fun files(i: Intent): List<Uri> = when (i.action) {
        Intent.ACTION_SEND_MULTIPLE -> i.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
        else -> listOfNotNull(i.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
    }.filter { it.scheme == "content" } // Never our own files by path.
}

object Files {
    fun send(c: Context, uris: List<Uri>, to: String?) {
        if (uris.isNotEmpty()) Wunoo.scope.launch(Dispatchers.IO) {
            val files = uris.mapNotNull { open(c, it) }
            if (files.isEmpty()) Wunoo.toast("That could not be read") else Wunoo.offer(Parcel.Files(files), to)
        }
    }

    fun open(c: Context, uri: Uri): FileSource? = runCatching {
        var name = "file"
        c.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) name = it.getString(0) ?: name
        }
        val pfd = c.contentResolver.openFileDescriptor(uri, "r") ?: return null
        val seekable = pfd.statSize >= 0 &&
            runCatching { Os.lseek(pfd.fileDescriptor, 0, OsConstants.SEEK_SET) }.isSuccess
        if (seekable) return FileSource(name, pfd.statSize.toULong(), null, pfd.detachFd())
        // Streams from the cloud: resuming needs a real file.
        pfd.close()
        val dir = File(c.cacheDir, "outgoing").apply { mkdirs() }
        dir.listFiles()?.filter { System.currentTimeMillis() - it.lastModified() > 86_400_000 }?.forEach { it.delete() }
        val copy = File.createTempFile("share", null, dir)
        c.contentResolver.openInputStream(uri)!!.use { i -> copy.outputStream().use { i.copyTo(it) } }
        FileSource(name, copy.length().toULong(), copy.path, null)
    }.onFailure { android.util.Log.w("wunoo", "cannot open shared file", it) }.getOrNull()
}

/**
 * Invisible, for actions that Android only allows from the foreground: reading the
 * clipboard, and opening another app.
 */
class QuickActivity : AskingActivity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        when (intent.action) {
            CONTINUE -> if (Wunoo.continueThere()) return ask()
            OPEN -> {
                @Suppress("DEPRECATION")
                val b = intent.getBundleExtra("item")!!
                // The other device played on until this tap.
                val late = if (b.getBoolean("playing")) Media.clock() - b.getLong("at") else 0
                val item = Handoff(
                    b.getString("id")!!, b.getString("url")!!, b.getString("title")!!, b.getString("subtitle")!!,
                    b.getLong("position", -1).takeIf { it >= 0 }?.let { (it + late).toULong() }, null, b.getBoolean("playing"),
                )
                Opener.open(this, intent.getStringExtra("peer")!!, item)
            }
            CLIPBOARD -> return // Needs focus, see below.
        }
        finish()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus && intent.action == CLIPBOARD) {
            Wunoo.sendClipboard(this)
            finish()
        }
    }

    companion object {
        const val CONTINUE = "continue"
        const val CLIPBOARD = "clipboard"
        private const val OPEN = "open"

        fun intent(c: Context, what: String): Intent = Intent(c, QuickActivity::class.java).setAction(what)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

        fun open(c: Context, peer: String, i: Handoff): Intent = intent(c, OPEN).putExtra("peer", peer).putExtra(
            "item",
            Bundle().apply {
                putString("id", i.id)
                putString("url", i.url)
                putString("title", i.title)
                putString("subtitle", i.subtitle)
                putLong("position", i.positionMs?.toLong() ?: -1)
                putBoolean("playing", i.playing)
                putLong("at", Media.clock())
            },
        )
    }
}

abstract class QuickTile(private val action: String) : TileService() {
    override fun onStartListening() {
        qsTile?.apply {
            val s = Wunoo.state.value
            state = if (s.online.isNotEmpty()) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
            subtitle = if (s.online.size > 1) "${s.online.size} devices" else s.paired.firstOrNull()?.name
            updateTile()
        }
    }

    @Suppress("DEPRECATION", "StartActivityAndCollapseDeprecated")
    override fun onClick() {
        val i = QuickActivity.intent(this, action)
        if (Build.VERSION.SDK_INT >= 34) {
            startActivityAndCollapse(PendingIntent.getActivity(this, 0, i, PendingIntent.FLAG_IMMUTABLE))
        } else {
            startActivityAndCollapse(i)
        }
    }
}

class ContinueTile : QuickTile(QuickActivity.CONTINUE)
class ClipboardTile : QuickTile(QuickActivity.CLIPBOARD)

class ActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == STOP_RINGING) Ringer.stop(context)
    }

    companion object {
        const val STOP_RINGING = "stop_ringing"
    }
}

/** Offers every paired device by name in the system's share sheet. */
object ShareTargets {
    private const val CATEGORY = "app.wunoo.DEVICE"
    private const val SIZE = 324
    private var shown: List<Any>? = null

    @Synchronized
    fun update(c: Context, s: WunooState) {
        val devices = s.paired.take(ShortcutManagerCompat.getMaxShortcutCountPerActivity(c).coerceAtMost(4))
        // The system limits how often this may change; batteries and the like do not matter.
        val now = devices.map { listOf(it.id, it.name, it.kind) }.sortedBy { it.toString() }
        if (now == shown) return
        shown = now
        val list = devices.map { d ->
            ShortcutInfoCompat.Builder(c, d.id)
                .setShortLabel(d.name)
                .setIcon(IconCompat.createWithAdaptiveBitmap(picture(c, kindIcon(d.kind))))
                .setCategories(setOf(CATEGORY))
                .setIntent(Intent(c, MainActivity::class.java).setAction(Intent.ACTION_VIEW))
                .setLongLived(true)
                .build()
        }
        runCatching { ShortcutManagerCompat.setDynamicShortcuts(c, list) }
            .onFailure { android.util.Log.w("wunoo", "no share targets", it) }
    }

    private fun picture(c: Context, icon: Int) = createBitmap(SIZE, SIZE).also { b ->
        val canvas = Canvas(b)
        canvas.drawColor(Color.rgb(0xFF, 0xB5, 0x24))
        ContextCompat.getDrawable(c, icon)!!.mutate().apply {
            setTint(Color.rgb(0x2A, 0x1C, 0x00))
            // Launchers cut the outer third away.
            setBounds(SIZE * 32 / 100, SIZE * 32 / 100, SIZE * 68 / 100, SIZE * 68 / 100)
            draw(canvas)
        }
    }
}
