import SwiftUI

/// All colours of the app. They are counted in the core, see colours.rs there, so that every app has the
/// same ones and all of them can be read. Cobalt is this device, marigold any other.
struct Palette {
    private let c: Colours

    init(here: UInt32? = nil, there: UInt32? = nil, dark: Bool) { c = colours(here: here, there: there, dark: dark) }

    var ground: Color { Color(rgb: c.groundHere) }
    var surface: Color { Color(rgb: c.surface) }
    var raised: Color { Color(rgb: c.raised) }
    var ink: Color { Color(rgb: c.ink) }
    var muted: Color { Color(rgb: c.muted) }
    var line: Color { Color(rgb: c.line) }
    var danger: Color { Color(rgb: c.danger) }
    var here: Color { Color(rgb: c.here) }
    var onHere: Color { Color(rgb: c.onHere) }
    var hereWords: Color { Color(rgb: c.hereWords) }
    var there: Color { Color(rgb: c.there) }
    var onThere: Color { Color(rgb: c.onThere) }
    var mark: Color { Color(rgb: c.mark) }
    var onMark: Color { Color(rgb: c.onMark) }
    var idle: Color { Color(rgb: c.idle) }
    var onIdle: Color { Color(rgb: c.onIdle) }
}

extension Color {
    init(rgb: UInt32) {
        self.init(.sRGB, red: Double(rgb >> 16 & 255) / 255, green: Double(rgb >> 8 & 255) / 255, blue: Double(rgb & 255) / 255)
    }

    /// Around what is seen of another device.
    static let night = Color(rgb: 0x10_1326)
}

private struct PaletteKey: EnvironmentKey { static let defaultValue = Palette(dark: false) }

extension EnvironmentValues {
    var palette: Palette {
        get { self[PaletteKey.self] }
        set { self[PaletteKey.self] = newValue }
    }
}

/// They grow with the size of letters that is set in iOS. The files call themselves so, whatever their own names.
extension Font {
    static let display = Font.custom("FamiljenGroteskRoman-Bold", size: 28, relativeTo: .title)
    static let heading = Font.custom("FamiljenGroteskRoman-Bold", size: 20, relativeTo: .title3)
    static let plain = Font.custom("FamiljenGroteskRoman-Regular", size: 17, relativeTo: .body)
    static let strong = Font.custom("FamiljenGroteskRoman-SemiBold", size: 17, relativeTo: .body)
    static let little = Font.custom("FamiljenGroteskRoman-Regular", size: 14, relativeTo: .footnote)
}

/// Gives all below it the colours, for light and dark.
struct Themed: ViewModifier {
    @Environment(\.colorScheme) private var scheme

    func body(content: Content) -> some View {
        let p = Palette(dark: scheme == .dark)
        content.environment(\.palette, p).font(.plain).foregroundStyle(p.ink).tint(p.hereWords)
    }
}

/// The button of the app: a word in a full round shape. It gives way a little under the finger.
struct PillStyle: ButtonStyle {
    var fill: Color
    var ink: Color
    var wide = false
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label.font(.strong).lineLimit(1).minimumScaleFactor(0.8)
            .padding(.horizontal, 20).padding(.vertical, 10)
            .frame(maxWidth: wide ? .infinity : nil, minHeight: 48)
            .background(fill, in: Capsule()).foregroundStyle(ink)
            .contentShape(Capsule())
            .opacity(enabled ? 1 : 0.45)
            .scaleEffect(configuration.isPressed ? 0.96 : 1)
            .animation(.spring(response: 0.25, dampingFraction: 0.7), value: configuration.isPressed)
    }
}

/// An icon alone, with a word for those who hear the screen.
struct Round: View {
    let icon: String
    let label: String
    let ink: Color
    var solid: Color?
    var large = false
    let does: () -> Void

    var body: some View {
        Button(action: does) {
            Image(systemName: icon).font(.system(size: large ? 24 : 19, weight: .semibold))
                .frame(width: large ? 56 : 46, height: large ? 56 : 46)
                .background(solid ?? .clear, in: Circle()).foregroundStyle(ink).contentShape(Circle())
        }
        .buttonStyle(Gives()).accessibilityLabel(label)
    }
}

struct Gives: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.scaleEffect(configuration.isPressed ? 0.9 : 1)
            .animation(.spring(response: 0.25, dampingFraction: 0.6), value: configuration.isPressed)
    }
}

extension View {
    func slab(_ fill: some ShapeStyle, _ ink: Color) -> some View {
        frame(maxWidth: .infinity, alignment: .leading).background(fill, in: RoundedRectangle(cornerRadius: 28, style: .continuous))
            .foregroundStyle(ink)
    }
}

func kindIcon(_ kind: DeviceKind) -> String {
    switch kind {
    case .phone: return "iphone"
    case .tablet: return "ipad"
    case .laptop: return "laptopcomputer"
    case .desktop: return "desktopcomputer"
    }
}
