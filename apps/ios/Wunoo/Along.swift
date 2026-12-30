import SwiftUI

/// This device plays what another one does, at the same moment as all that play along. It belongs to the same
/// person, and nothing of this device is seen or heard elsewhere, so nobody is asked. It says so and ends with one tap.
@MainActor final class Along {
    let id, peer: String
    private let ears: Ears

    /// Nothing, if something else is heard here.
    init?(_ id: String, _ peer: String, on node: Node, over: @escaping @MainActor () -> Void) {
        (self.id, self.peer) = (id, peer)
        node.watchScreen(peer: peer, id: id, viewer: Unseen { DispatchQueue.main.async { MainActor.assumeIsolated { over() } } })
        guard let ears = Ears(node.playAlong(peer: peer)) else {
            node.stopWatching(id: id)
            return nil
        }
        self.ears = ears
    }

    func stop() { ears.stop() }
}

/// There is only sound.
private final class Unseen: Viewer, @unchecked Sendable {
    private let over: () -> Void

    init(_ over: @escaping () -> Void) { self.over = over }

    func onPicture(picture: Picture, last: Bool) -> Bool { true }
    func onShape(shape: PointerShape) {}
    func onPointer(x: Float, y: Float, shape: UInt32) {}
    func onQuiet(quiet: Bool) {}
    func onEnd() { over() }
}
