package app.wunoo

import android.content.Context
import android.content.Intent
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
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import app.wunoo.device.Hands
import app.wunoo.device.Notices
import app.wunoo.device.Visits
import app.wunoo.ui.Pill
import app.wunoo.ui.Txt
import app.wunoo.ui.Type
import app.wunoo.ui.WunooTheme
import app.wunoo.ui.palette

/** Asks, once for each computer, whether its pointer may come to this phone. */
class VisitActivity : ComponentActivity() {
    override fun onCreate(state: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(state)
        val peer = intent.getStringExtra("peer") ?: return finish()
        asks = peer
        val name = Wunoo.nameOf(peer)
        Notices.cancelScreen(this)
        setContent {
            WunooTheme {
                val p = palette
                Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = .5f)).navigationBarsPadding().padding(12.dp), Alignment.BottomCenter) {
                    Column(
                        Modifier.widthIn(max = 460.dp).fillMaxWidth().clip(RoundedCornerShape(28.dp)).background(p.there).padding(20.dp),
                        Arrangement.spacedBy(16.dp),
                    ) {
                        Row(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                            Icon(painterResource(R.drawable.ic_pointer), null, Modifier.size(28.dp), p.onThere)
                            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Txt(say("Let the pointer of {} come here?", name), style = Type.title, color = p.onThere)
                                Txt(
                                    say("Pushed over the edge of its screen, it goes on to this {}, and mouse and keyboard work here. Nothing of this screen is seen there.", mine),
                                    style = Type.small, color = p.onThere,
                                )
                            }
                        }
                        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(10.dp)) {
                            Pill(say("Not now"), Modifier.weight(1f), p.onThere.copy(alpha = .12f), p.onThere) { finish() }
                            Pill(say("Let it come"), Modifier.weight(1f), p.onThere, p.there) { yes(peer) }
                        }
                    }
                }
            }
        }
    }

    override fun onDestroy() {
        // Another one may have taken its place.
        if (isFinishing) asks = null
        super.onDestroy()
    }

    private fun yes(peer: String) {
        Visits.allow(this, peer, true)
        if (Hands.on) Wunoo.toast(say("Now push the pointer over the edge of the other screen"))
        else startActivity(HandsActivity.intent(this, peer, true))
        finish()
    }

    companion object {
        /** The computer it asks for now. */
        var asks: String? = null
            private set

        fun intent(c: Context, peer: String): Intent = Intent(c, VisitActivity::class.java).putExtra("peer", peer)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
    }
}
