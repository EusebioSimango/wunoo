package app.wunoo.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import uniffi.wunoo.Hand

/** Keys by their numbers in X11, as in Msg.ScreenKey. */
object Keys {
    val BACK = 0x1008_ff26u
    val HOME = 0x1008_ff18u
    val APPS = 0x1008_ff7fu
    val BACKSPACE = 0xff08u
    val ENTER = 0xff0du

    /** The one that makes this letter. */
    fun of(c: Char): UInt = c.code.toUInt().let { if (it in 0x20u..0x7eu || it in 0xa0u..0xffu) it else 0x0100_0000u or it }
}

private const val SHIFT = 1
private const val CTRL = 2
private const val ALT = 4

/** Of the keys that computers need more than phones. */
val MORE_KEYS = 52.dp

/** The keyboard of this phone, for the other device. [done]: it was put away. */
@Composable
fun Keyboard(hand: Hand, phone: Boolean, modifier: Modifier, done: () -> Unit) {
    val focus = remember { FocusRequester() }
    val ime = WindowInsets.ime
    val density = LocalDensity.current
    // Held for the next key, as fingers on glass can hold nothing.
    var with by remember { mutableIntStateOf(0) }
    val up by remember { derivedStateOf { ime.getBottom(density) > 0 } }
    // Some keyboards float, and cover nothing at the bottom.
    var was by remember { mutableStateOf(false) }
    LaunchedEffect(up) {
        if (up) {
            was = true
        } else if (was) {
            // It is also gone for a moment when this phone is turned.
            delay(700)
            done()
        } else {
            focus.requestFocus()
        }
    }

    fun press(key: UInt) {
        hand.press(key, with.toUByte())
        with = 0
    }

    Column(modifier.imePadding()) {
        // There is nothing to see of it: it shows up on the other device.
        Typing(
            "", Modifier.size(1.dp).alpha(0f).focusRequester(focus), true,
            { t -> if (with == 0) hand.write(t) else t.forEach { press(Keys.of(it)) } }, { press(Keys.BACKSPACE) }, { press(Keys.ENTER) },
        )
        // Computers need more than a phone has.
        if (!phone && (up || !was)) Row(
            Modifier.fillMaxWidth().height(MORE_KEYS).background(Color(0xF20D1022)).horizontalScroll(rememberScrollState()).padding(horizontal = 8.dp, vertical = 6.dp),
            Arrangement.spacedBy(6.dp),
        ) {
            Key("Esc") { press(0xff1bu) }
            Key("Tab") { press(0xff09u) }
            Key("Ctrl", with and CTRL != 0) { with = with xor CTRL }
            Key("Alt", with and ALT != 0) { with = with xor ALT }
            Key("Shift", with and SHIFT != 0) { with = with xor SHIFT }
            Key("←") { press(0xff51u) }
            Key("↑") { press(0xff52u) }
            Key("↓") { press(0xff54u) }
            Key("→") { press(0xff53u) }
            Key("Del") { press(0xffffu) }
        }
    }
}

@Composable
private fun Key(name: String, held: Boolean = false, onClick: () -> Unit) {
    val p = palette
    Box(
        Modifier.clip(RoundedCornerShape(12.dp)).background(if (held) p.there else Color(0xFF272C54))
            .clickable(role = Role.Button, onClick = onClick).defaultMinSize(48.dp, 40.dp).padding(horizontal = 12.dp)
            .semantics { if (held) stateDescription = "held" },
        Alignment.Center,
    ) { Txt(name, style = Type.strong, color = if (held) p.onThere else Color.White, one = true) }
}
