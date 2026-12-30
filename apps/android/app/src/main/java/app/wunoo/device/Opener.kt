package app.wunoo.device

import app.wunoo.say
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import app.wunoo.MainActivity
import app.wunoo.Wunoo
import uniffi.wunoo.Handoff
import uniffi.wunoo.Msg
import uniffi.wunoo.isSafeToOpen
import uniffi.wunoo.linkAtPosition
import uniffi.wunoo.linkCarriesPosition

/** Opens what another device hands over. */
object Opener {
    /**
     * Android only lets apps that are visible, or may draw over others, open something
     * by themselves. Otherwise a notification asks for the one tap that is needed. The
     * other device keeps playing until then. So it does if nobody asked for this: they left the
     * other device, and the phone may be in a pocket.
     */
    fun receive(context: Context, peer: String, item: Handoff) {
        if (!isSafeToOpen(item.url)) {
            Wunoo.opened(peer, item, false, say("{} refused to open that kind of link", Wunoo.state.value.name))
            return
        }
        if (!item.waits && (MainActivity.visible || Settings.canDrawOverlays(context))) {
            open(context, peer, item)
        } else {
            Notices.arrival(context, peer, item, item.from.ifEmpty { Wunoo.nameOf(peer) })
        }
    }

    /** Out of what an app opens for what came from a device, if one can see it. Told by the page that shows it. */
    @Volatile var opening: ((peer: String) -> Bundle?)? = null

    fun open(context: Context, peer: String, item: Handoff) {
        val url = linkAtPosition(item)
        val pkg = appFor(url)?.takeIf { installed(context, it) }
        val view = Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val from = if (MainActivity.visible) opening?.invoke(peer) else null
        val ok = start(context, Intent(view).setPackage(pkg), from) || (pkg != null && start(context, view, from))
        if (ok && !linkCarriesPosition(url) && (item.positionMs != null || item.playing)) Media.expect(item, pkg)
        Wunoo.opened(peer, item, ok, if (ok) "" else say("{} has no app for this link", Wunoo.state.value.name))
    }

    private fun start(context: Context, i: Intent, from: Bundle?) = try {
        context.startActivity(i, from)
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
