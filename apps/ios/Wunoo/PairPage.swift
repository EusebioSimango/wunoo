import AVFoundation
import SwiftUI

/// The first page, and the way to one more device.
struct PairPage: View {
    @EnvironmentObject private var w: Wunoo
    @Environment(\.palette) private var p
    @State private var scans = false
    @State private var typed = ""
    /// Not the first one.
    private let another: Bool

    init(another: Bool = false) { self.another = another }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text(another ? say("Pair another device") : say("Pair a device")).font(.display).accessibilityAddTraits(.isHeader)
                Text(say("On a computer, Wunoo shows a code: point this {} at it. Another phone appears below once Wunoo is open on both.", mine)).foregroundStyle(p.muted)
                ZStack {
                    RoundedRectangle(cornerRadius: 28, style: .continuous).fill(p.here)
                    if scans { Scanner { scans = false; w.pair(with: $0) }.clipShape(RoundedRectangle(cornerRadius: 28, style: .continuous)) } else {
                        Button(say("Scan the code")) { scan() }.buttonStyle(PillStyle(fill: p.mark, ink: p.onMark))
                    }
                }
                .frame(height: 240)
                if w.pairing && w.code == nil {
                    HStack(spacing: 12) { ProgressView(); Text(say("Pairing…")).font(.strong) }
                }
                if let e = w.pairError { Text(e).foregroundStyle(p.danger) }
                if !w.nearby.isEmpty {
                    Text(say("On this network")).font(.heading).accessibilityAddTraits(.isHeader)
                    ForEach(w.nearby) { d in
                        Button { w.pair(d) } label: {
                            HStack(spacing: 14) {
                                Image(systemName: kindIcon(d.kind)).font(.system(size: 20, weight: .medium)).frame(width: 28)
                                Text(d.name).font(.strong)
                                Spacer()
                                Text(say("Pair")).font(.strong)
                            }
                            .padding(18).slab(p.idle, p.onIdle)
                        }
                        .buttonStyle(Gives())
                    }
                }
                Text(say("No camera, or nothing found? Enter the other device's address or link.")).foregroundStyle(p.muted)
                HStack(spacing: 8) {
                    TextField("192.168.1.20", text: $typed, prompt: p.hint("192.168.1.20")).keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                        .padding(.horizontal, 18).frame(minHeight: 48).background(p.surface, in: Capsule()).onSubmit(connect)
                    Button(say("Connect"), action: connect).buttonStyle(PillStyle(fill: p.here, ink: p.onHere)).disabled(typed.isEmpty)
                }
            }
            .padding(20).frame(maxWidth: 560).frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
    }

    private func connect() { if !typed.isEmpty { w.pair(with: typed) } }

    private func scan() {
        AVCaptureDevice.requestAccess(for: .video) { ok in
            DispatchQueue.main.async {
                if ok && AVCaptureDevice.default(for: .video) != nil { scans = true } else { w.pairError = say("Allow the camera for Wunoo in the settings of this {}, or enter the link.", mine) }
            }
        }
    }
}

/// The same code on both devices says that nobody is in between.
struct CodeSheet: View {
    @EnvironmentObject private var w: Wunoo
    @Environment(\.palette) private var p
    private let code: Wunoo.Code

    init(code: Wunoo.Code) { self.code = code }

    var body: some View {
        VStack(spacing: 16) {
            Text(say("Does {} show the same number?", code.name)).font(.heading).multilineTextAlignment(.center)
            Text(code.code).font(.custom("FamiljenGrotesk-Bold", size: 52, relativeTo: .largeTitle)).monospacedDigit()
                .minimumScaleFactor(0.5).lineLimit(1).accessibilityLabel(code.code.map(String.init).joined(separator: " "))
            // It may have changed since the sheet came up.
            if w.code?.waits == true { Text(say("Now confirm on {}.", code.name)).foregroundStyle(p.muted) } else {
                Button(say("They match")) { w.confirm(true) }.buttonStyle(PillStyle(fill: p.here, ink: p.onHere, wide: true))
            }
            Button(w.code?.waits == true ? say("Cancel") : say("They don't")) { w.confirm(false) }.buttonStyle(PillStyle(fill: p.raised, ink: p.ink, wide: true))
        }
        .padding(24).frame(maxWidth: .infinity, maxHeight: .infinity).background(p.ground.ignoresSafeArea()).presentationDetents([.height(340), .medium])
    }
}

extension Wunoo.Code: Identifiable { var id: String { peer + code } }

/// The camera, until it sees a code of Wunoo.
private struct Scanner: UIViewRepresentable {
    let found: (String) -> Void

    final class Lens: UIView, AVCaptureMetadataOutputObjectsDelegate {
        private let session = AVCaptureSession()
        private var found: ((String) -> Void)?
        override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }

        init(_ found: @escaping (String) -> Void) {
            self.found = found
            super.init(frame: .zero)
            let output = AVCaptureMetadataOutput()
            guard let camera = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: camera),
                  session.canAddInput(input), session.canAddOutput(output) else { return }
            session.addInput(input)
            session.addOutput(output)
            output.setMetadataObjectsDelegate(self, queue: .main)
            output.metadataObjectTypes = [.qr]
            let preview = layer as? AVCaptureVideoPreviewLayer
            preview?.session = session
            preview?.videoGravity = .resizeAspectFill
            DispatchQueue.global(qos: .userInitiated).async { [session] in session.startRunning() }
        }

        required init?(coder: NSCoder) { nil }

        func stop() { DispatchQueue.global().async { [session] in session.stopRunning() } }

        func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput all: [AVMetadataObject], from connection: AVCaptureConnection) {
            guard let link = all.lazy.compactMap({ ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue }).first(where: { $0.hasPrefix("wunoo:") }) else { return }
            found?(link)
            found = nil
        }
    }

    func makeUIView(context: Context) -> Lens { Lens(found) }
    func updateUIView(_ v: Lens, context: Context) {}
    static func dismantleUIView(_ v: Lens, coordinator: ()) { v.stop() }
}
