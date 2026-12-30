package app.wunoo

import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalAccessibilityManager
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import app.wunoo.device.AppCalls
import app.wunoo.device.Eyes
import app.wunoo.device.Hurry
import app.wunoo.device.Screens
import app.wunoo.device.Stills
import app.wunoo.ui.Keyboard
import app.wunoo.ui.Keys
import app.wunoo.ui.Pill
import app.wunoo.ui.Round
import app.wunoo.ui.Sight
import app.wunoo.ui.Txt
import app.wunoo.ui.Type
import app.wunoo.ui.WunooTheme
import app.wunoo.ui.kindIcon
import app.wunoo.ui.palette
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.wunoo.DeviceKind

/** The screen of another device, and nothing but that, so that it can be shown in a call. */
class ScreenActivity : ComponentActivity() {
    private var eyes: Eyes? = null
    private val main = Handler(Looper.getMainLooper())
    private val leave = Runnable { Screens.close() }
    private val hurry by lazy { Hurry(this) }

    override fun onCreate(state: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(state)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        window.attributes.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        // Each picture waits until the display draws again. The more often it does the better.
        display?.let { d ->
            val now = d.mode
            d.supportedModes.filter { it.physicalWidth == now.physicalWidth && it.physicalHeight == now.physicalHeight }
                .maxByOrNull { it.refreshRate }?.let { window.attributes.preferredDisplayModeId = it.modeId }
        }
        begin(intent)
    }

    override fun onNewIntent(i: Intent) {
        super.onNewIntent(i)
        setIntent(i)
        begin(i)
    }

    private fun begin(i: Intent) {
        val r = Screens.Request.of(i)
        if (eyes?.id == r.id) return
        // Not for a second time, when Android brings back what was closed.
        if (r.id in used) return finish()
        used += r.id
        if (r.offered) Screens.opened(r)
        val e = Eyes(r.id)
        eyes = e
        Wunoo.watchScreen(r.peer, r.id, e)
        if (!Screens.ask(r)) return Screens.close().also { finish() }
        setContent { WunooTheme { Page(r, e) } }
        lifecycleScope.launch { Screens.seen.collect { if (it?.id != r.id && eyes === e) finish() } }
        lifecycleScope.launch {
            delay(PATIENCE)
            if (e.size.value == null && eyes === e) Screens.close(say("{} did not answer", Wunoo.nameOf(r.peer)))
        }
        // Whoever was asked has forgotten that if the link was gone in between.
        lifecycleScope.launch {
            Wunoo.connected.collect { if (it == r.peer && e.size.value == null && eyes === e) Screens.ask(r) }
        }
    }

    override fun onStart() {
        super.onStart()
        main.removeCallbacks(leave)
        hurry.begin()
    }

    override fun onStop() {
        super.onStop()
        hurry.end()
        // Back soon, or not at all: nobody should be watched for nothing.
        if (!isFinishing) main.postDelayed(leave, 60_000)
    }

    override fun onDestroy() {
        main.removeCallbacks(leave)
        if (isFinishing && Screens.seen.value?.id == eyes?.id) Screens.close()
        super.onDestroy()
    }

