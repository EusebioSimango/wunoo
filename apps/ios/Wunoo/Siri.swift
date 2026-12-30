import AppIntents
import UIKit

/// One of the other devices, as Siri and the app Shortcuts know it.
struct DeviceEntity: AppEntity {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Device")
    static let defaultQuery = DeviceQuery()
    let id: String
    let name: String

    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(name)") }
}

struct DeviceQuery: EntityQuery {
    @MainActor private func all() async -> [DeviceEntity] {
        await Wunoo.shared.awake()
        return Wunoo.shared.paired.map { DeviceEntity(id: $0.id, name: $0.name) }
    }

    func entities(for ids: [String]) async throws -> [DeviceEntity] { await all().filter { ids.contains($0.id) } }
    func suggestedEntities() async throws -> [DeviceEntity] { await all() }
}

struct RingIntent: AppIntent {
    static let title: LocalizedStringResource = "Ring a device"
    static let description = IntentDescription("Makes one of your other devices ring until somebody finds it.")

    @Parameter(title: "Device") var device: DeviceEntity

    @MainActor func perform() async throws -> some IntentResult & ProvidesDialog {
        let w = Wunoo.shared
        let there = await w.awake(until: { w.online.contains { $0.id == device.id } })
        if there { w.ring(device.id) }
        await w.rest()
        return .result(dialog: "\(there ? say("{} is ringing", device.name) : say("{} is not reachable right now", device.name))")
    }
}

struct PauseIntent: AppIntent {
    static let title: LocalizedStringResource = "Pause everything"
    static let description = IntentDescription("Pauses what plays on all your other devices.")

    @MainActor func perform() async throws -> some IntentResult & ProvidesDialog {
        let w = Wunoo.shared
        // Each of them says what it plays as soon as it is there.
        _ = await w.awake(until: { !w.online.isEmpty && w.online.allSatisfy { w.there[$0.id] != nil } })
        let plays = w.there.flatMap { on, r in r.players.filter(\.playing).map { (on, $0) } }
        for (on, p) in plays { w.control(on, p, .pause) }
        await w.rest()
        return .result(dialog: "\(plays.isEmpty ? say("Nothing is playing on any of your devices") : say("Paused on {}", Set(plays.map { w.nameOf($0.0) }).sorted().joined(separator: ", ")))")
    }
}

struct ContinueIntent: AppIntent {
    static let title: LocalizedStringResource = "Continue here"
    static let description = IntentDescription("Brings what plays on another device to this one.")
    /// What comes is opened here, and only an app that is seen may do that.
    static let openAppWhenRun = true

    @MainActor func perform() async throws -> some IntentResult {
        let w = Wunoo.shared
        let plays = { w.there.lazy.compactMap { on, r in r.players.first(where: \.playing).map { (on, $0) } }.first }
        _ = await w.awake(until: { plays() != nil })
        if let (on, p) = plays() { w.continueHere(on, p) } else { w.say(toast: say("Nothing is playing on any of your devices")) }
        return .result()
    }
}

struct WunooShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(intent: ContinueIntent(), phrases: ["Continue here with \(.applicationName)"], shortTitle: "Continue here", systemImageName: "arrow.down.to.line")
        AppShortcut(intent: PauseIntent(), phrases: ["Pause everything with \(.applicationName)"], shortTitle: "Pause everything", systemImageName: "pause.fill")
        AppShortcut(intent: RingIntent(), phrases: ["Ring a device with \(.applicationName)", "Find my device with \(.applicationName)"], shortTitle: "Ring a device", systemImageName: "bell")
    }
}

extension Wunoo {
    /// iOS may have started the app just to do something with another device, and then it takes a moment until
    /// that is there. Returns whether it is.
    @discardableResult func awake(until: () -> Bool = { true }) async -> Bool {
        wake()
        for _ in 0..<80 {
            if known && until() { return true }
            try? await Task.sleep(for: .milliseconds(100))
        }
        return false
    }

    /// What was just said still has to go out. Nobody sees the app, so it leaves after that.
    func rest() async {
        try? await Task.sleep(for: .milliseconds(500))
        if UIApplication.shared.applicationState != .active { sleep() }
    }
}
