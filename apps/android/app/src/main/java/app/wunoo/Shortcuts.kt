package app.wunoo

import android.app.Activity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import android.system.Os
import android.system.OsConstants
import android.util.Patterns
import app.wunoo.device.Media
import app.wunoo.device.Opener
import app.wunoo.device.Ringer
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.wunoo.FileSource
import uniffi.wunoo.Handoff

/** "Send to computer" in the share sheet of every app. */
class ShareActivity : Activity() {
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
        when {
            files.isNotEmpty() -> {
                // Access to the files ends with this activity, so open them before it does.
                busy++
                Wunoo.scope.launch {
                    val sources = withContext(Dispatchers.IO) { files.mapNotNull { Files.open(this@ShareActivity, it) } }
                    if (sources.isEmpty()) Wunoo.toast("That could not be read") else Wunoo.sendFiles(sources)
                    runOnUiThread { if (--busy == 0) finish() }
                }
                return
            }
            text != null -> {
                val m = Patterns.WEB_URL.matcher(text)
                val link = generateSequence { if (m.find()) m.group() else null }.firstOrNull { it.startsWith("http") }
                val from = referrer?.takeIf { it.scheme == "android-app" }?.host
                if (link != null) Wunoo.sendLink(link, intent.getStringExtra(Intent.EXTRA_SUBJECT).orEmpty(), from)
                else if (Wunoo.send(uniffi.wunoo.Msg.Clipboard(text))) Wunoo.toast("Sent to the computer's clipboard")
                else Wunoo.toast("The computer is not reachable right now")
            }
        }
        if (busy == 0) finish()
    }

    @Suppress("DEPRECATION")
    private fun files(i: Intent): List<Uri> = when (i.action) {
        Intent.ACTION_SEND_MULTIPLE -> i.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
        else -> listOfNotNull(i.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
    }.filter { it.scheme == "content" } // Never our own files by path.
}

object Files {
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
class QuickActivity : Activity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        when (intent.action) {
            CONTINUE -> Wunoo.continueThere()
            OPEN -> {
                @Suppress("DEPRECATION")
                val b = intent.getBundleExtra("item")!!
                // The computer played on until this tap.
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
            state = if (s.online) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
            subtitle = s.peer?.name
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
