import AuthenticationServices
import Foundation

/// What a password manager handed over (Credential Exchange), reduced to
/// what a host can log in with: a password, a one-time-code seed, a private
/// key. Everything else in an export — passkeys, cards, notes, the items
/// that match no host — is dropped here, in memory, and never stored.
enum CredentialExchange {
  /// The secrets one exported item carries for a host.
  struct Secrets: Equatable, Sendable {
    var password: String?
    var code: TOTP?
    var privateKey: String?

    var isEmpty: Bool { password == nil && code == nil && privateKey == nil }
  }

  /// One exported item that carries something a host can use.
  struct Item: Identifiable, Equatable, Sendable {
    let id: Data
    let title: String
    let userName: String?
    /// The item's title and the hosts of its URLs, folded for comparison.
    let names: Set<String>
    let secrets: Secrets
  }

  /// An item and the host it would go to. The person decides what is kept.
  struct Choice: Identifiable, Equatable, Sendable {
    var id: Data { item.id }
    let item: Item
    var host: UUID?
    var password: Bool
    var code: Bool
    var privateKey: Bool

    var takesAnything: Bool { host != nil && (password || code || privateKey) }
  }

  static func items(in data: ASExportedCredentialData) -> [Item] {
    data.accounts.flatMap(\.items).compactMap(item)
  }

  /// Every item paired with the one host it names, or with none. An item
  /// names a host when its title or a URL's host is the host's name or
  /// address, and its user name is the host's — a shared name alone, with
  /// another account, is somebody else's login. Two items naming one host
  /// leave it to the person.
  static func choices(for items: [Item], hosts: [LibraryHost]) -> [Choice] {
    var claimed: [UUID: Int] = [:]
    let named: [UUID?] = items.map { item in
      let found = hosts.filter { Self.matches(item, $0) }
      guard found.count == 1, let host = found.first else { return nil }
      claimed[host.id, default: 0] += 1
      return host.id
    }
    return zip(items, named).map { item, match in
      let id = match.flatMap { claimed[$0] == 1 ? $0 : nil }
      let host = id.flatMap { id in hosts.first { $0.id == id } }
      return choice(item, for: host)
    }
  }

  /// The item on that host, choosing what the host does not have yet. What
  /// it has is replaced only when the person turns it on.
  static func choice(_ item: Item, for host: LibraryHost?) -> Choice {
    Choice(item: item, host: host?.id,
      password: item.secrets.password != nil && host?.password != true,
      code: item.secrets.code != nil && host?.code != true,
      privateKey: item.secrets.privateKey != nil && host?.key != true)
  }

  /// The library holds no `localhost`: every host it hands over is one to match.
  static func matches(_ item: Item, _ host: LibraryHost) -> Bool {
    guard let user = item.userName, user == host.username else { return false }
    return !item.names.isDisjoint(with: [fold(host.label), fold(host.hostname)].filter { !$0.isEmpty })
  }

  /// What the desktop is handed for a choice: the secrets taken, nothing else.
  static func adoption(_ choice: Choice) -> [String: Any]? {
    guard let host = choice.host, choice.takesAnything else { return nil }
    var item: [String: Any] = ["host": host.uuidString]
    let secrets = choice.item.secrets
    if choice.password, let password = secrets.password { item["password"] = password }
    if choice.code, let code = secrets.code { item["code"] = code.stored }
    if choice.privateKey, let key = secrets.privateKey { item["privateKey"] = key }
    return item
  }

  private static func item(_ item: ASImportableItem) -> Item? {
    var secrets = Secrets()
    var users: [String] = []
    for credential in item.credentials {
      switch credential {
      case .basicAuthentication(let login):
        if let user = login.userName?.value, !user.isEmpty { users.append(user) }
        if let password = login.password?.value, !password.isEmpty, password.utf8.count <= 4096 {
          secrets.password = secrets.password ?? password
        }
      case .totp(let totp):
        if let user = totp.userName, !user.isEmpty { users.append(user) }
        if let algorithm = algorithm(totp.algorithm),
          let code = try? TOTP(secret: totp.secret, algorithm: algorithm, digits: Int(totp.digits), period: Int(totp.period)) {
          secrets.code = secrets.code ?? code
        }
      case .sshKey(let key):
        secrets.privateKey = secrets.privateKey ?? privateKey(key.privateKey)
      default:
        continue
      }
    }
    guard !secrets.isEmpty else { return nil }
    let hosts = (item.scope?.urls ?? []).compactMap { $0.host() ?? URL(string: "ssh://" + $0.absoluteString)?.host() }
    let names = Set(([item.title] + hosts).map(fold).filter { !$0.isEmpty })
    return Item(id: item.id, title: item.title, userName: users.first, names: names, secrets: secrets)
  }

  private static func algorithm(_ algorithm: ASImportableCredential.TOTP.Algorithm) -> TOTP.Algorithm? {
    switch algorithm {
    case .sha1: .sha1
    case .sha256: .sha256
    case .sha512: .sha512
    @unknown default: nil
    }
  }

  /// The format names the key PKCS#8 DER; a manager that hands over the
  /// text of a key file instead is taken at its word too. Either way it is
  /// PEM by the time it reaches the keychain, as every other key there is.
  static func privateKey(_ data: Data) -> String? {
    if let text = String(data: data, encoding: .utf8), looksLikePrivateKey(text) {
      return text.trimmingCharacters(in: .whitespacesAndNewlines) + "\n"
    }
    guard !data.isEmpty, data.count <= 16 * 1024, data.first == 0x30 else { return nil }
    let body = data.base64EncodedString(options: [.lineLength64Characters, .endLineWithLineFeed])
    return "-----BEGIN PRIVATE KEY-----\n\(body)\n-----END PRIVATE KEY-----\n"
  }

  /// PEM text of a private key, and not too long to be one: a guard on
  /// what an export holds before it is offered at all.
  static func looksLikePrivateKey(_ text: String) -> Bool {
    let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
    return trimmed.utf8.count <= 64 * 1024 && trimmed.contains("-----BEGIN ")
      && trimmed.contains("PRIVATE KEY") && trimmed.contains("-----END ")
  }

  private static func fold(_ name: String) -> String {
    name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
  }
}
