import LocalAuthentication

/// Whoever holds this device proves that it is theirs, with their face, their finger or its code.
enum Owner {
    static func proves(_ needed: Bool, _ why: String) async -> Bool {
        if !needed { return true }
        return (try? await LAContext().evaluatePolicy(.deviceOwnerAuthentication, localizedReason: why)) == true
    }
}
