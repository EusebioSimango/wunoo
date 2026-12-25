package app.wunoo

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import android.view.KeyEvent
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.wunoo.ui.FilesScreen
import app.wunoo.ui.Ambient
import app.wunoo.ui.NowScreen
import app.wunoo.ui.tintsOf
import app.wunoo.ui.PairScreen
import app.wunoo.ui.SendSheet
import app.wunoo.ui.SettingsScreen
import app.wunoo.ui.TouchpadScreen
import app.wunoo.ui.WunooTheme
import app.wunoo.ui.Txt
import app.wunoo.ui.Type
import app.wunoo.ui.missingAbilities
import app.wunoo.ui.palette

class MainActivity : ComponentActivity() {
    override fun onCreate(state: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(state)
        if (state == null) openLink(intent)
        setContent { WunooTheme { App() } }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        openLink(intent)
    }

    /** A pairing code scanned with the camera app. */
    private fun openLink(i: Intent) {
        i.data?.takeIf { it.scheme == "wunoo" }?.let { Wunoo.pairWithLink(it.toString()) }
    }

    override fun onStart() {
        super.onStart()
        visible = true
        Wunoo.reconnect()
        LinkService.update(this)
    }

    override fun onStop() {
        visible = false
        super.onStop()
    }

    override fun onKeyDown(code: Int, e: KeyEvent): Boolean {
        val turn = volumeKeys ?: return super.onKeyDown(code, e)
        if (code != KeyEvent.KEYCODE_VOLUME_UP && code != KeyEvent.KEYCODE_VOLUME_DOWN) return super.onKeyDown(code, e)
        if (e.repeatCount == 0) turn(code == KeyEvent.KEYCODE_VOLUME_UP)
        return true
    }

    companion object {
        /** Takes the volume keys while a page has another use for them. Told whether it was "up". */
        var volumeKeys: ((Boolean) -> Unit)? = null

        @Volatile var visible = false
            private set
    }
}

private enum class Tab(val label: String, val icon: Int) {
    Now("Now", R.drawable.ic_now),
    Touchpad("Touchpad", R.drawable.ic_devices),
    Files("Files", R.drawable.ic_files),
    Settings("Settings", R.drawable.ic_settings),
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun App() {
    val s by Wunoo.state.collectAsStateWithLifecycle()
    var tab by rememberSaveable { mutableStateOf(Tab.Now) }
    var adding by rememberSaveable { mutableStateOf(false) }
    val context = LocalContext.current
    var missing by remember { mutableIntStateOf(0) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { missing = missingAbilities(context) }

    if (adding && s.paired.any { it.id == s.selected } && !s.pairing && s.code == null && s.toast?.startsWith("Paired") == true) {
        adding = false
    }
    BackHandler(adding || tab != Tab.Now) { if (adding) adding = false else tab = Tab.Now }

    Ambient(tintsOf(s)) {
        // Again, for what it changed.
        val p = palette
        Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding().imePadding()) {
            if (s.paired.isEmpty() || adding || s.code != null) {
                PairScreen(s, onCancel = if (adding) ({ adding = false }) else null)
                return@Column
            }
            val fill = Modifier.weight(1f).padding(top = 8.dp)
            when (tab) {
                Tab.Now -> {
                    if (missing > 0) Row(
                        Modifier.fillMaxWidth().clickable { tab = Tab.Settings }.padding(horizontal = 20.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Txt("Messages, calls and more need your OK", Modifier.weight(1f), lines = 1)
                        Txt("Set up", style = Type.strong)
                    }
                    NowScreen(s, fill)
                }
                Tab.Touchpad -> TouchpadScreen(s, fill)
                Tab.Files -> FilesScreen(s, fill)
                Tab.Settings -> SettingsScreen(s, fill) { adding = true }
            }
            // While typing, the room goes to the page.
            if (!WindowInsets.isImeVisible) Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp), Arrangement.SpaceBetween) {
                for (t in Tab.entries) {
                    val on = t == tab
                    Column(
                        Modifier.weight(1f).clip(RoundedCornerShape(18.dp))
                            .background(if (on) p.surface else Color.Transparent)
                            .clickable(role = Role.Tab) { tab = t }.padding(vertical = 8.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Icon(painterResource(t.icon), null, Modifier.size(22.dp), if (on) p.ink else p.muted)
                        Txt(t.label, style = Type.small, color = if (on) p.ink else p.muted, lines = 1)
                    }
                }
            }
        }
        SendSheet(s)
        AnimatedVisibility(
            s.toast != null, Modifier.align(Alignment.TopCenter).statusBarsPadding().padding(16.dp, 4.dp),
            enter = fadeIn(), exit = fadeOut(),
        ) {
            val text = remember { mutableStateOf("") }
            s.toast?.let { text.value = it }
            Txt(
                text.value,
                Modifier.clip(RoundedCornerShape(24.dp)).background(p.ink).padding(horizontal = 22.dp, vertical = 14.dp),
                color = p.ground,
            )
        }
    }
}
