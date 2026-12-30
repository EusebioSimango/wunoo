import AVFoundation
import SwiftUI
import VideoToolbox

/// The screen of another device, or what its camera sees, for as long as it is looked at.
@MainActor final class Sight: ObservableObject, Identifiable {
    struct Request: Identifiable, Equatable {
        let id, peer: String
        let camera: Bool
        /// The other device began it.
        let offered: Bool
        /// This display is one more monitor for it.
        var monitor = false
    }

    nonisolated let id: String
    let request: Request
    let eyes: Eyes
    /// Of what there is to see. Nil before the first picture.
    @Published fileprivate(set) var size: CGSize?
    /// Nothing is heard from there, and the picture is old.
    @Published fileprivate(set) var quiet = false
    /// Whether that device can be used from here. Nil if it has not said so.
    @Published var usable: Bool? { didSet { if usable != true { hand = nil } else if hand == nil { hand = Wunoo.shared.node?.useScreen(peer: request.peer, id: request.id) } } }
    @Published private(set) var hand: Hand?
    /// Whether that device is heard here. Nil if it cannot be.
    @Published private(set) var heard: Bool?
    private var mayHear = false
    private var wants = false
    private var ears: Ears?
    private var over = false

    init(_ r: Request) {
        id = r.id
        request = r
        eyes = Eyes()
        eyes.sight = self
        let w = Wunoo.shared
        w.node?.watchScreen(peer: r.peer, id: r.id, viewer: eyes)
        let hevc = VTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC)
        let all = UIScreen.main.nativeBounds.size
        let ask: Msg = r.camera
            ? .cameraAsk(id: r.id, hevc: hevc, halves: false, app: "")
            : .screenAsk(id: r.id, hevc: hevc, pointer: true, halves: false, width: UInt32(max(all.width, all.height)), height: UInt32(min(all.width, all.height)))
        if !w.trySend(ask, r.peer) { DispatchQueue.main.async { self.close() } }
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(60))
            guard let self, !over, size == nil else { return }
            close()
            w.say(toast: say("{} did not answer", w.nameOf(r.peer)))
        }
    }

    func close() {
        guard !over else { return }
        over = true
        hand?.letGo()
        ears?.stop()
        ears = nil
        let w = Wunoo.shared
        w.node?.stopWatching(id: id)
        w.send(.screenEnd(id: id, reason: ""), request.peer)
        if w.seen === self { w.seen = nil }
    }

    func askHands() { Wunoo.shared.send(.screenHandsAsk(id: id), request.peer) }

    /// It can be heard, too, and maybe it is. `may`: nobody has to allow that there first.
    func sound(may: Bool, on: Bool) {
        mayHear = may
        if !may && !on { wants = false }
        if on && wants && ears == nil, let ear = Wunoo.shared.node?.hear(peer: request.peer) { ears = Ears(ear) }
        if !on {
            ears?.stop()
            ears = nil
        }
        heard = ears != nil
    }

    func hear(_ on: Bool) {
        wants = on
        let w = Wunoo.shared
        if on && !mayHear { w.say(toast: say("Now allow it on {}", w.nameOf(request.peer))) }
        w.send(.screenSoundAsk(id: id, on: on), request.peer)
        if !on {
            ears?.stop()
            ears = nil
            heard = false
        }
    }
}

/// Turns the video from another device into pictures. The core calls it on threads of its own.
final class Eyes: Viewer, @unchecked Sendable {
    let layer = AVSampleBufferDisplayLayer()
    fileprivate weak var sight: Sight?
    let pointer = CALayer()

    private var format: CMVideoFormatDescription?
    private var begun = false
    private let lock = NSLock()
    private var shapes: [UInt32: (image: CGImage, tip: CGPoint)] = [:]
    private var pointed: (x: CGFloat, y: CGFloat, shape: UInt32) = (0, 0, 0)

    init() {
        layer.videoGravity = .resizeAspect
        pointer.isHidden = true
        pointer.actions = ["position": NSNull(), "contents": NSNull(), "bounds": NSNull(), "hidden": NSNull()]
    }

    private func main(_ f: @escaping @MainActor (Sight) -> Void) {
        DispatchQueue.main.async { MainActor.assumeIsolated { if let s = self.sight { f(s) } } }
    }

    func onPicture(picture: Picture, last: Bool) -> Bool {
        if layer.status == .failed || layer.requiresFlushToResumeDecoding {
            layer.flush()
            begun = false
        }
        guard picture.key || begun else { return false }
        let parts = nals(picture.data)
        if picture.key {
            guard let f = description(parts.map { picture.data[$0] }, picture.hevc) else { return false }
            if format == nil || !CMFormatDescriptionEqual(format, otherFormatDescription: f) { format = f }
            let size = CGSize(width: Int(picture.width), height: Int(picture.height))
            main { if $0.size != size { $0.size = size } }
        }
        guard let format, let sample = sampled(picture.data, parts, picture.hevc, format) else { return false }
        // The next one says more. This one is only needed to know that.
        mark(sample, last ? kCMSampleAttachmentKey_DisplayImmediately : kCMSampleAttachmentKey_DoNotDisplay)
        layer.enqueue(sample)
        begun = true
        return true
    }

