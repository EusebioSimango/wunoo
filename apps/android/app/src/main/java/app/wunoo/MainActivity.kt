package app.wunoo

import android.app.ActivityOptions
import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.unit.LayoutDirection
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
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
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
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import app.wunoo.device.AppCalls
import app.wunoo.device.Opener
import app.wunoo.device.Screens
import app.wunoo.ui.FilesScreen
import app.wunoo.ui.Air
import app.wunoo.ui.Ambient
import app.wunoo.ui.Flights
import app.wunoo.ui.LocalAir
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
        // They come back from the settings of Android with it, or without.
        Wunoo.share()
        LinkService.update(this)
        // In a call they are to see that screen, and whoever comes back wants to show it.
        if (AppCalls.talking.value != null) Screens.seen.value?.let { startActivity(ScreenActivity.intent(this, it)) }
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
    var missing by remember { mutableIntStateOf(missingAbilities(context)) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { missing = missingAbilities(context) }

    if (adding && s.paired.any { it.id == s.selected } && !s.pairing && s.code == null && s.toast?.startsWith("Paired") == true) {
        adding = false
    }
    BackHandler(adding || tab != Tab.Now) { if (adding) adding = false else tab = Tab.Now }

    val air = remember { Air() }
    val life = LocalLifecycleOwner.current
    LaunchedEffect(air, life) {
        // What nobody saw is not shown later.
        life.repeatOnLifecycle(Lifecycle.State.STARTED) { Wunoo.crossings.collect(air::begin) }
    }
    val view = LocalView.current
    DisposableEffect(air, view) {
        Opener.opening = { peer ->
            air.coming(peer)?.let { ActivityOptions.makeScaleUpAnimation(view, it.left.toInt(), it.top.toInt(), it.width.toInt(), it.height.toInt()).toBundle() }
        }
        onDispose { Opener.opening = null }
    }

    CompositionLocalProvider(LocalAir provides air) { Ambient(tintsOf(s)) {
        // Again, for what it changed.
        val p = palette
        Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding().imePadding()) {
            // Otherwise it would seem for a moment as if all devices were forgotten.
            if (!s.known) return@Column
            if (s.paired.isEmpty() || adding || s.code != null) {
                PairScreen(s, onCancel = if (adding) ({ adding = false }) else null)
                return@Column
            }
            // Pages come from the side they are on in the bar below.
            AnimatedContent(
                tab, Modifier.weight(1f).padding(top = 8.dp), label = "page",
                transitionSpec = {
                    val side = if (targetState > initialState) 1 else -1
                    (slideInHorizontally(tween(240)) { it / 10 * side } + fadeIn(tween(200, 40))) togetherWith
                        (slideOutHorizontally(tween(200)) { -it / 14 * side } + fadeOut(tween(110)))
                },
            ) { page -> Column(Modifier.fillMaxSize()) {
            val fill = Modifier.weight(1f)
            when (page) {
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
            } }
            // While typing, the room goes to the page.
            if (!WindowInsets.isImeVisible) {
                val at by animateFloatAsState(tab.ordinal.toFloat(), tween(240), label = "tab")
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp).drawBehind {
                        // Under the page one is on. It goes along when that changes.
                        val w = size.width / Tab.entries.size
                        val x = if (layoutDirection == LayoutDirection.Rtl) size.width - w * (at + 1) else w * at
                        drawRoundRect(p.surface, Offset(x, 0f), Size(w, size.height), CornerRadius(18.dp.toPx()))
                    },
                    Arrangement.SpaceBetween,
                ) {
                for (t in Tab.entries) {
                    val on = t == tab
                    Column(
                        Modifier.weight(1f).clip(RoundedCornerShape(18.dp))
                            .clickable(role = Role.Tab) { tab = t }.padding(vertical = 8.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Icon(painterResource(t.icon), null, Modifier.size(22.dp), if (on) p.ink else p.muted)
                        Txt(t.label, style = Type.small, color = if (on) p.ink else p.muted, lines = 1)
                    }
                }
                }
            }
        }
        SendSheet(s)
        Flights(air)
        AnimatedVisibility(
            s.toast != null, Modifier.align(Alignment.TopCenter).statusBarsPadding().padding(16.dp, 4.dp),
            enter = slideInVertically { -it } + fadeIn(), exit = slideOutVertically { -it } + fadeOut(),
        ) {
            val text = remember { mutableStateOf("") }
            s.toast?.let { text.value = it }
            Txt(
                text.value,
                Modifier.clip(RoundedCornerShape(24.dp)).background(p.ink).padding(horizontal = 22.dp, vertical = 14.dp),
                color = p.ground,
            )
        }
    } }
}
