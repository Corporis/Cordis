import Foundation

/// A host key someone already accepted: the app's own pins, which the
/// desktop keeps (`desktop/core/src/known_hosts.rs`) and this only reads.
struct KnownHost: Codable, Hashable {
  /// `host:port` — the thing a key belongs to.
  var endpoint: String
  var algorithm: String
  var fingerprint: String
  var source: String?
}

enum KnownHosts {
  /// The pins, as a device approval checks the host key another device
  /// verified. Read, never written. No file is no pins; a file that will
  /// not read is an error, and the approval it was for is refused with it.
  static func load(_ location: URL? = nil) throws -> [KnownHost] {
    let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
    guard let file = location ?? support?.appending(path: "Tether/known_hosts.json") else { return [] }
    guard FileManager.default.fileExists(atPath: file.path) else { return [] }
    return try JSONDecoder().decode([KnownHost].self, from: Data(contentsOf: file))
  }
}