    private func mark(_ s: CMSampleBuffer, _ key: CFString) {
        guard let all = CMSampleBufferGetSampleAttachmentsArray(s, createIfNecessary: true), CFArrayGetCount(all) > 0 else { return }
        let one = unsafeBitCast(CFArrayGetValueAtIndex(all, 0), to: CFMutableDictionary.self)
        CFDictionarySetValue(one, Unmanaged.passUnretained(key).toOpaque(), Unmanaged.passUnretained(kCFBooleanTrue).toOpaque())
    }

    /// Where the parts are in a stream that puts 0 0 1 before each of them.
    private func nals(_ d: Data) -> [Range<Int>] {
        var (all, from) = ([Range<Int>](), -1)
        d.withUnsafeBytes { (b: UnsafeRawBufferPointer) in
            var i = 0
            while i + 2 < b.count {
                // Most of it is not even close.
                if b[i + 2] > 1 { i += 3; continue }
                guard b[i] == 0, b[i + 1] == 0, b[i + 2] == 1 else { i += 1; continue }
                if from >= 0 { all.append(from..<(i > from && b[i - 1] == 0 ? i - 1 : i)) }
                from = i + 3
                i += 3
            }
            if from >= 0, from < b.count { all.append(from..<b.count) }
        }
        // Of the slice that it is, if it is one.
        return all.filter { !$0.isEmpty }.map { $0.lowerBound + d.startIndex..<$0.upperBound + d.startIndex }
    }

    private func isHead(_ first: UInt8, _ hevc: Bool) -> Bool { hevc ? (32...34).contains(first >> 1 & 63) : [7, 8].contains(first & 31) }

    private func description(_ parts: [Data], _ hevc: Bool) -> CMVideoFormatDescription? {
        let heads = parts.filter { $0.first.map { isHead($0, hevc) } == true }.map { [UInt8]($0) }
        guard heads.count >= (hevc ? 3 : 2) else { return nil }
        // They have to stay where they are for as long as it reads them.
        let all = heads.map { h -> UnsafeMutablePointer<UInt8> in
            let p = UnsafeMutablePointer<UInt8>.allocate(capacity: h.count)
            p.initialize(from: h, count: h.count)
            return p
        }
        defer { all.forEach { $0.deallocate() } }
        let (at, sizes) = (all.map { UnsafePointer($0) }, heads.map(\.count))
        var f: CMFormatDescription?
        if hevc {
            CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                allocator: nil, parameterSetCount: at.count, parameterSetPointers: at, parameterSetSizes: sizes,
                nalUnitHeaderLength: 4, extensions: nil, formatDescriptionOut: &f)
        } else {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                allocator: nil, parameterSetCount: at.count, parameterSetPointers: at, parameterSetSizes: sizes,
                nalUnitHeaderLength: 4, formatDescriptionOut: &f)
        }
        return f
    }

    /// iOS wants to know how long each part is, where the stream says where it begins.
    private func sampled(_ d: Data, _ parts: [Range<Int>], _ hevc: Bool, _ format: CMVideoFormatDescription) -> CMSampleBuffer? {
        var body = Data(capacity: d.count + 4 * parts.count)
        for r in parts where !isHead(d[r.lowerBound], hevc) {
            withUnsafeBytes(of: UInt32(r.count).bigEndian) { body.append(contentsOf: $0) }
            body.append(d[r])
        }
        guard !body.isEmpty else { return nil }
        var block: CMBlockBuffer?
        guard CMBlockBufferCreateWithMemoryBlock(
            allocator: nil, memoryBlock: nil, blockLength: body.count, blockAllocator: nil, customBlockSource: nil, offsetToData: 0,
            dataLength: body.count, flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &block) == noErr, let block,
            body.withUnsafeBytes({ CMBlockBufferReplaceDataBytes(with: $0.baseAddress!, blockBuffer: block, offsetIntoDestination: 0, dataLength: body.count) }) == noErr
        else { return nil }
        var (sample, size): (CMSampleBuffer?, Int) = (nil, body.count)
        var timing = CMSampleTimingInfo(duration: .invalid, presentationTimeStamp: CMClockGetTime(CMClockGetHostTimeClock()), decodeTimeStamp: .invalid)
        CMSampleBufferCreateReady(
            allocator: nil, dataBuffer: block, formatDescription: format, sampleCount: 1, sampleTimingEntryCount: 1, sampleTimingArray: &timing,
            sampleSizeEntryCount: 1, sampleSizeArray: &size, sampleBufferOut: &sample)
        return sample
    }

    // The pointer. It is drawn here, so that it never has to wait for a picture.

    func onShape(shape: PointerShape) {
        guard let image = UIImage(data: shape.png)?.cgImage else { return }
        lock.withLock { shapes[shape.id] = (image, CGPoint(x: Int(shape.hotX), y: Int(shape.hotY))) }
        point()
    }

    func onPointer(x: Float, y: Float, shape: UInt32) {
        lock.withLock { pointed = (CGFloat(x), CGFloat(y), shape) }
        point()
    }

    /// `layer` holds just the picture, so parts of it are parts of the picture.
    func point() {
        main { s in
            let (at, shape) = self.lock.withLock { (self.pointed, self.shapes[self.pointed.shape]) }
            guard at.shape != 0, let shape, let size = s.size, size.width > 0 else { return self.pointer.isHidden = true }
            // As large as it is there, but never too small to be found.
            let by = max(self.layer.bounds.width / size.width, 0.7)
            self.pointer.isHidden = false
            self.pointer.contents = shape.image
            self.pointer.bounds = CGRect(x: 0, y: 0, width: CGFloat(shape.image.width) * by, height: CGFloat(shape.image.height) * by)
            self.pointer.anchorPoint = CGPoint(x: shape.tip.x / CGFloat(max(shape.image.width, 1)), y: shape.tip.y / CGFloat(max(shape.image.height, 1)))
            self.pointer.position = CGPoint(x: at.x * self.layer.bounds.width, y: at.y * self.layer.bounds.height)
        }
    }

    func onQuiet(quiet: Bool) { main { $0.quiet = quiet } }
    func onEnd() { main { $0.close() } }
}

