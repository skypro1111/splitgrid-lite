import Foundation
import SplitGridKit
import UIKit

/// The app delegate, only for the push token callbacks, which SwiftUI has no hook for.
final class AppDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
        RemotePush.shared.arrived(deviceTokenHex(deviceToken))
    }

    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: Error) {
        RemotePush.shared.failed(error.localizedDescription)
    }
}

/// This phone's APNs device token (PROTOCOL.md, "Push"): asked for while the relay can push natively, then sent to
/// it by `AppModel`. A build without the push entitlement (a free Apple team) fails here and gets no pushes.
@MainActor
final class RemotePush {
    static let shared = RemotePush()

    private(set) var token: String?
    private(set) var failure: String?
    /// A token arrived (each `register()` gives one, often the same) or registering failed.
    var onChange: (() -> Void)?

    /// Where the token belongs: sandbox for development signing (the simulator too), production otherwise.
    let environment: String = {
        #if targetEnvironment(simulator)
            return "sandbox"
        #else
            let url = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision")
            return apnsEnvironment(provisioningProfile: url.flatMap { try? Data(contentsOf: $0) })
        #endif
    }()

    func register() {
        UIApplication.shared.registerForRemoteNotifications()
    }

    /// Stops pushes to this phone at Apple's end, whatever the relay still keeps (sign-out, another relay, the
    /// person turned notifications off). `register()` gets a token again.
    func unregister() {
        UIApplication.shared.unregisterForRemoteNotifications()
        token = nil
    }

    fileprivate func arrived(_ hex: String) {
        token = hex
        failure = nil
        onChange?()
    }

    fileprivate func failed(_ why: String) {
        failure = why
        onChange?()
    }
}
