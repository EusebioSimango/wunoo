import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// Asks for photos or files, and sends them to that device.
private struct HandsOver: ViewModifier {
    @EnvironmentObject private var w: Wunoo
    @Binding var asks: Bool
    let to: String
    @State private var photos = false
    @State private var files = false
    @State private var picked: [PhotosPickerItem] = []

    func body(content: Content) -> some View {
        content
            .confirmationDialog(say("Send to {}", w.nameOf(to)), isPresented: $asks, titleVisibility: .visible) {
                Button(say("Photos")) { photos = true }
                Button(say("Files")) { files = true }
            }
            .photosPicker(isPresented: $photos, selection: $picked, preferredItemEncoding: .current)
            .fileImporter(isPresented: $files, allowedContentTypes: [.item], allowsMultipleSelection: true) { r in
                guard let all = try? r.get() else { return }
                let w = w, to = to
                Task.detached {
                    let copies = all.compactMap { try? Outbox.take($0) }
                    await w.give(copies, to: to)
                }
            }
            .onChange(of: picked) { items in
                guard !items.isEmpty else { return }
                picked = []
                let w = w, to = to
                Task {
                    var copies: [URL] = []
                    for i in items { if let c = try? await i.loadTransferable(type: Copy.self) { copies.append(c.file) } }
                    if copies.isEmpty { w.say(toast: say("That cannot be read")) }
                    w.give(copies, to: to)
                }
            }
    }
}

extension View {
    func giving(when: Binding<Bool>, to: String) -> some View { modifier(HandsOver(asks: when, to: to)) }
}

/// A photo or a video as it is, and not made smaller.
private struct Copy: Transferable {
    let file: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .movie) { Copy(file: try Outbox.take($0.file)) }
        FileRepresentation(importedContentType: .image) { Copy(file: try Outbox.take($0.file)) }
    }
}
