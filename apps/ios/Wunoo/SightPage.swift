import SwiftUI

/// The screen of another device, and nothing but that.
struct SightPage: View {
    @EnvironmentObject private var w: Wunoo
    @Environment(\.palette) private var p
    @ObservedObject var sight: Sight
    @State private var bar = true
    @State private var typing = false
    @State private var with: UInt8 = 0
    @State private var asked = false
    @State private var glass: Glass

    init(sight: Sight) {
        self.sight = sight
        _glass = State(initialValue: Glass(sight.eyes))
    }

    private var peer: Peer? { w.peers.first { $0.id == sight.request.peer } }
    private var name: String { w.nameOf(sight.request.peer) }
    private var phone: Bool { peer?.kind == .phone || peer?.kind == .tablet }

    var body: some View {
        ZStack(alignment: .bottom) {
            Color.night.ignoresSafeArea()
            Pane(
                glass: glass, sight: sight, phone: phone, two: peer?.kind == .phone, typing: typing, with: $with,
                label: sight.request.camera ? say("{}'s camera", name) : say("{}'s screen", name),
                touched: { withAnimation { bar = false } }, tapped: { withAnimation { bar.toggle() } }
            ).ignoresSafeArea(edges: typing ? [.top, .horizontal] : .all)
            if sight.size == nil { waiting }
            if sight.quiet && sight.size != nil { quiet }
            if typing && !phone && sight.hand != nil { keys }
            if sight.size != nil && bar && !typing { controls.padding(12).transition(.move(edge: .bottom).combined(with: .opacity)) }
            if sight.hand != nil && !bar || typing {
                Round(icon: typing ? "keyboard.chevron.compact.down" : "ellipsis", label: say("More for {}", name), ink: p.onThere, solid: p.there) {
                    withAnimation { (typing, bar) = (false, true) }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .trailing).padding(8)
            }
        }
        .foregroundStyle(.white)
        .statusBarHidden(!bar)
        .persistentSystemOverlays(bar ? .automatic : .hidden)
        // Not the way home, but what is pulled on the other screen.
        .defersSystemGestures(on: sight.hand == nil ? [] : .all)
        .onAppear { UIApplication.shared.isIdleTimerDisabled = true }
        .onDisappear { UIApplication.shared.isIdleTimerDisabled = false }
        .task(id: bar && sight.size != nil) {
            guard bar, sight.size != nil, !UIAccessibility.isVoiceOverRunning else { return }
            try? await Task.sleep(for: .seconds(5))
            if !Task.isCancelled { withAnimation { bar = false } }
        }
    }

