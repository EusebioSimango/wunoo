package app.wunoo.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.changedToUp
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import app.wunoo.Wunoo
import app.wunoo.WunooState
import app.wunoo.isOnline
import kotlin.math.hypot
import uniffi.wunoo.MouseButton
import uniffi.wunoo.Msg
import uniffi.wunoo.SpecialKey

/** The phone as the computer's touchpad and keyboard. */
@Composable
fun TouchpadScreen(s: WunooState, modifier: Modifier = Modifier) {
    val p = palette
    val haptic = LocalHapticFeedback.current
    val density = LocalDensity.current.density
    val pc = s.computer
    if (pc == null) {
        Column(modifier.fillMaxSize().padding(32.dp), Arrangement.Center) {
            Txt("No computer yet", style = Type.title)
            Txt("Pair one to use this phone as its touchpad and keyboard.", color = p.muted)
        }
        return
    }
    val name = pc.name
    val online = pc.isOnline

    fun click(b: MouseButton) {
        haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
        Wunoo.toComputer(Msg.PointerButton(b, true))
        Wunoo.toComputer(Msg.PointerButton(b, false))
    }

    Column(modifier.fillMaxSize().padding(horizontal = 12.dp), Arrangement.spacedBy(8.dp)) {
        if (s.computers.size > 1) Row(Modifier.horizontalScroll(rememberScrollState()), Arrangement.spacedBy(8.dp)) {
            for (c in s.computers) {
                val on = c.id == pc.id
                Pill(c.name, fill = if (on) p.there else p.surface, ink = if (on) p.onThere else p.ink, enabled = c.isOnline) { Wunoo.select(c.id) }
            }
        }
        Box(
            Modifier.weight(1f).fillMaxWidth().clip(RoundedCornerShape(28.dp)).background(p.there)
                .pointerInput(online) { if (online) gestures(density, haptic::performHapticFeedback, ::click) },
        ) {
            Column(Modifier.align(Alignment.BottomStart).padding(20.dp)) {
                Txt(if (online) "Move the pointer on $name" else "$name is out of reach", style = Type.title, color = p.onThere)
                Txt("Tap to click, two fingers to right-click or scroll. Hold, then move, to drag.", color = p.onThere)
            }
        }
        Row(Modifier.fillMaxWidth().padding(bottom = 4.dp), Arrangement.spacedBy(8.dp)) {
            Keyboard(Modifier.weight(1f), online)
            Pill("Esc", enabled = online) { Wunoo.toComputer(Msg.KeyPress(SpecialKey.ESCAPE)) }
            Pill("Tab", enabled = online) { Wunoo.toComputer(Msg.KeyPress(SpecialKey.TAB)) }
        }
    }
}

private const val TAP_MS = 220
private const val HOLD_MS = 320

private suspend fun androidx.compose.ui.input.pointer.PointerInputScope.gestures(
    density: Float,
    buzz: (HapticFeedbackType) -> Unit,
    click: (MouseButton) -> Unit,
) = awaitEachGesture {
    val first = awaitFirstDown()
    val start = first.uptimeMillis
    var fingers = 1
    var travel = 0f
    var dragging = false
    while (true) {
        val e = awaitPointerEvent()
        val down = e.changes.filter { it.pressed }
        fingers = maxOf(fingers, down.size)
        val time = e.changes.first().uptimeMillis - start
        if (down.isEmpty() || e.changes.all { it.changedToUp() }) {
            when {
                dragging -> Wunoo.toComputer(Msg.PointerButton(MouseButton.LEFT, false))
                time < TAP_MS && travel < 12 * density ->
                    click(if (fingers >= 2) MouseButton.RIGHT else MouseButton.LEFT)
            }
            break
        }
        val sum = down.fold(Offset.Zero) { a, c -> a + c.positionChange() } / down.size.toFloat() / density
        if (sum == Offset.Zero) continue
        if (!dragging && fingers == 1 && travel < 6 * density && time > HOLD_MS) {
            dragging = true
            buzz(HapticFeedbackType.LongPress)
            Wunoo.toComputer(Msg.PointerButton(MouseButton.LEFT, true))
        }
        travel += hypot(sum.x, sum.y) * density
        if (fingers >= 2) {
            Wunoo.toComputer(Msg.Scroll(sum.x * 1.6f, sum.y * 1.6f))
        } else {
            // Slow movements are precise, fast ones cross the screen.
            val speed = hypot(sum.x, sum.y)
            val gain = (1.1f + speed * .12f).coerceAtMost(3.2f)
            Wunoo.toComputer(Msg.PointerMove(sum.x * gain, sum.y * gain))
        }
        e.changes.forEach { it.consume() }
    }
}

/**
 * Sends each edit as it is typed. The field keeps a guard character so that
 * backspace is noticed even when nothing was typed here.
 */
@Composable
private fun Keyboard(modifier: Modifier, enabled: Boolean) {
    val p = palette
    val guard = "\u200B"
    val empty = TextFieldValue(guard, TextRange(1))
    var value by remember { mutableStateOf(empty) }
    BasicTextField(
        value = value,
        onValueChange = { new ->
            val old = value.text
            val same = old.commonPrefixWith(new.text).length
            repeat(old.length - same) { Wunoo.toComputer(Msg.KeyPress(SpecialKey.BACKSPACE)) }
            val added = new.text.substring(same).replace(guard, "")
            if (added.isNotEmpty()) Wunoo.toComputer(Msg.TypeText(added))
            value = if (new.text.isEmpty() || new.text.length > 200) empty else new
        },
        enabled = enabled,
        modifier = modifier,
        textStyle = Type.body.copy(color = p.ink),
        singleLine = true,
        cursorBrush = SolidColor(p.here),
        // Suggestions would rewrite words that are already on the computer.
        keyboardOptions = KeyboardOptions(
            autoCorrectEnabled = false, keyboardType = KeyboardType.Text, imeAction = ImeAction.Send,
        ),
        keyboardActions = KeyboardActions(onSend = {
            Wunoo.toComputer(Msg.KeyPress(SpecialKey.ENTER))
            value = empty
        }),
        decorationBox = { field ->
            Box(
                Modifier.clip(RoundedCornerShape(24.dp)).background(p.surface).padding(horizontal = 18.dp, vertical = 13.dp),
                Alignment.CenterStart,
            ) {
                if (value.text == guard) Txt("Type on the computer", color = p.muted, lines = 1)
                field()
            }
        },
    )
}
