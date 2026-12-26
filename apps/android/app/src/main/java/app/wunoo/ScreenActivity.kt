package app.wunoo

import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.round
import androidx.compose.ui.unit.toIntSize
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import app.wunoo.device.AppCalls
import app.wunoo.device.Eyes
import app.wunoo.device.Hurry
import app.wunoo.device.Screens
import app.wunoo.ui.Pill
import app.wunoo.ui.Round
import app.wunoo.ui.Txt
import app.wunoo.ui.Type
import app.wunoo.ui.WunooTheme
import app.wunoo.ui.kindIcon
import app.wunoo.ui.palette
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
            e.size.collect { s ->
                s ?: return@collect
                // The way that screen is held, so that it is as large as can be.
                requestedOrientation = if (s.first > s.second) ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                else ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
            }
        }
        lifecycleScope.launch {
            delay(PATIENCE)
            if (e.size.value == null && eyes === e) Screens.close("${Wunoo.nameOf(r.peer)} did not answer")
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
        val peer = Wunoo.state.collectAsStateWithLifecycle().value.peers.find { it.id == r.peer }
        val name = peer?.name ?: "the other device"
        val call by AppCalls.talking.collectAsStateWithLifecycle()
        var bar by remember { mutableStateOf(true) }
        val p = palette
        BackHandler { Screens.close() }
        LaunchedEffect(bar, size) {
            WindowCompat.getInsetsController(window, window.decorView).apply {
                // Light on the dark around the picture, whatever the theme.
                isAppearanceLightStatusBars = false
                isAppearanceLightNavigationBars = false
                systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                if (size == null || bar) show(WindowInsetsCompat.Type.systemBars()) else hide(WindowInsetsCompat.Type.systemBars())
            }
            if (bar && size != null) {
                delay(if (call == null) 3000 else 8000)
                bar = false
            }
        }
        Box(Modifier.fillMaxSize().background(Night)) {
            size?.let { Picture(it, e, if (r.camera) "$name's camera" else "$name's screen") { bar = !bar } }
            if (size == null) Column(
                Modifier.align(Alignment.Center).padding(32.dp), Arrangement.spacedBy(8.dp), Alignment.CenterHorizontally,
            ) {
                Box(Modifier.size(76.dp).clip(RoundedCornerShape(24.dp)).background(p.there), Alignment.Center) {
                    Icon(painterResource(if (r.camera) R.drawable.ic_camera else kindIcon(peer?.kind ?: DeviceKind.DESKTOP)), null, Modifier.size(38.dp), p.onThere)
                }
                Spacer(Modifier.height(8.dp))
                Txt("Waiting for $name", style = Type.title.copy(textAlign = TextAlign.Center), color = Color.White)
                if (!r.offered) Txt(if (r.camera) "Agree there to see through its camera." else "Agree there to see its screen here.", style = Type.body.copy(textAlign = TextAlign.Center), color = Color(0xFFC3C8E2))
                Spacer(Modifier.height(8.dp))
                Pill("Cancel", fill = Color(0xFF272C54), ink = Color.White) { Screens.close() }
            }
            AnimatedVisibility(
                size != null && bar, Modifier.align(Alignment.BottomCenter).navigationBarsPadding().padding(16.dp),
                enter = slideInVertically { it / 2 } + fadeIn(), exit = slideOutVertically { it / 2 } + fadeOut(),
            ) {
                Row(
                    Modifier.clip(CircleShape).background(p.there).padding(start = 20.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                    Arrangement.spacedBy(8.dp), Alignment.CenterVertically,
                ) {
                    Txt(name, Modifier.weight(1f, fill = false), Type.strong, p.onThere, 1)
                    // Their app shares what this phone shows, and that is this.
                    call?.let { Pill("Show in $it", fill = p.onThere, ink = p.there, icon = R.drawable.ic_show) { showIn(it) } }
                    Round(R.drawable.ic_close, "Stop looking", p.onThere) { Screens.close() }
                }
            }
        }
    }

    private fun showIn(app: String) {
        AppCalls.open(this)
        Wunoo.toast("Share the screen in $app, then come back to Wunoo")
    }

    @Composable
    private fun Picture(size: Pair<Int, Int>, e: Eyes, label: String, onTap: () -> Unit) {
        // A computer has more on it than fits a hand: two fingers bring it closer.
        var zoom by remember(size) { mutableFloatStateOf(1f) }
        var at by remember(size) { mutableStateOf(Offset.Zero) }
        BoxWithConstraints(Modifier.fillMaxSize(), Alignment.Center) {
            val (w, h) = constraints.maxWidth.toFloat() to constraints.maxHeight.toFloat()
            val scale = minOf(w / size.first, h / size.second)
            val (pw, ph) = size.first * scale to size.second * scale
            fun inside(o: Offset, z: Float): Offset {
                val (x, y) = maxOf(0f, (pw * z - w) / 2) to maxOf(0f, (ph * z - h) / 2)
                return Offset(o.x.coerceIn(-x, x), o.y.coerceIn(-y, y))
            }
            AndroidView(
                { c ->
                    SurfaceView(c).apply {
                        holder.addCallback(object : SurfaceHolder.Callback {
                            override fun surfaceCreated(h: SurfaceHolder) = e.on(h.surface)
                            override fun surfaceChanged(h: SurfaceHolder, f: Int, w: Int, i: Int) = Unit
                            override fun surfaceDestroyed(h: SurfaceHolder) = e.on(null)
                        })
                    }
                },
                with(LocalDensity.current) { Modifier.size(pw.toDp(), ph.toDp()) }.semantics { contentDescription = label },
            ) {
                it.scaleX = zoom
                it.scaleY = zoom
                it.translationX = at.x
                it.translationY = at.y
            }
            Canvas(Modifier.fillMaxSize()) {
                val o = e.pointer ?: return@Canvas
                // As large as it is there, but never too small to be found.
                val by = maxOf(scale * zoom, .7.dp.toPx())
                val tip = center + at + Offset((o.x - .5f) * pw, (o.y - .5f) * ph) * zoom
                val image = o.shape.image
                drawImage(
                    image, dstOffset = (tip - o.shape.tip * by).round(),
                    dstSize = (Size(image.width.toFloat(), image.height.toFloat()) * by).toIntSize(),
                    filterQuality = FilterQuality.Medium,
                )
            }
            Box(
                Modifier.fillMaxSize()
                    .pointerInput(size, w, h) {
                        detectTransformGestures { middle, pan, by, _ ->
                            val z = (zoom * by).coerceIn(1f, 6f)
                            // What is between the fingers stays there.
                            val from = middle - Offset(w / 2, h / 2)
                            at = inside(from - (from - at) * (z / zoom) + pan, z)
                            zoom = z
                        }
                    }
                    .pointerInput(size, w, h) {
                        detectTapGestures(
                            onDoubleTap = { t ->
                                val z = if (zoom > 1f) 1f else 2.5f
                                val from = t - Offset(w / 2, h / 2)
                                at = if (z == 1f) Offset.Zero else inside(from - from * z, z)
                                zoom = z
                            },
                            onTap = { onTap() },
                        )
                    },
            )
        }
    }

    companion object {
        private val Night = Color(0xFF0D1022)
        private const val PATIENCE = 70_000L
        private val used = mutableSetOf<String>()

        fun intent(c: Context, r: Screens.Request): Intent =
            r.into(Intent(c, ScreenActivity::class.java)).setAction(r.id).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
}