    private var waiting: some View {
        VStack(spacing: 8) {
            Image(systemName: sight.request.camera ? "camera" : kindIcon(peer?.kind ?? .desktop)).font(.system(size: 34, weight: .medium))
                .frame(width: 80, height: 80).background(p.there, in: RoundedRectangle(cornerRadius: 24, style: .continuous)).foregroundStyle(p.onThere)
                .padding(.bottom, 8)
            Text(say("Waiting for {}", name)).font(.heading)
            if !sight.request.offered {
                Text(sight.request.camera ? say("Agree there to see through its camera.") : say("Agree there to see its screen here."))
                    .foregroundStyle(Color(rgb: 0xC3C8E2))
            }
            Button(say("Cancel")) { sight.close() }.buttonStyle(PillStyle(fill: Color(rgb: 0x272C54), ink: .white)).padding(.top, 12)
        }
        .multilineTextAlignment(.center).padding(32).frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var quiet: some View {
        VStack(spacing: 8) {
            Text(say("{} is out of reach", name)).font(.heading)
            Text(say("It goes on by itself as soon as the link is back.")).foregroundStyle(Color(rgb: 0xC3C8E2))
            Button(say("Stop looking")) { sight.close() }.buttonStyle(PillStyle(fill: Color(rgb: 0x272C54), ink: .white)).padding(.top, 12)
        }
        .multilineTextAlignment(.center).padding(32).frame(maxWidth: .infinity, maxHeight: .infinity).background(Color.night.opacity(0.72))
    }

    private var controls: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                Text(name).font(.strong).lineLimit(1).padding(.leading, 16)
                Spacer(minLength: 8)
                if let heard = sight.heard {
                    Round(icon: heard ? "speaker.wave.2.fill" : "speaker.slash", label: heard ? say("Mute") : say("Hear it here"), ink: p.onThere) { sight.hear(!heard) }
                }
                if sight.hand != nil { Round(icon: "keyboard", label: say("Type"), ink: p.onThere) { typing = true } }
                Round(icon: "xmark", label: say("Stop looking"), ink: p.onThere) { sight.close() }
            }
            if let hand = sight.hand, phone {
                HStack {
                    Round(icon: "chevron.backward", label: say("Back"), ink: p.onThere) { hand.press(key: Keys.back, with: 0) }.frame(maxWidth: .infinity)
                    Round(icon: "circle", label: say("Home"), ink: p.onThere) { hand.press(key: Keys.home, with: 0) }.frame(maxWidth: .infinity)
                    Round(icon: "square", label: say("Open apps"), ink: p.onThere) { hand.press(key: Keys.apps, with: 0) }.frame(maxWidth: .infinity)
                }
            }
            if sight.usable == false && !asked {
                Button(say("Use it from here")) {
                    asked = true
                    sight.askHands()
                }
                .buttonStyle(PillStyle(fill: p.onThere.opacity(0.12), ink: p.onThere, wide: true)).padding([.horizontal, .bottom], 8)
            }
        }
        .padding(4).frame(maxWidth: 460).background(p.there, in: RoundedRectangle(cornerRadius: 28, style: .continuous)).foregroundStyle(p.onThere)
    }

    /// Computers need more than the keyboard of a phone has.
    private var keys: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                key("Esc") { glass.press(Keys.escape) }
                key("Tab") { glass.press(Keys.tab) }
                hold("Ctrl", 2)
                hold("Alt", 4)
                hold("Shift", 1)
                key("←") { glass.press(Keys.left) }
                key("↑") { glass.press(Keys.up) }
                key("↓") { glass.press(Keys.down) }
                key("→") { glass.press(Keys.right) }
                key("Del") { glass.press(Keys.delete) }
            }
            .padding(6)
        }
        .background(Color(rgb: 0x0D1022))
    }

    private func hold(_ name: String, _ bit: UInt8) -> some View {
        key(name, held: with & bit != 0) {
            with ^= bit
            glass.with = with
        }
        .accessibilityAddTraits(with & bit != 0 ? .isSelected : [])
    }

    private func key(_ name: String, held: Bool = false, _ does: @escaping () -> Void) -> some View {
        Button(action: does) {
            Text(name).font(.strong).padding(.horizontal, 12).frame(minWidth: 46, minHeight: 42)
                .background(held ? p.there : Color(rgb: 0x272C54), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .foregroundStyle(held ? p.onThere : .white)
        }
    }
}

private struct Pane: UIViewRepresentable {
    let glass: Glass
    @ObservedObject var sight: Sight
    let phone, two, typing: Bool
    @Binding var with: UInt8
    let label: String
    let touched, tapped: () -> Void

    func makeUIView(context: Context) -> Glass { glass }

    func updateUIView(_ g: Glass, context: Context) {
        (g.phone, g.two, g.of) = (phone, two, sight.size)
        // What is seen is old, so nothing can be done on it.
        if g.hand !== sight.hand { g.hand = sight.hand }
        g.isUserInteractionEnabled = !sight.quiet
        g.onTouch = { if sight.hand != nil { touched() } }
        g.onTap = tapped
        g.onWith = { with = $0 }
        g.accessibilityLabel = label
        if typing != g.isFirstResponder { DispatchQueue.main.async { _ = typing ? g.becomeFirstResponder() : g.resignFirstResponder() } }
    }
}
