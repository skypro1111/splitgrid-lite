import Foundation
import Observation
import SplitGridKit

/// What the person set in Settings, kept in UserDefaults. The keys double as launch arguments for testing
/// (`-relayURL http://localhost:3123 -devMode YES`), which UserDefaults reads before the saved values.
@MainActor
@Observable
final class AppSettings {
    private let defaults: UserDefaults

    var relayURL: String { didSet { defaults.set(relayURL, forKey: "relayURL") } }
    var devMode: Bool { didSet { defaults.set(devMode, forKey: "devMode") } }
    var notify: Bool { didSet { defaults.set(notify, forKey: "notify") } }
    /// The relay pushes this user's alerts, natively or through Bark (as last seen): the app then leaves background
    /// notifications to it.
    var relayPushes: Bool { didSet { defaults.set(relayPushes, forKey: "relayPushes") } }
    /// Light, dark or as the system is; dark until the person picks another.
    var appearance: Appearance { didSet { defaults.set(appearance.rawValue, forKey: "appearance") } }
    /// The command each agent is started with from "New agent" (by protocol agent name); none set: its own.
    var agentCommands: [String: String] { didSet { defaults.set(agentCommands, forKey: "agentCommands") } }
    /// The relay's mutes as last seen, for the app's own notifications while it can't ask.
    var mutes: MuteSet { didSet { defaults.set(try? JSONEncoder().encode(mutes), forKey: "mutes") } }

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        relayURL = defaults.string(forKey: "relayURL") ?? defaultRelayURL
        devMode = defaults.bool(forKey: "devMode")
        notify = defaults.object(forKey: "notify") == nil ? true : defaults.bool(forKey: "notify")
        relayPushes = defaults.object(forKey: "relayPushes") == nil ? defaults.bool(forKey: "barkOn") : defaults.bool(forKey: "relayPushes")
        appearance = defaults.string(forKey: "appearance").flatMap(Appearance.init(rawValue:)) ?? .dark
        agentCommands = defaults.dictionary(forKey: "agentCommands") as? [String: String] ?? [:]
        mutes = defaults.data(forKey: "mutes").flatMap { try? JSONDecoder().decode(MuteSet.self, from: $0) } ?? MuteSet()
    }
}

enum Appearance: String, CaseIterable, Identifiable {
    case system, light, dark

    var id: String { rawValue }
    var label: String {
        switch self {
        case .system: "System"
        case .light: "Light"
        case .dark: "Dark"
        }
    }
}
