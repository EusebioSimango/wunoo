package app.wunoo.ui

import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.wunoo.R

/**
 * Colour says where things are. Cobalt is this phone, marigold is the computer;
 * neither is ever used as decoration. The desktop app follows the same rule.
 */
@Immutable
data class Palette(
    val ground: Color,
    val surface: Color,
    val raised: Color,
    val ink: Color,
    val muted: Color,
    val line: Color,
    val here: Color,
    val onHere: Color,
    val there: Color,
    val onThere: Color,
    val danger: Color,
)

private val Light = Palette(
    ground = Color(0xFFE8EBF4), surface = Color.White, raised = Color(0xFFF3F5FB), ink = Color(0xFF171B33),
    muted = Color(0xFF565C7B), line = Color(0xFFD3D8E8), here = Color(0xFF2B47D9), onHere = Color.White,
    there = Color(0xFFFFB524), onThere = Color(0xFF2A1C00), danger = Color(0xFFB8243F),
)
private val Dark = Palette(
    ground = Color(0xFF12152A), surface = Color(0xFF1C2040), raised = Color(0xFF272C54), ink = Color(0xFFEDEFFA),
    muted = Color(0xFFA3AACC), line = Color(0xFF2F3560), here = Color(0xFF4A64F0), onHere = Color.White,
    there = Color(0xFFFFBE45), onThere = Color(0xFF2A1C00), danger = Color(0xFFFF7D90),
)

val LocalPalette = compositionLocalOf { Light }
val palette @Composable get() = LocalPalette.current

private val Familjen = FontFamily(
    Font(R.font.familjen_regular, FontWeight.Normal),
    Font(R.font.familjen_medium, FontWeight.Medium),
    Font(R.font.familjen_semibold, FontWeight.SemiBold),
    Font(R.font.familjen_bold, FontWeight.Bold),
)

object Type {
    val display = TextStyle(fontFamily = Familjen, fontSize = 28.sp, lineHeight = 32.sp, fontWeight = FontWeight.Bold)
    val title = TextStyle(fontFamily = Familjen, fontSize = 20.sp, lineHeight = 25.sp, fontWeight = FontWeight.Bold)
    val body = TextStyle(fontFamily = Familjen, fontSize = 16.sp, lineHeight = 22.sp)
    val strong = body.copy(fontWeight = FontWeight.SemiBold)
    val small = TextStyle(fontFamily = Familjen, fontSize = 14.sp, lineHeight = 19.sp)
}

@Composable
fun WunooTheme(content: @Composable () -> Unit) {
    val p = if (isSystemInDarkTheme()) Dark else Light
    val scheme = (if (isSystemInDarkTheme()) darkColorScheme() else lightColorScheme()).copy(
        primary = p.here, onPrimary = p.onHere, background = p.ground, surface = p.surface, onSurface = p.ink,
        surfaceVariant = p.raised, outline = p.line, error = p.danger,
    )
    MaterialTheme(colorScheme = scheme) {
        CompositionLocalProvider(LocalPalette provides p, LocalTextStyle provides Type.body, content = content)
    }
}

@Composable
fun Txt(
    text: String,
    modifier: Modifier = Modifier,
    style: TextStyle = Type.body,
    color: Color = palette.ink,
    lines: Int = Int.MAX_VALUE,
) = Text(text, modifier, color = color, style = style, maxLines = lines, overflow = TextOverflow.Ellipsis)

@Composable
fun Pill(
    text: String,
    modifier: Modifier = Modifier,
    fill: Color = palette.raised,
    ink: Color = palette.ink,
    icon: Int? = null,
    /** Instead of the icon, and with its own colours. */
    picture: ImageBitmap? = null,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    Row(
        modifier
            .alpha(if (enabled) 1f else .45f)
            .clip(CircleShape)
            .background(fill)
            .clickable(enabled, role = Role.Button, onClick = onClick)
            .heightIn(min = 48.dp)
            .padding(horizontal = 20.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (picture != null) Image(picture, null, Modifier.size(22.dp))
        else if (icon != null) Icon(painterResource(icon), null, Modifier.size(20.dp), ink)
        Txt(text, style = Type.strong, color = ink, lines = 1)
    }
}

@Composable
fun Round(
    icon: Int,
    label: String,
    ink: Color,
    modifier: Modifier = Modifier,
    large: Boolean = false,
    /** Filled with this: the one thing to press. */
    solid: Color? = null,
    enabled: Boolean = true,
    onClick: () -> Unit,
) = Round(label, ink, modifier, large, solid, enabled, onClick) {
    Crossfade(icon, animationSpec = tween(140), label = "icon") {
        Icon(painterResource(it), label, Modifier.size(if (large) 26.dp else 22.dp), ink)
    }
}

/** Play and pause, and all that is in between: the two halves of the one are the bars of the other. */
@Composable
fun PlayPause(playing: Boolean, ink: Color, fill: Color, large: Boolean, onClick: () -> Unit) {
    val word = if (playing) "Pause" else "Play"
    Round(word, fill, large = large, solid = ink, onClick = onClick) {
        val t by animateFloatAsState(if (playing) 1f else 0f, tween(240), label = "play")
        val path = remember { Path() }
        Canvas(Modifier.size(if (large) 26.dp else 22.dp).semantics { contentDescription = word }) {
            val k = size.width / 24
            fun at(play: Float, pause: Float) = (play + (pause - play) * t) * k
            path.rewind()
            path.moveTo(at(9f, 7f), 6 * k)
            path.lineTo(at(14f, 9.5f), at(9f, 6f))
            path.lineTo(at(14f, 9.5f), at(15f, 18f))
            path.lineTo(at(9f, 7f), 18 * k)
            path.close()
            path.moveTo(at(14f, 14.5f), at(9f, 6f))
            path.lineTo(at(19f, 17f), at(12f, 6f))
            path.lineTo(at(19f, 17f), at(12f, 18f))
            path.lineTo(at(14f, 14.5f), at(15f, 18f))
            path.close()
            drawPath(path, fill)
            drawPath(path, fill, style = Stroke(2 * k, join = StrokeJoin.Round))
        }
    }
}

@Composable
private fun Round(
    label: String, ink: Color, modifier: Modifier = Modifier, large: Boolean = false, solid: Color? = null,
    enabled: Boolean = true, onClick: () -> Unit, content: @Composable () -> Unit,
) {
    Box(
        modifier
            .alpha(if (enabled) 1f else .35f)
            .size(if (large) 56.dp else 48.dp)
            .clip(CircleShape)
            .background(solid ?: if (large) ink.copy(alpha = .18f) else Color.Transparent)
            .clickable(enabled, onClickLabel = label, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) { content() }
}
