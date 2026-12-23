import Foundation
import Security

/// The sign-in kept in the Keychain as one generic-password item, readable only on this device after the first
/// unlock (the relay socket reconnects in the background of a running app).
public struct KeychainTokenStore: TokenStore {
    public let service: String
    public let account: String

    public init(service: String = "dev.splitgrid.remote.auth", account: String = "workos") {
        self.service = service
        self.account = account
    }

    private var query: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: account]
    }

    public func load() -> StoredAuth? {
        var q = query
        q[kSecReturnData as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let data = out as? Data else { return nil }
        return try? JSONDecoder().decode(StoredAuth.self, from: data)
    }

    public struct KeychainError: Error, CustomStringConvertible {
        public let status: OSStatus
        public var description: String { "Keychain error \(status)" }
    }

    public func save(_ auth: StoredAuth?) throws {
        guard let auth else {
            let st = SecItemDelete(query as CFDictionary)
            if st != errSecSuccess && st != errSecItemNotFound { throw KeychainError(status: st) }
            return
        }
        let data = try JSONEncoder().encode(auth)
        let attrs: [String: Any] = [
            kSecValueData as String: data, kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        var st = SecItemUpdate(query as CFDictionary, attrs as CFDictionary)
        if st == errSecItemNotFound {
            var q = query
            q.merge(attrs) { _, new in new }
            st = SecItemAdd(q as CFDictionary, nil)
        }
        if st != errSecSuccess { throw KeychainError(status: st) }
    }
}
