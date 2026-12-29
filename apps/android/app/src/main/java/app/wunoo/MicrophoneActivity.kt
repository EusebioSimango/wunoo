package app.wunoo

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import app.wunoo.device.Microphones
import app.wunoo.device.Notices
import app.wunoo.ui.Pill
import app.wunoo.ui.Txt
import app.wunoo.ui.Type
import app.wunoo.ui.WunooTheme
import app.wunoo.ui.palette
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch

/** Asks whether another device may hear through this phone. Later it says that it does, for whoever looks. */
class MicrophoneActivity : ComponentActivity() {
    /** There was nothing left to ask or to say. */
    private var over = false

    /** Opened to see how it is, and not only to answer. */
    private var stays by mutableStateOf(false)

    private var asked: Asked? = null
    private val may = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        if (it) Microphones.agree(this) else asked?.refused(say("Allow the microphone there, and come back"))
    }

    override fun onCreate(state: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(state)
        onNewIntent(intent)
        setContent { WunooTheme { Page() } }
        lifecycleScope.launch {
            combine(Microphones.asked, Microphones.lent) { _, _ -> }.collect {
                if (Microphones.asked.value != null || stays && Microphones.lent.value != null) return@collect
                over = true
                finish()
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        stays = stays || intent.getBooleanExtra(STAYS, false)
        Notices.cancelScreen(this)
    }

    override fun onDestroy() {
        // Swept away without an answer. What was agreed to goes on.
        if (isFinishing && !over) Microphones.refuse()
        super.onDestroy()
    }

    private fun agree() {
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) Microphones.agree(this)
        else {
            asked = Asked(this, Manifest.permission.RECORD_AUDIO)
            may.launch(Manifest.permission.RECORD_AUDIO)
        }
    }

    @Composable
    private fun Page() {
        val asked by Microphones.asked.collectAsStateWithLifecycle()
        val lent by Microphones.lent.collectAsStateWithLifecycle()
        BackHandler(asked != null) { Microphones.refuse() }
        Box(
            Modifier.fillMaxSize().background(Color.Black.copy(alpha = .5f)).navigationBarsPadding().padding(12.dp)
                .pointerInput(Unit) { detectTapGestures { if (Microphones.asked.value == null) finish() } },
            Alignment.BottomCenter,
        ) {
            Crossfade(asked, animationSpec = tween(200), label = "question") { a ->
                if (a != null) Question(a) else if (stays) lent?.let { Lent(it) }
            }
        }
    }

    @Composable
    private fun Question(r: Microphones.Request) {
        val p = palette
        Sheet(R.drawable.ic_mic, say("Lend this microphone to {}?", Wunoo.nameOf(r.peer)), say("{} wants to use it there, and hears what this {} hears until you stop.", r.app, mine)) {
            Pill(say("Not now"), Modifier.weight(1f), p.onThere.copy(alpha = .12f), p.onThere) { Microphones.refuse() }
            Pill(say("Lend it"), Modifier.weight(1f), p.onThere, p.there) { agree() }
        }
    }

    @Composable
    private fun Lent(r: Microphones.Request) {
        val p = palette
        val name = Wunoo.nameOf(r.peer)
        val muted by Microphones.muted.collectAsStateWithLifecycle()
        val silent by Microphones.silent.collectAsStateWithLifecycle()
        val away by Microphones.away.collectAsStateWithLifecycle()
        val (title, text) = when {
            away -> say("Waiting for {}", name) to say("It hears this microphone again when it is back.")
            muted -> say("{} hears nothing", name) to say("You have muted this microphone.")
            silent -> say("{} hears nothing", name) to say("Another app has the microphone for now.")
            else -> say("{} hears through this microphone", name) to say("{} uses it there, until you stop.", r.app)
        }
        Sheet(if (muted || silent) R.drawable.ic_muted else R.drawable.ic_mic, title, text, loud = true) {
            Pill(if (muted) say("Unmute") else say("Mute"), Modifier.weight(1f), p.onThere.copy(alpha = .12f), p.onThere) { Microphones.mute(!muted) }
            Pill(say("Stop"), Modifier.weight(1f), p.onThere, p.there) { Microphones.stop(this@MicrophoneActivity) }
        }
    }

    /** [loud]: shows how loud it is. */
    @Composable
    private fun Sheet(icon: Int, title: String, text: String, loud: Boolean = false, buttons: @Composable RowScope.() -> Unit) {
        val p = palette
        Column(
            Modifier.widthIn(max = 460.dp).fillMaxWidth().clip(RoundedCornerShape(28.dp)).background(p.there).pointerInput(Unit) { detectTapGestures { } }.padding(20.dp),
            Arrangement.spacedBy(16.dp),
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                if (loud) Loud(icon) else Icon(painterResource(icon), null, Modifier.size(28.dp), p.onThere)
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Txt(title, style = Type.title, color = p.onThere)
                    Txt(text, style = Type.small, color = p.onThere)
                }
            }
            Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(10.dp), content = buttons)
        }
    }

    @Composable
    private fun Loud(icon: Int) {
        val ink = palette.onThere
        val now by Microphones.level.collectAsStateWithLifecycle()
        val level by animateFloatAsState(now, tween(90), label = "level")
        Box(Modifier.drawBehind { drawCircle(ink.copy(alpha = .16f), (14 + 12 * level).dp.toPx()) }) {
            Icon(painterResource(icon), null, Modifier.size(28.dp).padding(3.dp), ink)
        }
    }

    companion object {
        private const val STAYS = "stays"

        fun intent(c: Context): Intent = Intent(c, MicrophoneActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

        /** To see how it is, and to end it. */
        fun look(c: Context): Intent = intent(c).putExtra(STAYS, true)
    }
}
