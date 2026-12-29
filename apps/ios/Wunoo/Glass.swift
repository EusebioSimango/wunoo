import AVFoundation
import SwiftUI

/// Keys by their numbers in X11, as in Msg.screenKey.
enum Keys {
    static let back: UInt32 = 0x1008_ff26, home: UInt32 = 0x1008_ff18, apps: UInt32 = 0x1008_ff7f
    static let backspace: UInt32 = 0xff08, tab: UInt32 = 0xff09, enter: UInt32 = 0xff0d, escape: UInt32 = 0xff1b, delete: UInt32 = 0xffff
    static let left: UInt32 = 0xff51, up: UInt32 = 0xff52, right: UInt32 = 0xff53, down: UInt32 = 0xff54

    /// The one that makes this letter.
    static func of(_ c: Unicode.Scalar) -> UInt32 {
        (0x20...0x7e).contains(c.value) || (0xa0...0xff).contains(c.value) ? c.value : 0x0100_0000 | c.value
    }

    /// Those of a real keyboard that write nothing.
    static func of(_ k: UIKeyboardHIDUsage) -> UInt32? {
        switch k {
        case .keyboardEscape: return escape
        case .keyboardTab: return tab
        case .keyboardDeleteForward: return delete
        case .keyboardLeftArrow: return left
        case .keyboardRightArrow: return right
        case .keyboardUpArrow: return up
        case .keyboardDownArrow: return down
        case .keyboardHome: return 0xff50
        case .keyboardEnd: return 0xff57
        case .keyboardPageUp: return 0xff55
        case .keyboardPageDown: return 0xff56
        case .keyboardInsert: return 0xff63
        default:
            let f = k.rawValue - UIKeyboardHIDUsage.keyboardF1.rawValue
            return (0..<12).contains(f) ? 0xffbe + UInt32(f) : nil
        }
    }
}

/// The picture of another device, and what fingers, a mouse and a keyboard do on it.
///
/// On a phone, a finger is a finger. On a computer, a tap is a click, and a finger that moves pulls what is
/// there. One that rests first has the right button, or drags if it moves then. Two bring it closer.
final class Glass: UIView, UIKeyInput {
    private let eyes: Eyes
    /// Lets the picture go beyond the display when it is brought closer.
    private let holder = UIView()
    var hand: Hand? { didSet { if hand == nil { resignFirstResponder() } } }
    var phone = false
    /// Whether two fingers can be two there.
    var two = false
    var of: CGSize? { didSet { if of != oldValue { setNeedsLayout() } } }
    var onTouch: () -> Void = {}
    var onTap: () -> Void = {}
    /// Held for the next key, as fingers on glass can hold nothing.
    var with: UInt8 = 0
    var onWith: (UInt8) -> Void = { _ in }