/// Plays what is heard on another device, until it is stopped.
final class Ears: @unchecked Sendable {
    private let engine = AVAudioEngine()
    private let player = AVAudioPlayerNode()
    private let format = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 2)!
    /// So many parts of a fiftieth of a second wait to be played.
    private let room = DispatchSemaphore(value: 4)
    private let lock = NSLock()
    private var on = true
    /// Where the last part that was handed over ends, in samples of the player.
    private var ends: Int64 = 0
    private var watches: [NSObjectProtocol] = []

    init?(_ ear: Ear) {
        let s = AVAudioSession.sharedInstance()
        engine.attach(player)
        engine.connect(player, to: engine.mainMixerNode, format: format)
        do {
            try s.setCategory(.playback)
            try s.setPreferredIOBufferDuration(0.01)
            try s.setActive(true)
            try engine.start()
        } catch { return nil }
        player.play()
        // After a call, and with headphones that were just put on, all of it begins anew.
        let all = NotificationCenter.default
        watches = [
            all.addObserver(forName: .AVAudioEngineConfigurationChange, object: engine, queue: .main) { [weak self] _ in self?.again() },
            all.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] n in
                let what = (n.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt).flatMap(AVAudioSession.InterruptionType.init)
                if what == .ended { self?.again() }
            },
        ]
        Thread { [self] in
            Thread.current.qualityOfService = .userInteractive
            while lock.withLock({ on }) {
                // Without a sound card nothing is ever played to its end.
                guard room.wait(timeout: .now() + 1) == .success else { continue }
                guard let part = buffer(ear.nextIn(takes: takes())) else { room.signal(); continue }
                lock.withLock { ends += Int64(part.frameLength) }
                player.scheduleBuffer(part, completionCallbackType: .dataConsumed) { [room] _ in room.signal() }
            }
        }.start()
    }

    private func again() {
        guard lock.withLock({ on }) else { return }
        // What waits is given back by this.
        player.stop()
        lock.withLock { ends = 0 }
        try? AVAudioSession.sharedInstance().setActive(true)
        try? engine.start()
        if engine.isRunning { player.play() }
    }

    /// How long it takes until the next part is heard, in microseconds. It matters where several devices play the same.
    private func takes() -> UInt32 {
        let after = AVAudioSession.sharedInstance().outputLatency
        guard let then = player.lastRenderTime, then.isHostTimeValid, let at = player.playerTime(forNodeTime: then) else { return UInt32((after + 0.05) * 1e6) }
        // The last piece that left is heard at that time, which may still be to come.
        let away = AVAudioTime.seconds(forHostTime: then.hostTime) - AVAudioTime.seconds(forHostTime: mach_absolute_time())
        let waits = lock.withLock {
            // It ran dry, and goes on from where it is.
            ends = max(ends, at.sampleTime)
            return Double(ends - at.sampleTime) / at.sampleRate
        }
        return UInt32(min(max(waits + away + after, 0), 5) * 1e6)
    }

    private func buffer(_ d: Data) -> AVAudioPCMBuffer? {
        let frames = d.count / 4
        guard frames > 0, let b = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames)), let to = b.floatChannelData else { return nil }
        b.frameLength = AVAudioFrameCount(frames)
        d.withUnsafeBytes { raw in
            for i in 0..<frames * 2 {
                to[i & 1][i >> 1] = Float(Int16(littleEndian: raw.loadUnaligned(fromByteOffset: i * 2, as: Int16.self))) / 32768
            }
        }
        return b
    }

    func stop() {
        lock.withLock { on = false }
        watches.forEach(NotificationCenter.default.removeObserver)
        watches = []
        // What waits is given back by this.
        player.stop()
        engine.stop()
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }
}
