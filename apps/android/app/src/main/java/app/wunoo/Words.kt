package app.wunoo

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import uniffi.wunoo.wordsOf
import uniffi.wunoo.speak as speakIn

/** All that is said in the language of the phone, by what it is in English. The same for all apps, see `lang/`. */
private var words by mutableStateOf(emptyMap<String, String>())

/** Says everything from now on as [c] is set. Android lets one choose a language for Wunoo alone, too. */
fun speak(c: Context) {
    words = wordsOf(speakIn(c.resources.configuration.locales[0].toLanguageTag()))
}

private val place = Regex("""\{(\d*)\}""")

/**
 * [text] is what it is in English, whole and as it stands in `lang/`, with `{}` for each of [with]. A language
 * that has another order says `{1}` and `{0}`.
 */
fun say(text: String, vararg with: Any?): String {
    var next = 0
    return place.replace(words[text] ?: text) {
        val i = it.groupValues[1].toIntOrNull() ?: next
        next = i + 1
        with.getOrNull(i)?.toString().orEmpty()
    }
}

/** "Ana, Ben and Cleo". */
fun and(names: List<String>) = if (names.size < 2) names.firstOrNull().orEmpty() else say("{} and {}", names.dropLast(1).joinToString(), names.last())
