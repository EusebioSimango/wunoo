import Network
import SwiftUI

/// Says when this device joins another network, or loses the one it had.
@MainActor final class Ways: ObservableObject {
    var onChange: () -> Void = {}
    private let monitor = NWPathMonitor()
    private var before: [String]?

    init() {
        monitor.pathUpdateHandler = { [weak self] path in
            let now = path.availableInterfaces.filter { path.usesInterfaceType($0.type) }.map(\.name) + path.gateways.map { "\($0)" }
            MainActor.assumeIsolated {
                guard let self else { return }
                if let before = self.before, before != now { self.onChange() }
                self.before = now
            }
        }
        monitor.start(queue: .main)
    }

    deinit { monitor.cancel() }
}
