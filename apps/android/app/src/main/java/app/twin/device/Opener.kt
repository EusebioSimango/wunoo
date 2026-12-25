package app.twin.device

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import app.twin.MainActivity
import app.twin.Twin
import uniffi.twin.Handoff
import uniffi.twin.Msg
import uniffi.twin.isSafeToOpen
import uniffi.twin.linkAtPosition
import uniffi.twin.linkCarriesPosition

/** Opens what another device hands over. */
object Opener {
    /**
     * Android only lets apps that are visible, or may draw over others, open something
     * by themselves. Otherwise a notification asks for the one tap that is needed. The
     * computer keeps playing until then.
     */
    fun receive(context: Context, peer: String, item: Handoff) {
        if (!isSafeToOpen(item.url)) {
            Twin.send(Msg.HandoffResult(item.id, false, "The phone refused to open that kind of link"), peer)
            return
        }
        if (MainActivity.visible || Settings.canDrawOverlays(context)) {
            open(context, peer, item)
        } else {
            Notices.arrival(context, peer, item, Twin.nameOf(peer))
        }
    }

    fun open(context: Context, peer: String, item: Handoff) {
        val url = linkAtPosition(item)
        val pkg = appFor(url)?.takeIf { installed(context, it) }
        val view = Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val ok = start(context, Intent(view).setPackage(pkg)) || (pkg != null && start(context, view))
        if (ok && !linkCarriesPosition(url) && (item.positionMs != null || item.playing)) Media.expect(item, pkg)
        Twin.send(Msg.HandoffResult(item.id, ok, if (ok) "" else "The phone has no app for this link"), peer)
    }

    private fun start(context: Context, i: Intent) = try {
        context.startActivity(i)
        true
    } catch (_: ActivityNotFoundException) {
        false
    } catch (_: SecurityException) {
        false
    }

    private fun appFor(url: String): String? {
        val host = Uri.parse(url).host.orEmpty()
        return when {
            host == "music.youtube.com" -> "com.google.android.apps.youtube.music"
            host == "youtu.be" || host.endsWith("youtube.com") -> "com.google.android.youtube"
            host == "open.spotify.com" -> "com.spotify.music"
            else -> null
        }
    }

    private fun installed(context: Context, pkg: String) =
        runCatching { context.packageManager.getApplicationInfo(pkg, 0).enabled }.getOrDefault(false)
}
