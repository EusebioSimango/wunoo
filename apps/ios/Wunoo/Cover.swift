import SwiftUI

/// The colour that a cover lends to its card, and a darker one for the foot of it. What is written on it is white.
struct Tint {
    let lent: UInt32
    let card, low: Color

    private init(_ lent: UInt32) {
        let all = cardColours(tint: lent)
        self.lent = lent
        card = Color(rgb: all[0])
        low = Color(rgb: all[1])
    }

    var fill: LinearGradient { LinearGradient(colors: [card, low], startPoint: .top, endPoint: .bottom) }

    private final class Kept { let tint: Tint?; init(_ t: Tint?) { tint = t } }
    private static let all: NSCache<NSData, Kept> = { let c = NSCache<NSData, Kept>(); c.countLimit = 50; return c }()

    /// Nothing if there is no cover, or no colour in it.
    static func of(_ art: Data?) -> Tint? {
        guard let art else { return nil }
        if let k = all.object(forKey: art as NSData) { return k.tint }
        let tint = small(art).flatMap(tintOfCover(rgb:)).map(Tint.init)
        all.setObject(Kept(tint), forKey: art as NSData)
        return tint
    }

    /// Red, green and blue of a few dots, as more tell no more.
    private static func small(_ art: Data) -> Data? {
        let side = 32
        guard let image = UIImage(data: art)?.cgImage, let on = CGContext(
            data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: side * 4,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
        ) else { return nil }
        on.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side))
        guard let dots = on.data?.assumingMemoryBound(to: UInt8.self) else { return nil }
        var rgb = Data(capacity: side * side * 3)
        for i in 0..<side * side { rgb.append(dots + i * 4, count: 3) }
        return rgb
    }
}

extension Wunoo {
    /// What is seen of the covers, if somebody wants that: rather of what plays than of what does not.
    var cover: Tint? {
        guard lendsColours else { return nil }
        let all = online.compactMap { there[$0.id]?.first }
        return Tint.of((all.first { $0.playing && $0.art != nil } ?? all.first { $0.art != nil })?.art)
    }

    var lendsColours: Bool {
        #if DEBUG
        if ProcessInfo.processInfo.environment["WUNOO_COVER"] != nil { return true }
        #endif
        return coverColours
    }
}