    @Composable
    private fun Page(r: Screens.Request, e: Eyes) {
        val size by e.size.collectAsStateWithLifecycle()
        val usable by Screens.usable.collectAsStateWithLifecycle()
        val heard by Screens.heard.collectAsStateWithLifecycle()
        val quiet by e.quiet.collectAsStateWithLifecycle()
        val peer = Wunoo.state.collectAsStateWithLifecycle().value.peers.find { it.id == r.peer }
        val name = peer?.name ?: say("the other device")
        val phone = peer?.kind == DeviceKind.PHONE || peer?.kind == DeviceKind.TABLET
        val call by AppCalls.talking.collectAsStateWithLifecycle()
        val hand = remember(r, usable) { if (usable == true) Wunoo.useScreen(r.peer, r.id) else null }
        val needs = LocalAccessibilityManager.current
        var bar by remember { mutableStateOf(true) }
        var typing by remember { mutableStateOf(false) }
        var asked by remember { mutableStateOf(false) }
        var kept by remember { mutableStateOf<Stills.Kept?>(null) }
        val flash = remember { Animatable(0f) }
        val scope = rememberCoroutineScope()
        fun keep() {
            scope.launch {
                // As a camera does, so that one knows which moment it was.
                launch {
                    flash.snapTo(.8f)
                    flash.animateTo(0f, tween(420))
                }
                kept = null
                kept = e.shownOn?.let { Stills.keep(this@ScreenActivity, it, size ?: return@launch, name, r.camera) }
                if (kept == null) Wunoo.toast(say("The picture could not be kept"))
            }
        }
        LaunchedEffect(kept) {
            if (kept == null) return@LaunchedEffect
            delay(needs?.calculateRecommendedTimeoutMillis(5000, containsIcons = false, containsControls = true) ?: 5000)
            kept = null
        }
        // On phones a finger does what it always does.
        val hint = remember(hand) { hand != null && !phone && Screens.isNew(this) }
        val p = palette
        // A phone has something to go back to, and there is a button here to leave it.
        BackHandler {
            if (hand != null && phone) {
                hand.press(Keys.BACK, 0u)
                bar = true
            } else Screens.close()
        }
        LaunchedEffect(hand) {
            if (hand == null) typing = false else bar = true
        }
        LaunchedEffect(size, typing) {
            val (wide, high) = size ?: return@LaunchedEffect
            // The way that screen is held, so that it is as large as can be. Above the keyboard
            // there is more room for a wide one if this phone is held upright.
            requestedOrientation = when {
                wide <= high -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
                typing -> ActivityInfo.SCREEN_ORIENTATION_SENSOR
                else -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
            }
        }
        LaunchedEffect(bar, size, hand, call) {
            WindowCompat.getInsetsController(window, window.decorView).apply {
                // Light on the dark around the picture, whatever the theme.
                isAppearanceLightStatusBars = false
                isAppearanceLightNavigationBars = false
                systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                if (size == null || bar) show(WindowInsetsCompat.Type.systemBars()) else hide(WindowInsetsCompat.Type.systemBars())
            }
            if (bar && size != null) {
                val time = if (call == null && !hint) 3000L else 8000L
                // Whoever needs longer for such things has told Android so.
                delay(needs?.calculateRecommendedTimeoutMillis(time, containsIcons = true, containsControls = true) ?: time)
                bar = false
            }
        }
        Box(Modifier.fillMaxSize().background(Night)) {
            size?.let {
                val label = if (r.camera) say("{}'s camera", name) else say("{}'s screen", name)
                Sight(it, e, label, hand, phone, peer?.kind == DeviceKind.PHONE, { bar = false }, { bar = !bar })
            }
            if (size == null) Column(
                Modifier.align(Alignment.Center).padding(32.dp), Arrangement.spacedBy(8.dp), Alignment.CenterHorizontally,
            ) {
                Box(Modifier.size(76.dp).clip(RoundedCornerShape(24.dp)).background(p.there), Alignment.Center) {
                    Icon(painterResource(if (r.camera) R.drawable.ic_camera else kindIcon(peer?.kind ?: DeviceKind.DESKTOP)), null, Modifier.size(38.dp), p.onThere)
                }
                Spacer(Modifier.height(8.dp))
                Txt(say("Waiting for {}", name), style = Type.title.copy(textAlign = TextAlign.Center), color = Color.White)
                if (!r.offered) Txt(if (r.camera) say("Agree there to see through its camera.") else say("Agree there to see its screen here."), style = Type.body.copy(textAlign = TextAlign.Center), color = Color(0xFFC3C8E2))
                Spacer(Modifier.height(8.dp))
                Pill(say("Cancel"), fill = Slate, ink = Color.White) { Screens.close() }
            }
            // What is seen is old, so nothing can be done on it.
            AnimatedVisibility(quiet && size != null, Modifier.fillMaxSize(), enter = fadeIn(), exit = fadeOut()) {
                Column(
                    Modifier.fillMaxSize().background(Night.copy(alpha = .72f)).pointerInput(Unit) { detectTapGestures { bar = !bar } }.padding(32.dp),
                    Arrangement.spacedBy(8.dp, Alignment.CenterVertically), Alignment.CenterHorizontally,
                ) {
                    Txt(say("{} is out of reach", name), style = Type.title.copy(textAlign = TextAlign.Center), color = Color.White)
                    Txt(say("It goes on by itself as soon as the link is back."), style = Type.body.copy(textAlign = TextAlign.Center), color = Color(0xFFC3C8E2))
                }
            }
            Box(Modifier.fillMaxSize().drawBehind { if (flash.value > 0) drawRect(Color.White, alpha = flash.value) })
            AnimatedVisibility(
                kept != null, Modifier.align(Alignment.TopStart).statusBarsPadding().padding(16.dp),
                enter = slideInVertically { -it / 2 } + fadeIn(), exit = slideOutVertically { -it / 2 } + fadeOut(),
            ) {
                // Still to be seen while it goes.
                val k = remember { kept } ?: return@AnimatedVisibility
                Row(
                    Modifier.clip(RoundedCornerShape(24.dp)).background(p.there)
                        .clickable(role = Role.Button) { open(k) }.padding(8.dp).padding(end = 12.dp),
                    Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
                ) {
                    val wide = (64f * k.look.width / k.look.height).coerceIn(40f, 114f)
                    Image(k.look, null, Modifier.size(wide.dp, 64.dp).clip(RoundedCornerShape(16.dp)), contentScale = ContentScale.Crop)
                    Column {
                        Txt(say("Picture kept"), style = Type.strong, color = p.onThere)
                        Txt(say("In your photos. Tap to open it"), style = Type.small, color = p.onThere)
                    }
                }
            }
            if (typing && hand != null) Keyboard(hand, phone, Modifier.align(Alignment.BottomCenter)) { typing = false }
            if (hand != null && !bar) Mark(Modifier.align(Alignment.CenterEnd)) {
                typing = false
                bar = true
            }
            AnimatedVisibility(
                size != null && bar && !typing, Modifier.align(Alignment.BottomCenter).navigationBarsPadding().padding(16.dp),
                enter = slideInVertically { it / 2 } + fadeIn(), exit = slideOutVertically { it / 2 } + fadeOut(),
            ) {
                val two = hand != null && phone
                val ask = usable == false && !asked
                Column(Modifier.widthIn(max = 460.dp).clip(RoundedCornerShape(28.dp)).background(p.there).padding(4.dp)) {
                    Row(Modifier.padding(start = 16.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
                        Txt(name, Modifier.weight(1f, fill = two || hint || ask || call != null), Type.strong, p.onThere, 1)
                        if (!two) Sound(heard, r.camera, p.onThere)
                        if (!two) Round(R.drawable.ic_keep, say("Keep a picture"), p.onThere) { keep() }
                        if (hand != null && !two) Round(R.drawable.ic_keys, say("Type"), p.onThere) { typing = true }
                        Round(R.drawable.ic_close, say("Stop looking"), p.onThere) { Screens.close() }
                    }
                    if (ask || call != null) Row(Modifier.padding(start = 12.dp, end = 12.dp, bottom = 8.dp), Arrangement.spacedBy(8.dp)) {
                        // Their app shares what this phone shows, and that is this.
                        call?.let { Pill(say("Show in {}", it), fill = p.onThere, ink = p.there, icon = R.drawable.ic_show) { showIn(it) } }
                        if (ask) Pill(say("Use it from here"), fill = p.onThere.copy(alpha = .12f), ink = p.onThere, icon = R.drawable.ic_touch) {
                            asked = true
                            Screens.askHands()
                        }
                    }
                    if (two) Row(Modifier.fillMaxWidth(), Arrangement.SpaceEvenly) {
                        Round(R.drawable.ic_back, say("Back"), p.onThere) { hand.press(Keys.BACK, 0u) }
                        Round(R.drawable.ic_home, say("Home"), p.onThere) { hand.press(Keys.HOME, 0u) }
                        Round(R.drawable.ic_apps, say("Open apps"), p.onThere) { hand.press(Keys.APPS, 0u) }
                        Sound(heard, r.camera, p.onThere)
                        Round(R.drawable.ic_keep, say("Keep a picture"), p.onThere) { keep() }
                        Round(R.drawable.ic_keys, say("Type"), p.onThere) { typing = true }
                    }
                    if (hint) Txt(
                        say("Tap to click. Hold first for a right click, or to drag. Two fingers bring it closer."),
                        Modifier.padding(start = 16.dp, end = 16.dp, bottom = 12.dp), Type.small, p.onThere,
                    )
                }
            }
        }
    }

    /** Where the other device is heard: here, or there. */
    @Composable
    private fun Sound(heard: Boolean?, camera: Boolean, ink: Color) {
        if (heard != null) Round(if (heard) R.drawable.ic_volume else R.drawable.ic_mute, if (!heard) say("Hear it here") else if (camera) say("Hear it no longer") else say("Hear it there again"), ink) {
            Screens.wantsSound(this, !heard)
        }
    }

    /**
     * Opens the bar, as a tap anywhere else is meant for the other device. It can be moved along
     * the edge, if it covers something.
     */
    @Composable
    private fun Mark(modifier: Modifier, onClick: () -> Unit) {
        val high = LocalView.current.height
        // Not where some phones have their camera, when they are held on their side.
        var y by rememberSaveable { mutableFloatStateOf(-.18f) }
        val pull = rememberDraggableState { y = (y + it / high.coerceAtLeast(1)).coerceIn(-.42f, .42f) }
        Box(
            modifier.offset { IntOffset(0, (y * high).roundToInt()) }.size(28.dp, 92.dp)
                .draggable(pull, Orientation.Vertical)
                .clickable(remember { MutableInteractionSource() }, null, onClickLabel = say("Show the buttons"), role = Role.Button, onClick = onClick)
                .semantics { contentDescription = say("Buttons") },
            Alignment.CenterEnd,
        ) {
            Box(Modifier.padding(end = 3.dp).size(6.dp, 60.dp).clip(CircleShape).background(palette.there).border(1.dp, Night.copy(alpha = .35f), CircleShape))
        }
    }

    private fun open(k: Stills.Kept) {
        val i = Intent(Intent.ACTION_VIEW).setDataAndType(k.at, contentResolver.getType(k.at)).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        runCatching { startActivity(i) }.onFailure { Wunoo.toast(say("No app here shows pictures")) }
    }

    private fun showIn(app: String) {
        AppCalls.open(this)
        Wunoo.toast(say("Share the screen in {}, then come back to Wunoo", app))
    }

    companion object {
        private val Night = Color(0xFF0D1022)
        private val Slate = Color(0xFF272C54)
        private const val PATIENCE = 70_000L
        private val used = mutableSetOf<String>()

        fun intent(c: Context, r: Screens.Request): Intent =
            r.into(Intent(c, ScreenActivity::class.java)).setAction(r.id).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
}
