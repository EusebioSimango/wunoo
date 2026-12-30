package app.wunoo

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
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
import app.wunoo.ui.Txt
import app.wunoo.ui.Type
import app.wunoo.ui.WunooTheme
import app.wunoo.ui.palette

/** Behind the questions of Android, which speaks of recording and of the screen, and means the sound. */
class AlongActivity : ComponentActivity() {
    private var asked: Asked? = null

    private val sound = registerForActivityResult(ActivityResultContracts.RequestPermission()) { yes ->
        if (yes) return@registerForActivityResult ask()
        asked?.refused(say("Allow the microphone there. That is Android's word for all sound, and Wunoo only takes what this {} plays", mine))
        finish()
    }

    private val screen = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { r ->
        r.data?.takeIf { r.resultCode == RESULT_OK }?.let { AlongService.begin(this, intent.getStringExtra("on"), it) }
        finish()
    }

    private fun ask() {
        val m = getSystemService(MediaProjectionManager::class.java)
        screen.launch(if (Build.VERSION.SDK_INT >= 34) m.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay()) else m.createScreenCaptureIntent())
    }

    override fun onCreate(state: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(state)
        setContent {
            WunooTheme {
                val p = palette
                Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = .5f)).statusBarsPadding().padding(12.dp)) {
                    Row(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(24.dp)).background(p.there).padding(18.dp, 16.dp),
                        Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
                    ) {
                        Icon(painterResource(R.drawable.ic_everywhere), null, Modifier.size(28.dp), p.onThere)
                        Column {
                            Txt(say("Play it on all devices?"), style = Type.title, color = p.onThere)
                            Txt(say("Android asks about the screen, but Wunoo only takes the sound. Nobody sees anything."), style = Type.small, color = p.onThere)
                        }
                    }
                }
            }
        }
        if (state != null) return
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) return ask()
        asked = Asked(this, Manifest.permission.RECORD_AUDIO)
        sound.launch(Manifest.permission.RECORD_AUDIO)
    }

    companion object {
        fun intent(c: Context, on: String?): Intent = Intent(c, AlongActivity::class.java).putExtra("on", on).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
}
