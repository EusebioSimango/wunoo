package app.wunoo

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.SurfaceTexture
import android.os.Bundle
import android.view.Surface
import android.view.TextureView
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import app.wunoo.device.Cameras
import app.wunoo.device.Heat
import app.wunoo.device.Microphones
import app.wunoo.device.Video
import app.wunoo.ui.Pill
import app.wunoo.ui.Round
import app.wunoo.ui.Txt
import app.wunoo.ui.Type
import app.wunoo.ui.WunooTheme
import app.wunoo.ui.palette
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch

/**
 * Lends a camera of this phone if whoever holds it agrees, and shows them what the others see. The
 * microphone goes with it if the same device asks for both.
 */
class CameraActivity : ComponentActivity() {
    /** There was nothing left to ask or to show. A question that comes after that has a page of its own. */
    private var over = false

    private var asked: Asked? = null
    private val may = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        if (!allowed(Manifest.permission.CAMERA)) {
            asked?.refused(say("Allow the camera there, and come back"))
            return@registerForActivityResult
        }
        if (Microphones.asksWithCamera() && !allowed(Manifest.permission.RECORD_AUDIO)) {
            Microphones.refuse()
            Wunoo.toast(say("Only the camera is lent. Android does not let Wunoo use the microphone"))
        }
        lend()
    }

    override fun onCreate(state: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(state)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        window.attributes.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        WindowCompat.getInsetsController(window, window.decorView).apply {
            isAppearanceLightStatusBars = false
            isAppearanceLightNavigationBars = false
        }
        setContent { WunooTheme { Page() } }
        lifecycleScope.launch {
            combine(Cameras.asked, Cameras.lent) { _, _ -> }.collect {
                // The camera is not wanted any more, but the microphone may be.
                if (Cameras.asked.value == null) Microphones.askAlone(this@CameraActivity)
                // As it is now, not as it was a moment ago.
                if (Cameras.asked.value != null || Cameras.lent.value != null) return@collect
                over = true
                finish()
            }
        }
    }

    override fun onDestroy() {
        // Swept away without an answer. What was agreed to goes on.
        if (isFinishing && !over) refuse()
        super.onDestroy()
    }

    private fun allowed(what: String) = ContextCompat.checkSelfPermission(this, what) == PackageManager.PERMISSION_GRANTED

    private fun agree() {
        val needs = listOfNotNull(Manifest.permission.CAMERA, Manifest.permission.RECORD_AUDIO.takeIf { Microphones.asksWithCamera() })
        if (needs.all(::allowed)) return lend()
        asked = Asked(this, Manifest.permission.CAMERA)
        may.launch(needs.toTypedArray())
    }

    /** All that was asked for. The microphone goes first, or it would seem to be left over. */
    private fun lend() {
        if (Microphones.asksWithCamera()) Microphones.agree(this)
        Cameras.agree(this)
    }

    private fun refuse() {
        if (Microphones.asksWithCamera()) Microphones.refuse()
        Cameras.refuse()
    }

    @Composable
    private fun Page() {
        val asked by Cameras.asked.collectAsStateWithLifecycle()
        val lent by Cameras.lent.collectAsStateWithLifecycle()
        val live by Cameras.live.collectAsStateWithLifecycle()
        Box(Modifier.fillMaxSize().background(Night)) {
            // The question comes first, also if another device sees through it now.
            Crossfade(asked, animationSpec = tween(200), label = "question") { a ->
                if (a != null) Question(a) else lent?.let { Lent(it, live) }
            }
        }
    }

    @Composable
    private fun Question(r: Cameras.Request) {
        val p = palette
        val name = Wunoo.nameOf(r.peer)
        var front by remember { mutableStateOf(CameraService.front(this)) }
        val stands by Cameras.asked.collectAsStateWithLifecycle()
        val asks by Microphones.asked.collectAsStateWithLifecycle()
        // Once it is answered, it says the same until it has faded away.
        val hears = remember { arrayOf(asks) }.also { if (stands == r) it[0] = asks }[0]
        val both = hears?.peer == r.peer
        BackHandler { refuse() }
        Column(
            Modifier.fillMaxSize().systemBarsPadding().padding(24.dp),
            Arrangement.spacedBy(10.dp, Alignment.CenterVertically), Alignment.CenterHorizontally,
        ) {
            Box(Modifier.size(76.dp).clip(RoundedCornerShape(24.dp)).background(p.there), Alignment.Center) {
                Icon(painterResource(R.drawable.ic_camera), null, Modifier.size(38.dp), p.onThere)
            }
            Spacer(Modifier.height(8.dp))
            Txt(if (both) say("Lend camera and microphone to {}?", name) else say("Lend this camera to {}?", name), style = Type.display.copy(textAlign = TextAlign.Center), color = Color.White)
            Txt(
                if (both) say("{} wants to use both there. It sees and hears what this {} does until you stop.", hears?.app, mine)
                else if (r.app.isEmpty()) say("It sees what this {} sees until you stop. It hears nothing.", mine)
                else say("{} wants to use it there. It sees what this {} sees until you stop, and hears nothing.", r.app, mine),
                Modifier.widthIn(max = 420.dp), Type.body.copy(textAlign = TextAlign.Center), Pale,
            )
            Spacer(Modifier.height(8.dp))
            Row(Modifier.clip(CircleShape).background(Slate).padding(4.dp)) {
                for ((which, word) in listOf(false to say("Back camera"), true to say("Front camera"))) Pill(
                    word, fill = if (front == which) Color.White else Color.Transparent, ink = if (front == which) Night else Color.White,
                ) {
                    front = which
                    CameraService.setFront(this@CameraActivity, which)
                }
            }
            Spacer(Modifier.height(16.dp))
            Row(Modifier.widthIn(max = 420.dp).fillMaxWidth(), Arrangement.spacedBy(12.dp)) {
                Pill(say("Not now"), Modifier.weight(1f), Slate, Color.White) { refuse() }
                Pill(if (both) say("Lend both") else say("Lend it"), Modifier.weight(1f), p.there, p.onThere) { agree() }
            }
        }
    }

    @Composable
    private fun Lent(r: Cameras.Request, live: Cameras.Live?) {
        // It may stand there for hours. In the dark it stays cool, and the battery lasts.
        var touched by remember { mutableIntStateOf(0) }
        var dark by remember { mutableStateOf(false) }
        LaunchedEffect(touched) {
            dark = false
            delay(DARK_AFTER)
            dark = true
        }
        DisposableEffect(dark) {
            bright(if (dark) .01f else WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE)
            onDispose { bright(WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE) }
        }
        BoxWithConstraints(Modifier.fillMaxSize().systemBarsPadding().padding(12.dp)) {
            val wide = maxWidth > maxHeight
            if (wide) Row(Modifier.fillMaxSize(), Arrangement.spacedBy(16.dp, Alignment.CenterHorizontally), Alignment.CenterVertically) {
                Seen(live, dark, Modifier.weight(1f, fill = false).aspectRatio(16 / 9f, matchHeightConstraintsFirst = true)) { touched++ }
                Column(Modifier.fillMaxHeight(), Arrangement.spacedBy(12.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) { Buttons(r, live) { touched++ } }
            } else Column(Modifier.fillMaxSize(), Arrangement.spacedBy(20.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
                Who(r)
                Seen(live, dark, Modifier.fillMaxWidth().aspectRatio(16 / 9f)) { touched++ }
                Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) { Buttons(r, live) { touched++ } }
                Warm()
            }
            if (wide) Column(Modifier.align(Alignment.TopStart).padding(12.dp), Arrangement.spacedBy(8.dp)) {
                Who(r)
                Warm(Modifier.clip(RoundedCornerShape(16.dp)).background(Night.copy(alpha = .8f)).padding(12.dp, 8.dp))
            }
        }
        // The first tap only brings it back.
        if (dark) Column(
            Modifier.fillMaxSize().background(Color.Black).pointerInput(Unit) { detectTapGestures { touched++ } },
            Arrangement.spacedBy(12.dp, Alignment.CenterVertically), Alignment.CenterHorizontally,
        ) {
            Who(r)
            Txt(say("Tap to see it again"), style = Type.small, color = Pale)
            Warm()
        }
    }

    /** Why the others see less than they could, and what helps. [modifier]: what it takes to read it where it is. */
    @Composable
    private fun Warm(modifier: Modifier = Modifier) {
        val heat by Heat.level.collectAsStateWithLifecycle()
        if (heat >= Heat.HOT) Txt(
            if (Heat.plugged) say("This {} is hot, so it sends fewer pictures. It cools down faster without the cable.", mine) else say("This {} is hot, so it sends fewer pictures until it has cooled down.", mine),
            Modifier.widthIn(max = 320.dp).then(modifier), Type.small.copy(textAlign = TextAlign.Center), Pale,
        )
    }

    @Composable
    private fun Who(r: Cameras.Request) {
        val away by Cameras.away.collectAsStateWithLifecycle()
        val muted by Microphones.muted.collectAsStateWithLifecycle()
        val hears = heardBy(r) && !muted
        val name = Wunoo.nameOf(r.peer)
        val ink = if (away) Color.White else palette.onThere
        Row(
            Modifier.clip(CircleShape).background(if (away) Slate else palette.there).padding(16.dp, 8.dp),
            Arrangement.spacedBy(8.dp), Alignment.CenterVertically,
        ) {
            Icon(painterResource(R.drawable.ic_see), null, Modifier.size(20.dp), ink)
            Txt(if (away) say("Waiting for {}", name) else if (hears) say("{} sees and hears this", name) else say("{} sees this", name), style = Type.strong, color = ink, lines = 1)
        }
    }

    /** The microphone is lent to the same device. */
    @Composable
    private fun heardBy(r: Cameras.Request): Boolean {
        val lent by Microphones.lent.collectAsStateWithLifecycle()
        return lent?.peer == r.peer
    }

    @Composable
    private fun Buttons(r: Cameras.Request, live: Cameras.Live?, onTouch: () -> Unit) {
        val muted by Microphones.muted.collectAsStateWithLifecycle()
        val heard = heardBy(r)
        Round(R.drawable.ic_flip, say("The other camera"), Color.White, large = true, enabled = live != null) {
            onTouch()
            live?.camera?.let {
                CameraService.setFront(this, !it.front)
                it.swap()
            }
        }
        if (heard) Round(if (muted) R.drawable.ic_muted else R.drawable.ic_mic, if (muted) say("Unmute") else say("Mute"), Color.White, large = true) {
            onTouch()
            Microphones.mute(!muted)
        }
        Round(R.drawable.ic_close, say("Stop"), palette.onThere, large = true, solid = palette.there) {
            if (heard) Microphones.stop(this)
            Cameras.stop(this)
        }
    }

    /** What the others see. In the [dark] nobody would see it, so it is not drawn. */
    @Composable
    private fun Seen(live: Cameras.Live?, dark: Boolean, modifier: Modifier, onTouch: () -> Unit) {
        var on by remember { mutableStateOf<Surface?>(null) }
        // One that is gone before the page is must not be told anything any more.
        val now = remember { arrayOfNulls<Video>(1) }
        LaunchedEffect(live, on, dark) {
            now[0] = live?.video
            on?.let { live?.video?.mirrorOn(if (dark) null else it) }
        }
        Box(modifier.clip(RoundedCornerShape(24.dp)).background(Slate)) {
            AndroidView(
                { c ->
                    TextureView(c).apply {
                        surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                            override fun onSurfaceTextureAvailable(t: SurfaceTexture, w: Int, h: Int) {
                                on = Surface(t)
                            }

                            override fun onSurfaceTextureDestroyed(t: SurfaceTexture): Boolean {
                                now[0]?.mirrorOn(null)
                                on?.release()
                                on = null
                                return true
                            }

                            override fun onSurfaceTextureSizeChanged(t: SurfaceTexture, w: Int, h: Int) = Unit
                            override fun onSurfaceTextureUpdated(t: SurfaceTexture) = Unit
                        }
                    }
                },
                Modifier.fillMaxSize().semantics { contentDescription = say("What this camera sees") },
            )
            Box(
                Modifier.fillMaxSize()
                    .pointerInput(live) { detectTransformGestures { _, _, by, _ -> if (by != 1f) live?.camera?.zoom(by) } }
                    .pointerInput(Unit) { detectTapGestures { onTouch() } },
            )
        }
    }

    private fun bright(b: Float) {
        window.attributes = window.attributes.apply { screenBrightness = b }
    }

    companion object {
        private val Night = Color(0xFF0D1022)
        private val Slate = Color(0xFF272C54)
        private val Pale = Color(0xFFC3C8E2)
        private const val DARK_AFTER = 15_000L

        fun intent(c: Context): Intent = Intent(c, CameraActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
}
