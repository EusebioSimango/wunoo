import UIKit

/// What people read, in their language. The words are in lang/, the same for all apps.
private let words: [String: String] = {
    let l = speak(locale: Locale.preferredLanguages.first ?? "en")
    return wordsOf(language: l)
}()

/// `text` in the language of the user, with `with` in the places of `{}`, one after the other. A language
/// that has another order says `{1}` and `{0}`.
func say(_ text: String, _ with: CustomStringConvertible...) -> String { fill(text, with) }

func fill(_ text: String, _ with: [CustomStringConvertible]) -> String {
    var (all, rest, next) = ("", Substring(words[text] ?? text), 0)
    while let open = rest.firstIndex(of: "{"), let end = rest[open...].firstIndex(of: "}") {
        all += rest[..<open]
        let n = Int(rest[rest.index(after: open)..<end]) ?? next
        all += with.indices.contains(n) ? with[n].description : ""
        next += 1
        rest = rest[rest.index(after: end)...]
    }
    return all + rest
}

/// What this is, in a sentence.
@MainActor var mine: String { isPad ? say("tablet") : say("phone") }

@MainActor var isPad: Bool { UIDevice.current.userInterfaceIdiom == .pad }

func amount(_ bytes: UInt64) -> String { ByteCountFormatter.string(fromByteCount: Int64(clamping: bytes), countStyle: .file) }

func minutes(_ ms: UInt64) -> String {
    let s = ms / 1000
    let short = String(format: "%d:%02d", s / 60 % 60, s % 60)
    return s < 3600 ? short : String(format: "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60)
}