    init(_ eyes: Eyes) {
        self.eyes = eyes
        super.init(frame: .zero)
        isMultipleTouchEnabled = true
        clipsToBounds = true
        addSubview(holder)
        holder.isUserInteractionEnabled = false
        holder.layer.addSublayer(eyes.layer)
        holder.layer.addSublayer(eyes.pointer)
        addGestureRecognizer(UIHoverGestureRecognizer(target: self, action: #selector(hover)))
        let wheel = UIPanGestureRecognizer(target: self, action: #selector(turn))
        wheel.allowedScrollTypesMask = .all
        wheel.allowedTouchTypes = []
        addGestureRecognizer(wheel)
        addInteraction(UIPointerInteraction(delegate: self))
        isAccessibilityElement = true
        accessibilityTraits = .allowsDirectInteraction
    }

    required init?(coder: NSCoder) { nil }

    // Where the picture is

    private var zoom: CGFloat = 1
    /// Its middle, seen from the middle of the display.
    private var at = CGPoint.zero
    private var fits: CGSize {
        guard let of, of.width > 0, of.height > 0 else { return bounds.size }
        let k = min(bounds.width / of.width, bounds.height / of.height)
        return CGSize(width: of.width * k, height: of.height * k)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        change(at: at, zoom: zoom)
    }

    private func change(at to: CGPoint, zoom z: CGFloat) {
        zoom = min(max(z, 1), 6)
        let s = fits
        let (x, y) = (max(0, (s.width * zoom - bounds.width) / 2), max(0, (s.height * zoom - bounds.height) / 2))
        at = CGPoint(x: min(max(to.x, -x), x), y: min(max(to.y, -y), y))
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        holder.bounds.size = CGSize(width: s.width * zoom, height: s.height * zoom)
        holder.center = CGPoint(x: bounds.midX + at.x, y: bounds.midY + at.y)
        eyes.layer.frame = holder.bounds
        CATransaction.commit()
        eyes.point()
    }

    /// What part of the picture is there.
    private func part(_ p: CGPoint) -> CGPoint {
        let b = holder.frame
        guard b.width > 0, b.height > 0 else { return .zero }
        return CGPoint(x: min(max((p.x - b.minX) / b.width, 0), 1), y: min(max((p.y - b.minY) / b.height, 0), 1))
    }

    // Fingers

    private enum Does { case nothingYet, rests, holds, pulls, zooms, both }

    private var does = Does.nothingYet
    private var all: [UITouch] = []
    private var first = CGPoint.zero
    private var before = CGPoint.zero
    private var ways = CGPoint(x: 1, y: 1)
    private var began: TimeInterval = 0
    private var rest: Timer?
    private var spread: CGFloat = 0
    private var middle = CGPoint.zero
    private var sure = false
    private var tapped: (at: CGPoint, time: TimeInterval) = (.zero, 0)
    private var speed = CGPoint.zero
    private var moved: TimeInterval = 0
    private var flight: CADisplayLink?

    /// The one that is held.
    private var button = MouseButton.left

    private func touch(_ p: CGPoint, _ down: Bool, _ b: MouseButton = .left) {
        let at = part(p)
        button = b
        hand?.touch(x: Float(at.x), y: Float(at.y), button: b, down: down)
    }

    private func click(_ p: CGPoint, _ b: MouseButton = .left) {
        // No finger hits the same place twice, but only then is it a double click.
        let now = CACurrentMediaTime()
        let again = !phone && b == .left && now - tapped.time < 0.4 && far(p, tapped.at) < 24
        let to = again ? tapped.at : p
        tapped = (to, now)
        touch(to, true, b)
        touch(to, false, b)
    }

    private func far(_ a: CGPoint, _ b: CGPoint) -> CGFloat { hypot(a.x - b.x, a.y - b.y) }

    /// A mouse, or a pencil, hits what it means.
    private func isMouse(_ t: UITouch) -> Bool { t.type == .indirectPointer }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        flight?.invalidate()
        flight = nil
        let new = all.isEmpty
        all += touches
        guard let t = all.first else { return }
        if new {
            (first, before, began, moved) = (t.location(in: self), t.location(in: self), t.timestamp, t.timestamp)
            (does, ways, sure, speed) = (.nothingYet, CGPoint(x: 1, y: 1), false, .zero)
            onTouch()
            guard hand != nil else { return measure() }
            if isMouse(t) {
                does = .holds
                touch(first, true, event?.buttonMask.contains(.secondary) == true ? .right : .left)
                return
            }
            rest = .scheduledTimer(withTimeInterval: phone ? 0.08 : 0.45, repeats: false) { [weak self] _ in
                MainActor.assumeIsolated { self?.rested() }
            }
        }
        if all.count > 1, does != .holds || two {
            rest?.invalidate()
            if two && hand != nil {
                does = .both
                both()
            } else {
                does = .zooms
                measure()
            }
        }
    }

    private func rested() {
        guard does == .nothingYet else { return }
        // On a phone it is up to the phone what that means.
        if phone { touch(first, true) } else { UIImpactFeedbackGenerator(style: .medium).impactOccurred() }
        does = phone ? .holds : .rests
    }

    private func measure() {
        let p = all.prefix(2).map { $0.location(in: self) }
        guard let a = p.first else { return }
        let b = p.last ?? a
        middle = CGPoint(x: (a.x + b.x) / 2, y: (a.y + b.y) / 2)
        spread = max(far(a, b), 1)
    }

    private func both() {
        let p = all.prefix(2).map { part($0.location(in: self)) }
        guard p.count == 2 else { hand?.bothUp(); return }
        hand?.both(x: Float(p[0].x), y: Float(p[0].y), x2: Float(p[1].x), y2: Float(p[1].y))
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let t = all.first else { return }
        let now = t.location(in: self)
        defer { before = now }
        if does == .both { return both() }
        if does == .zooms || hand == nil {
            let (m, s) = (middle, spread)
            if !sure && all.count > 1 { sure = abs(spreadNow() - s) > 10 || far(middleNow(), m) > 10 }
            if !sure && all.count == 1 { sure = far(now, first) > 10 }
            guard sure else { return }
            measure()
            // What is between the fingers stays there.
            let z = min(max(zoom * (all.count > 1 ? spread / s : 1), 1), 6)
            let from = CGPoint(x: m.x - bounds.midX, y: m.y - bounds.midY)
            change(at: CGPoint(x: from.x - (from.x - at.x) * z / zoom + middle.x - m.x, y: from.y - (from.y - at.y) * z / zoom + middle.y - m.y), zoom: z)
            return
        }
        let way = CGPoint(x: now.x - first.x, y: now.y - first.y)
        switch does {
        case .holds:
            _ = quick(CGPoint(x: now.x - before.x, y: now.y - before.y), t.timestamp)
            go(now)
        case .pulls: pull(CGPoint(x: (now.x - before.x) * ways.x, y: (now.y - before.y) * ways.y), t.timestamp)
        case .nothingYet, .rests:
            guard hypot(way.x, way.y) > 10 else { return }
            rest?.invalidate()
            if phone || does == .rests {
                touch(first, true)
                go(now)
                does = .holds
            } else {
                // Most mean only one way.
                if abs(way.y) > 2 * abs(way.x) { ways.x = 0 } else if abs(way.x) > 2 * abs(way.y) { ways.y = 0 }
                does = .pulls
            }
        case .zooms, .both: break
        }
    }

    private func middleNow() -> CGPoint {
        let p = all.prefix(2).map { $0.location(in: self) }
        return CGPoint(x: (p[0].x + p[1].x) / 2, y: (p[0].y + p[1].y) / 2)
    }

    private func spreadNow() -> CGFloat { far(all[0].location(in: self), all[1].location(in: self)) }

    private func go(_ p: CGPoint) {
        let to = part(p)
        hand?.go(x: Float(to.x), y: Float(to.y))
    }

    /// How fast it goes, without the trembling of a finger.
    private func quick(_ by: CGPoint, _ time: TimeInterval) -> CGPoint {
        let took = max(time - moved, 0.001)
        moved = time
        speed = CGPoint(x: speed.x * 0.6 + by.x / took * 0.4, y: speed.y * 0.6 + by.y / took * 0.4)
        return by
    }

    private func pull(_ by: CGPoint, _ time: TimeInterval) { pull(quick(by, time)) }

    private func pull(_ by: CGPoint) {
        let (from, b) = (part(first), holder.bounds.size)
        guard b.width > 0, b.height > 0 else { return }
        hand?.pull(x: Float(from.x), y: Float(from.y), dx: Float(by.x / b.width), dy: Float(by.y / b.height))
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) { ended(touches, true) }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) { ended(touches, false) }

    private func ended(_ touches: Set<UITouch>, _ meant: Bool) {
        let last = all.first?.location(in: self) ?? first
        all.removeAll(where: touches.contains)
        if does == .both {
            hand?.bothUp()
            if all.isEmpty { hand?.letGo() }
            return
        }
        guard all.isEmpty else { return measure() }
        rest?.invalidate()
        let time = (touches.first?.timestamp ?? began) - began
        switch does {
        case .nothingYet where hand == nil: if meant && !sure { doubled(last) ? closer(last) : onTap() }
        case .nothingYet: if meant { click(first) }
        case .rests: if meant { click(first, .right) }
        case .holds:
            if phone && meant && button == .left {
                let (to, b) = (part(last), holder.bounds.size)
                let v = (touches.first?.timestamp ?? 0) - moved < 0.08 ? speed : .zero
                hand?.fling(x: Float(to.x), y: Float(to.y), vx: Float(v.x / max(b.width, 1)), vy: Float(v.y / max(b.height, 1)))
            } else {
                touch(last, false, button)
            }
        case .pulls: if meant && (touches.first?.timestamp ?? 0) - moved < 0.08 { fly() }
        case .zooms: if meant && !sure && hand != nil && time < 0.45 { click(first, .right) }
        case .both: break
        }
        does = .nothingYet
    }

    private func doubled(_ p: CGPoint) -> Bool {
        defer { tapped = (p, CACurrentMediaTime()) }
        return CACurrentMediaTime() - tapped.time < 0.35 && far(p, tapped.at) < 40
    }

    /// Two taps bring it closer there, or show all of it again.
    private func closer(_ to: CGPoint) {
        let z: CGFloat = zoom > 1 ? 1 : 2.5
        let from = CGPoint(x: to.x - bounds.midX, y: to.y - bounds.midY)
        UIView.animate(withDuration: 0.25) { self.change(at: z == 1 ? .zero : CGPoint(x: from.x - from.x * z, y: from.y - from.y * z), zoom: z) }
    }

    /// What was pulled goes on for a while, as everywhere on a phone.
    private func fly() {
        speed = CGPoint(x: speed.x * ways.x, y: speed.y * ways.y)
        guard hypot(speed.x, speed.y) > 80 else { return }
        flight = CADisplayLink(target: self, selector: #selector(flies))
        flight?.add(to: .main, forMode: .common)
    }

    @objc private func flies(_ d: CADisplayLink) {
        let t = min(d.targetTimestamp - d.timestamp, 0.05)
        pull(CGPoint(x: speed.x * t, y: speed.y * t))
        let k = pow(0.998, t * 1000)
        speed = CGPoint(x: speed.x * k, y: speed.y * k)
        if hypot(speed.x, speed.y) < 15 || hand == nil {
            d.invalidate()
            flight = nil
        }
    }

    // A mouse or a trackpad at an iPad

    @objc private func hover(_ g: UIHoverGestureRecognizer) { if g.state != .ended { go(g.location(in: self)) } }

    @objc private func turn(_ g: UIPanGestureRecognizer) {
        let by = g.translation(in: self)
        g.setTranslation(.zero, in: self)
        let at = part(g.location(in: self))
        hand?.turn(x: Float(at.x), y: Float(at.y), dx: Float(by.x / 40), dy: Float(by.y / 40))
    }

    // Keys

    override var canBecomeFirstResponder: Bool { hand != nil }
    var hasText: Bool { true }
    var autocorrectionType: UITextAutocorrectionType { get { .no } set {} }
    var autocapitalizationType: UITextAutocapitalizationType { get { .none } set {} }

    func insertText(_ text: String) {
        if text == "\n" { return press(Keys.enter) }
        if with == 0 { hand?.write(text: text) } else { text.unicodeScalars.forEach { press(Keys.of($0)) } }
    }

    func deleteBackward() { press(Keys.backspace) }

    func press(_ key: UInt32) {
        hand?.press(key: key, with: with)
        with = 0
        onWith(0)
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        var others = presses
        for p in presses {
            guard hand != nil, let k = p.key else { continue }
            // What writes comes as text, unless something is held that makes it a command.
            let held = k.modifierFlags
            var mods: UInt8 = held.contains(.shift) ? 1 : 0
            if held.contains(.control) || held.contains(.command) { mods |= 2 }
            if held.contains(.alternate) { mods |= 4 }
            let letter = k.charactersIgnoringModifiers.lowercased().unicodeScalars.first
            guard let key = Keys.of(k.keyCode) ?? (mods & 2 != 0 && k.charactersIgnoringModifiers.count == 1 ? letter.map(Keys.of) : nil) else { continue }
            hand?.press(key: key, with: mods)
            others.remove(p)
        }
        if !others.isEmpty { super.pressesBegan(others, with: event) }
    }
}

extension Glass: UIPointerInteractionDelegate {
    /// The other device has a pointer of its own.
    func pointerInteraction(_ interaction: UIPointerInteraction, styleFor region: UIPointerRegion) -> UIPointerStyle? { hand == nil ? nil : .hidden() }
}
