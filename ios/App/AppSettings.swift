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

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        relayURL = defaults.string(forKey: "relayURL") ?? defaultRelayURL
        devMode = defaults.bool(forKey: "devMode")
        notify = defaults.object(forKey: "notify") == nil ? true : defaults.bool(forKey: "notify")
        relayPushes = defaults.object(forKey: "relayPushes") == nil ? defaults.bool(forKey: "barkOn") : defaults.bool(forKey: "relayPushes")
    }
}
