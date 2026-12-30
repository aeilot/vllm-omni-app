import Foundation
import Security

/// Keeps API keys in the user's keychain, one for each server.
struct KeyStore {
    struct Failure: LocalizedError {
        let status: OSStatus
        var errorDescription: String? {
            SecCopyErrorMessageString(status, nil) as String? ?? "Error \(status)"
        }
    }

    var service = "io.github.aeilot.vllm-omni.api-key"

    private func query(_ server: String) -> [CFString: Any] {
        [
            kSecClass: kSecClassGenericPassword, kSecAttrService: service,
            kSecAttrAccount: server,
        ]
    }

    /// Does not read the key, so the system has no reason to ask the user.
    func hasKey(for server: String) -> Bool {
        SecItemCopyMatching(query(server) as CFDictionary, nil) == errSecSuccess
    }

    func key(for server: String) throws -> String? {
        var query = query(server)
        query[kSecReturnData] = true
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = item as? Data else {
            throw Failure(status: status)
        }
        return String(decoding: data, as: UTF8.self)
    }

    func save(_ key: String, for server: String) throws {
        try remove(for: server)
        var item = query(server)
        item[kSecValueData] = Data(key.utf8)
        item[kSecAttrAccessible] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        let status = SecItemAdd(item as CFDictionary, nil)
        guard status == errSecSuccess else { throw Failure(status: status) }
    }

    func remove(for server: String) throws {
        let status = SecItemDelete(query(server) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw Failure(status: status)
        }
    }
}
