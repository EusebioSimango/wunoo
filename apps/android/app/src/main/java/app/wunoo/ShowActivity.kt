package app.wunoo

import android.content.Context
import android.content.Intent
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.graphics.Color
import androidx.lifecycle.lifecycleScope
import app.wunoo.device.Hands
import app.wunoo.device.Screens
import app.wunoo.ui.Txt
import app.wunoo.ui.Type
import app.wunoo.ui.WunooTheme
import app.wunoo.ui.palette
import kotlinx.coroutines.launch

/** Behind Android's own question, which does not say where the screen will be seen. */
class ShowActivity : ComponentActivity() {
    private var answered = false

    @Deprecated("The newer way cannot take the question back.")
    override fun onActivityResult(request: Int, result: Int, data: Intent?) {
        @Suppress("DEPRECATION") super.onActivityResult(request, result, data)
        if (request != ASK || withdrawn) return
        answered = true
        Screens.answered(data?.takeIf { result == RESULT_OK })
        finish()
    }

    private var withdrawn = false

    override fun onCreate(state: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(state)
        val r = Screens.asked.value ?: return finish()
        val name = Wunoo.nameOf(r.peer)
        setContent {
            WunooTheme {
                val p = palette
                Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = .5f)).statusBarsPadding().padding(12.dp)) {
                    Row(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(24.dp)).background(p.there).padding(18.dp, 16.dp),
                        Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
                    ) {
                        Icon(painterResource(R.drawable.ic_see), null, Modifier.size(28.dp), p.onThere)
                        Column {
                            Txt(say("Show this screen on {}?", name), style = Type.title, color = p.onThere)
                            Txt(if (Hands.on) say("It can be seen and used there, messages too, until you stop.") else say("All of it can be seen there, messages too, until you stop."), style = Type.small, color = p.onThere)
                        }
                    }
                }
            }
        }
        // It was withdrawn, or waited for too long.
        lifecycleScope.launch { Screens.asked.collect {
            if (it?.id == r.id || answered) return@collect
            withdrawn = true
            finishActivity(ASK)
            finish()
        } }
        if (state != null) return
        val m = getSystemService(MediaProjectionManager::class.java)
        @Suppress("DEPRECATION")
        startActivityForResult(
            // One app would do for some, but what is meant here is the screen.
            if (Build.VERSION.SDK_INT >= 34) m.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay())
            else m.createScreenCaptureIntent(),
            ASK,
        )
    }

    override fun onDestroy() {
        // Swept away without an answer.
        if (isFinishing && !answered && !withdrawn) Screens.answered(null)
        super.onDestroy()
    }

    companion object {
        private const val ASK = 1

        fun intent(c: Context, r: Screens.Request): Intent = Intent(c, ShowActivity::class.java).setAction(r.id)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
    }
}
