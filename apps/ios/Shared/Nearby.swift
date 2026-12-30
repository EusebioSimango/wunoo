import Foundation

/// Finds the other devices on the network, and says there that this one is here. On every other system the
/// core does so itself, but iOS wants to do it for its apps, and the core is told.
@MainActor final class Nearby: NSObject {
    private let type = "_wunoo._udp."
    private var said: NetService?
    private var looks: NetServiceBrowser?
    /// They have to be held while their addresses are looked up.
    private var found: [String: NetService] = [:]
    private let onFound: (_ id: String, _ name: String, _ kind: String, _ addresses: [String]) -> Void
    private let onLost: (String) -> Void

    init(id: String, name: String, kind: String, port: UInt16,
         found: @escaping (String, String, String, [String]) -> Void, lost: @escaping (String) -> Void) {
        onFound = found
        onLost = lost
        super.init()
        let s = NetService(domain: "local.", type: type, name: String(id.prefix(20)), port: Int32(port))
        s.setTXTRecord(NetService.data(fromTXTRecord: ["id": Data(id.utf8), "n": Data(name.utf8), "k": Data(kind.utf8), "v": Data("1".utf8)]))
        s.publish()
        said = s
        let b = NetServiceBrowser()
        b.delegate = self
        b.searchForServices(ofType: type, inDomain: "local.")
        looks = b
    }

    func stop() {
        looks?.stop()
        said?.stop()
        found.values.forEach { $0.stop() }
        found = [:]
    }

    private func resolved(_ s: NetService) {
        guard let txt = s.txtRecordData().map(NetService.dictionary(fromTXTRecord:)) else { return }
        let word = { (k: String) in txt[k].flatMap { String(data: $0, encoding: .utf8) } }
        guard let id = word("id") else { return }
        onFound(id, word("n") ?? s.name, word("k") ?? "", (s.addresses ?? []).compactMap(address))
    }
}

// All of it comes on the thread that began it, and that is the main one.
extension Nearby: NetServiceBrowserDelegate, NetServiceDelegate {
    nonisolated func netServiceBrowser(_ browser: NetServiceBrowser, didFind service: NetService, moreComing: Bool) {
        MainActor.assumeIsolated {
            guard service.name != said?.name else { return }
            found[service.name] = service
            service.delegate = self
            service.resolve(withTimeout: 10)
        }
    }

    nonisolated func netServiceBrowser(_ browser: NetServiceBrowser, didRemove service: NetService, moreComing: Bool) {
        MainActor.assumeIsolated {
            found.removeValue(forKey: service.name)?.stop()
            onLost(service.name)
        }
    }

    nonisolated func netServiceDidResolveAddress(_ sender: NetService) { MainActor.assumeIsolated { resolved(sender) } }
}

/// As the core reads it. Those of IPv6 that need the name of a network with them are left out.
private func address(_ data: Data) -> String? {
    data.withUnsafeBytes { raw -> String? in
        guard let sa = raw.baseAddress?.assumingMemoryBound(to: sockaddr.self) else { return nil }
        var (host, port) = ([CChar](repeating: 0, count: Int(NI_MAXHOST)), [CChar](repeating: 0, count: Int(NI_MAXSERV)))
        guard getnameinfo(sa, socklen_t(data.count), &host, socklen_t(host.count), &port, socklen_t(port.count), NI_NUMERICHOST | NI_NUMERICSERV) == 0
        else { return nil }
        let (h, p) = (String(cString: host), String(cString: port))
        if h.contains("%") { return nil }
        return h.contains(":") ? "[\(h)]:\(p)" : "\(h):\(p)"
    }
}
