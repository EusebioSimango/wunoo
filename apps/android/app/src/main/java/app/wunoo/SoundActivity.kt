package app.wunoo

import android.Manifest
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.SystemClock
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import app.wunoo.device.Screens
import app.wunoo.ui.Txt
import app.wunoo.ui.Type
import app.wunoo.ui.WunooTheme
import app.wunoo.ui.palette

/** Behind Android's own question, which speaks of recording and does not say what for. */
class SoundActivity : ComponentActivity() {
    private var asked = 0L
    private var answered = false

    private val ask = registerForActivityResult(ActivityResultContracts.RequestPermission()) { yes ->
        // Without a question: it was refused for good, and only the settings can change that.
        if (!yes && SystemClock.elapsedRealtime() - asked < AT_ONCE && !shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO)) {
            Wunoo.toast("Allow the microphone there. That is Android's word for all sound, and Wunoo only takes what this phone plays")
            startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")))
        }
        answer(yes)
        finish()
    }

    private fun answer(yes: Boolean) {
        if (!answered) Screens.soundAnswered(this, intent.getStringExtra("id"), yes)
        answered = true
    }

    override fun onCreate(state: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(state)
        val name = intent.getStringExtra("peer")?.let(Wunoo::nameOf) ?: "the other device"
        setContent {
            WunooTheme {
                val p = palette
                Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = .5f)).statusBarsPadding().padding(12.dp)) {
                    Row(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(24.dp)).background(p.there).padding(18.dp, 16.dp),
                        Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
                    ) {
                        Icon(painterResource(R.drawable.ic_volume), null, Modifier.size(28.dp), p.onThere)
                        Column {
                            Txt("Let $name hear this phone?", style = Type.title, color = p.onThere)
                            Txt("What it plays is then heard there. Android calls that recording, but nothing listens to the microphone.", style = Type.small, color = p.onThere)
                        }
                    }
                }
            }
        }
        if (state != null) return
        asked = SystemClock.elapsedRealtime()
        ask.launch(Manifest.permission.RECORD_AUDIO)
    }

    override fun onDestroy() {
        // Swept away without an answer.
        if (isFinishing) answer(false)
        super.onDestroy()
    }

    companion object {
        /** Nobody reads and answers a question this fast. */
        private const val AT_ONCE = 350L

        fun intent(c: Context, id: String, peer: String): Intent = Intent(c, SoundActivity::class.java).putExtra("id", id).putExtra("peer", peer)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
    }
}
