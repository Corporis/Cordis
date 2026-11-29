import Foundation
import Security

enum SecretError: LocalizedError {
  case refused(OSStatus)

  var errorDescription: String? {
    switch self {
    case .refused(let status):
      let detail = SecCopyErrorMessageString(status, nil) as String? ?? "error \(status)"
      return "The keychain refused: \(detail)"
    }
  }
}

/// Where this device's own secrets are read from, for the code that does not
/// care which keychain it is: a test passes one in memory, and nothing in a
/// test suite reaches the system keychain.
protocol SecretStore: Sendable {
  /// `nil` when nothing is stored, which is not an error.
  func password(for item: UUID) throws -> String?
}

/// The system keychain, read. The desktop is the only one that writes
/// these items (Decisions/0029); it names the service, so both sides agree.
struct Keychain: SecretStore {
  let service: String
  let dataProtection: Bool

  init(service: String, dataProtection: Bool = true) {
    self.service = service
    self.dataProtection = dataProtection
  }

  func password(for item: UUID) throws -> String? {
    var query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: service,
      kSecAttrAccount as String: item.uuidString,
      kSecReturnData as String: true,
      kSecMatchLimit as String: kSecMatchLimitOne,
    ]
    if dataProtection { query[kSecUseDataProtectionKeychain as String] = true }
    var found: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &found)
    if status == errSecItemNotFound {
      // An item saved before the data-protection keychain is still read.
      return dataProtection ? try Keychain(service: service, dataProtection: false).password(for: item) : nil
    }
    guard status == errSecSuccess else { throw SecretError.refused(status) }
    return (found as? Data).flatMap { String(data: $0, encoding: .utf8) }
  }
}
