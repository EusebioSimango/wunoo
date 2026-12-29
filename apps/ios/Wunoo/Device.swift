import AVFoundation
import QuickLookThumbnailing
import UIKit

/// A small picture of what is in a file.
enum Small {
    static func square(_ file: URL) async -> Data? {
        let r = QLThumbnailGenerator.Request(fileAt: file, size: CGSize(width: 200, height: 200), scale: 1, representationTypes: .thumbnail)
        return try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: r).uiImage.jpegData(compressionQuality: 0.7)
    }
}

/// So that a phone is found again: it is heard even if it is set to silent.
@MainActor final class Ringer {
    private var player: AVAudioPlayer?
    private var shakes: Timer?

    func start() {
        guard player == nil else { return }
        let s = AVAudioSession.sharedInstance()
        try? s.setCategory(.playback)
        try? s.setActive(true)
        player = try? AVAudioPlayer(data: Self.sound)
        player?.numberOfLoops = -1
        player?.play()
        shakes = Timer.scheduledTimer(withTimeInterval: 1.6, repeats: true) { _ in AudioServicesPlaySystemSound(kSystemSoundID_Vibrate) }
    }

    func stop() {
        guard player != nil else { return }
        player?.stop()
        player = nil
        shakes?.invalidate()
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    /// Two notes that go up, twice, and a pause. Made here, so that it is nobody's.
    private static let sound: Data = {
        let hz = 22_050
        var samples = [Int16](repeating: 0, count: hz * 8 / 5)
        for (n, tone) in [659.3, 987.8, 659.3, 987.8].enumerated() {
            let from = Int(Double(n) * 0.2 * Double(hz))
            for i in 0..<hz * 3 / 10 where from + i < samples.count {
                let t = Double(i) / Double(hz)
                let v = sin(2 * .pi * tone * t) * min(1, t * 200) * exp(-t * 9)
                samples[from + i] = Int16(clamping: Int(samples[from + i]) + Int(v * 20_000))
            }
        }
        var d = Data()
        func put<T: FixedWidthInteger>(_ v: T) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
        let bytes = UInt32(samples.count * 2)
        d.append(contentsOf: "RIFF".utf8); put(36 + bytes); d.append(contentsOf: "WAVEfmt ".utf8)
        put(UInt32(16)); put(UInt16(1)); put(UInt16(1)); put(UInt32(hz)); put(UInt32(hz * 2)); put(UInt16(2)); put(UInt16(16))
        d.append(contentsOf: "data".utf8); put(bytes)
        samples.forEach { put($0) }
        return d
    }()
}
