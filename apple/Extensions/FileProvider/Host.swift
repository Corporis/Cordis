import FileProvider
import Foundation
import Security

/// The Rust side (`desktop/file-provider`): one request in, one reply out.
@_silgen_name("cordis_file_provider_v1")
private func cordis_file_provider_v1(_ request: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
@_silgen_name("cordis_file_provider_free")
private func cordis_file_provider_free(_ reply: UnsafeMutablePointer<CChar>?)

/// One host's files, reached as the desktop's snapshot says: its address,
/// the host keys this device trusts, and the keychain items it logs in
/// with, which this extension reads from the app's own keychain group.
struct Host: Sendable {
  let id: String

  /// The snapshot's keychain item (`cordis_desktop_core::shared_hosts`).
  private static let service = "Roy-Kid.Cordis.shared-hosts"
  private static let account = "hosts"

  /// `operation` done on the host, blocking: the reply's value, or the
  /// error the Files app is told.
  func perform(_ operation: [String: Any]) throws -> Any {
    guard let text = Self.read(service: Self.service, account: Self.account),
      let snapshot = try? JSONSerialization.jsonObject(with: Data(text.utf8))
    else { throw Self.failure("app", "Open Cordis to see these files.") }
    var request = operation
    request["snapshot"] = snapshot
    request["host"] = id
    request["secrets"] = Self.secrets(for: id, in: snapshot)
    let body = try JSONSerialization.data(withJSONObject: request)
    let raw = String(decoding: body, as: UTF8.self).withCString { cordis_file_provider_v1($0) }
    defer { cordis_file_provider_free(raw) }
    guard let raw,
      let reply = try? JSONSerialization.jsonObject(with: Data(String(cString: raw).utf8)) as? [String: Any]
    else { throw Self.failure("other", "Cordis gave no answer.") }
    if let error = reply["error"] as? String {
      throw Self.failure(reply["kind"] as? String ?? "other", error)
    }
    return reply["value"] ?? NSNull()
  }

  func item(_ operation: [String: Any]) throws -> Item {
    guard let value = try perform(operation) as? [String: Any], let item = Item(value)
    else { throw Self.failure("other", "Cordis gave no answer.") }
    return item
  }

  /// The keychain items the snapshot names for host `id`, read.
  private static func secrets(for id: String, in snapshot: Any) -> [[String: String]] {
    let hosts = (snapshot as? [String: Any])?["hosts"] as? [[String: Any]] ?? []
    guard let host = hosts.first(where: { $0["id"] as? String == id }) else { return [] }
    let code = host["code"] as? [String: Any]
    let items = [host["key"], host["password"], code?["seed"]].compactMap { $0 as? [String: String] }
    return items.compactMap { item in
      guard let service = item["service"], let account = item["account"],
        let value = read(service: service, account: account)
      else { return nil }
      return ["service": service, "account": account, "value": value]
    }
  }

  /// A generic password in the data-protection keychain, as the app keeps it.
  private static func read(service: String, account: String) -> String? {
    let query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: service,
      kSecAttrAccount as String: account,
      kSecUseDataProtectionKeychain as String: true,
      kSecReturnData as String: true,
      kSecMatchLimit as String: kSecMatchLimitOne,
    ]
    var found: CFTypeRef?
    guard SecItemCopyMatching(query as CFDictionary, &found) == errSecSuccess,
      let data = found as? Data
    else { return nil }
    return String(data: data, encoding: .utf8)
  }

  /// The Files app's error for the Rust side's `kind`.
  static func failure(_ kind: String, _ text: String) -> NSError {
    let info = [NSLocalizedDescriptionKey: text]
    switch kind {
    case "app":
      return NSError(domain: NSFileProviderErrorDomain, code: NSFileProviderError.notAuthenticated.rawValue, userInfo: info)
    case "missing":
      return NSError(domain: NSFileProviderErrorDomain, code: NSFileProviderError.noSuchItem.rawValue, userInfo: info)
    case "exists":
      return NSError(domain: NSFileProviderErrorDomain, code: NSFileProviderError.filenameCollision.rawValue, userInfo: info)
    case "unreachable":
      return NSError(domain: NSFileProviderErrorDomain, code: NSFileProviderError.serverUnreachable.rawValue, userInfo: info)
    case "denied":
      return NSError(domain: NSCocoaErrorDomain, code: NSFileWriteNoPermissionError, userInfo: info)
    default:
      return NSError(domain: NSCocoaErrorDomain, code: NSFileReadUnknownError, userInfo: info)
    }
  }
}

/// The empty identifier is the login's home: the root.
extension NSFileProviderItemIdentifier {
  init(path: String) {
    self = path.isEmpty ? .rootContainer : NSFileProviderItemIdentifier(path)
  }

  /// The far side's path; the root, the trash and the working set are the home.
  var path: String {
    self == .rootContainer || self == .trashContainer || self == .workingSet ? "" : rawValue
  }
}
