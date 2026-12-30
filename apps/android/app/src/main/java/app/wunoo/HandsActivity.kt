package app.wunoo

import android.app.AppOpsManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Process
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import app.wunoo.device.Hands
import app.wunoo.ui.Pill
import app.wunoo.ui.Txt
import app.wunoo.ui.Type
import app.wunoo.ui.WunooTheme
import app.wunoo.ui.palette

/** How to allow that this phone is used from another device. Only its owner can do that, in Android. */
class HandsActivity : ComponentActivity() {
    override fun onCreate(state: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(state)
        WindowCompat.getInsetsController(window, window.decorView).apply {
            isAppearanceLightStatusBars = false
            isAppearanceLightNavigationBars = false
        }
        val name = intent.getStringExtra("peer")?.let(Wunoo::nameOf)
        setContent { WunooTheme { Page(name) } }
    }

    /** On the way back from the settings there is nothing left to say. */
    override fun onResume() {
        super.onResume()
        if (!Hands.on) return
        Wunoo.toast(
            if (intent.getBooleanExtra("visit", false)) say("Now push the pointer over the edge once more")
            else say("Your other devices can use this {} while they see its screen", mine),
        )
        finish()
    }

    @Composable
    private fun Page(name: String?) {
        val p = palette
        Column(
            Modifier.fillMaxSize().background(Night).systemBarsPadding().verticalScroll(rememberScrollState()).padding(24.dp),
            Arrangement.spacedBy(10.dp, Alignment.CenterVertically), Alignment.CenterHorizontally,
        ) {
            Box(Modifier.size(76.dp).clip(RoundedCornerShape(24.dp)).background(p.there), Alignment.Center) {
                Icon(painterResource(R.drawable.ic_touch), null, Modifier.size(38.dp), p.onThere)
            }
            Spacer(Modifier.height(8.dp))
            Txt(say("Use this {} from {}?", mine, name ?: say("your other devices")), style = Type.display.copy(textAlign = TextAlign.Center), color = Color.White)
            Txt(
                if (intent.getBooleanExtra("visit", false)) say("Then its mouse and keyboard work here while the pointer is on this {}. You allow that once in Android.", mine)
                else say("What you touch and type there is done here, as long as this screen is shown there. You allow that once in Android."),
                Modifier.widthIn(max = 420.dp), Type.body.copy(textAlign = TextAlign.Center), Pale,
            )
            Spacer(Modifier.height(6.dp))
            Column(Modifier.widthIn(max = 420.dp).fillMaxWidth().clip(RoundedCornerShape(24.dp)).background(Slate).padding(18.dp), Arrangement.spacedBy(14.dp)) {
                Step(1, say("Open the accessibility settings"))
                Step(2, say("Tap Wunoo, under the downloaded apps"))
                Step(3, say("Turn it on, and confirm"))
            }
            Txt(
                say("Android warns there of full control, as it does for every app that can touch the screen. Wunoo is not told what is on it, or what you type here. Some banking apps do not open while this is on."),
                Modifier.widthIn(max = 420.dp), Type.small.copy(textAlign = TextAlign.Center), Pale,
            )
            if (restricted()) Txt(
                say("Android calls it restricted? Open the app info, tap the three dots there, and choose Allow restricted settings."),
                Modifier.widthIn(max = 420.dp), Type.small.copy(textAlign = TextAlign.Center), Pale,
            )
            Spacer(Modifier.height(10.dp))
            Row(Modifier.widthIn(max = 420.dp).fillMaxWidth(), Arrangement.spacedBy(12.dp)) {
                if (restricted()) Pill(say("App info"), Modifier.weight(1f), Slate, Color.White) {
                    startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")))
                } else Pill(say("Not now"), Modifier.weight(1f), Slate, Color.White) { finish() }
                Pill(say("Open settings"), Modifier.weight(1f), p.there, p.onThere) { startActivity(settings()) }
            }
        }
    }

    @Composable
    private fun Step(n: Int, what: String) = Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(28.dp).clip(CircleShape).background(Color.White.copy(alpha = .12f)), Alignment.Center) {
            Txt("$n", style = Type.strong, color = Color.White)
        }
        Txt(what, style = Type.strong, color = Color.White)
    }

    /** Whether Android wants one more step, because this app did not come from a store. */
    private fun restricted() = Build.VERSION.SDK_INT >= 33 && runCatching {
        getSystemService(AppOpsManager::class.java)
            .unsafeCheckOpNoThrow("android:access_restricted_settings", Process.myUid(), packageName) != AppOpsManager.MODE_ALLOWED
    }.getOrDefault(false)

    /** Goes to the right line there, where Android does that. */
    private fun settings(): Intent {
        val key = ":settings:fragment_args_key"
        val line = ComponentName(this, Hands::class.java).flattenToString()
        return Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS).putExtra(key, line)
            .putExtra(":settings:show_fragment_args", Bundle().apply { putString(key, line) })
    }

    companion object {
        private val Night = Color(0xFF0D1022)
        private val Slate = Color(0xFF272C54)
        private val Pale = Color(0xFFC3C8E2)

        /** [peer]: the device that wants to use it, if it is about one. [visit]: with its own pointer. */
        fun intent(c: Context, peer: String?, visit: Boolean = false): Intent =
            Intent(c, HandsActivity::class.java).putExtra("peer", peer).putExtra("visit", visit).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
}
