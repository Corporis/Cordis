import CryptoKit
import Foundation

/// Keys, seeds and this device's identity, as the desktop keeps them in the
/// keychain. Read here; written only by the desktop (Decisions/0029).
struct DeviceCredentialStore: Sendable {
  let secrets: any SecretStore
  init(secrets: any SecretStore) { self.secrets = secrets }

  func read(_ id: UUID) throws -> String {
    guard let value = try secrets.password(for: id) else { throw IdentityError.missingCredential }
    return value
  }
}

/// RFC 6238. CryptoKit supplies HMAC; only URI/base32 parsing and truncation
/// live here. The encoded seed is kept solely in Credential Store.
struct TOTP: Codable, Equatable, Sendable {
  enum Algorithm: String, Codable { case sha1 = "SHA1", sha256 = "SHA256", sha512 = "SHA512" }
  var secret: Data
  var algorithm: Algorithm = .sha1
  var digits = 6
  var period = 30

  /// A seed handed over whole — by a password manager, or another device —
  /// held to the same limits as one typed in.
  init(secret: Data, algorithm: Algorithm = .sha1, digits: Int = 6, period: Int = 30) throws {
    guard secret.count >= 10, [6, 8].contains(digits), (15...120).contains(period) else {
      throw IdentityError.invalidConfiguration
    }
    self.secret = secret
    self.algorithm = algorithm
    self.digits = digits
    self.period = period
  }

  /// What the keychain and a synchronized record hold: the seed as JSON,
  /// with its keys in order, so the same seed reads the same on every device.
  var stored: String {
    let encoder = JSONEncoder()
    encoder.outputFormatting = .sortedKeys
    return String(decoding: (try? encoder.encode(self)) ?? Data(), as: UTF8.self)
  }

  /// A stored seed, checked again: what arrives from elsewhere is not trusted.
  init(stored text: String) throws {
    let decoded = try JSONDecoder().decode(TOTP.self, from: Data(text.utf8))
    try self.init(secret: decoded.secret, algorithm: decoded.algorithm, digits: decoded.digits, period: decoded.period)
  }

  init(importing text: String) throws {
    var seed = text.trimmingCharacters(in: .whitespacesAndNewlines)
    if seed.lowercased().hasPrefix("otpauth:") {
      guard let uri = URLComponents(string: seed), uri.scheme?.lowercased() == "otpauth", uri.host == "totp" else { throw IdentityError.invalidConfiguration }
      let pairs = uri.queryItems ?? []
      guard Set(pairs.map(\.name)).count == pairs.count else { throw IdentityError.invalidConfiguration }
      let values = Dictionary(uniqueKeysWithValues: pairs.map { ($0.name, $0.value ?? "") })
      guard let value = values["secret"] else { throw IdentityError.invalidConfiguration }
      seed = value
      if let value = values["algorithm"] {
        guard let parsed = Algorithm(rawValue: value.uppercased()) else { throw IdentityError.invalidConfiguration }
        algorithm = parsed
      }
      if let value = values["digits"] { guard let parsed = Int(value) else { throw IdentityError.invalidConfiguration }; digits = parsed }
      if let value = values["period"] { guard let parsed = Int(value) else { throw IdentityError.invalidConfiguration }; period = parsed }
    }
    guard [6, 8].contains(digits), (15...120).contains(period) else { throw IdentityError.invalidConfiguration }
    let alphabet = Array("ABCDEFGHIJKLMNOPQRSTUVWXYZ234567")
    var buffer: UInt32 = 0
    var bits = 0
    var bytes = Data()
    var padded = false
    for character in seed.uppercased().filter({ !$0.isWhitespace }) {
      if character == "=" { padded = true; continue }
      guard !padded, let value = alphabet.firstIndex(of: character) else { throw IdentityError.invalidConfiguration }
      buffer = (buffer << 5) | UInt32(value); bits += 5
      if bits >= 8 { bits -= 8; bytes.append(UInt8((buffer >> bits) & 255)) }
    }
    guard bytes.count >= 10, bits < 5, (buffer & ((1 << bits) - 1)) == 0 else { throw IdentityError.invalidConfiguration }
    secret = bytes
  }

  func code(at date: Date = Date()) throws -> String {
    guard date.timeIntervalSince1970 >= 0, [6, 8].contains(digits), period > 0 else { throw IdentityError.invalidConfiguration }
    var counter = UInt64(date.timeIntervalSince1970 / Double(period)).bigEndian
    let message = withUnsafeBytes(of: &counter) { Data($0) }
    let key = SymmetricKey(data: secret)
    let digest: [UInt8]
    switch algorithm {
    case .sha1: digest = Array(HMAC<Insecure.SHA1>.authenticationCode(for: message, using: key))
    case .sha256: digest = Array(HMAC<SHA256>.authenticationCode(for: message, using: key))
    case .sha512: digest = Array(HMAC<SHA512>.authenticationCode(for: message, using: key))
    }
    let offset = Int(digest.last! & 15)
    let truncated = digest[offset..<offset + 4].reduce(UInt32(0)) { ($0 << 8) | UInt32($1) } & 0x7fffffff
    let divisor: UInt32 = digits == 8 ? 100_000_000 : 1_000_000
    return String(format: "%0*u", digits, truncated % divisor)
  }
}
