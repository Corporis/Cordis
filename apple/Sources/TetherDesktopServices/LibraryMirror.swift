import Foundation
import Observation

/// A host as the desktop hands the library over (Decisions/0029): what a
/// device approval and a password manager's import need of it. The digest
/// is the desktop's; nothing here computes one.
struct LibraryHost: Decodable, Equatable, Identifiable, Sendable {
  var id: UUID
  var label: String
  var hostname: String
  var port: UInt16
  var username: String
  var securityDigest: String
  /// Settled, and approved as it now stands.
  var approved: Bool
  var password: Bool
  var key: Bool
  var code: Bool
  var otpCredential: UUID?
  var otpSecret: UUID?
  var approvalDevice: UUID?
}

/// A record waiting to go up, with the secrets it carries: `""` withdraws
/// one, absent leaves it.
struct OutgoingRecord: Decodable, Equatable, Sendable {
  var id: UUID
  /// The profile as the record carries it: the desktop's text, sent whole.
  var profile: String
  var deleted: Bool
  var systemFields: Data?
  var privateKey: String?
  var password: String?
  var code: String?
}

/// The library as the desktop hands it over.
struct LibraryView: Decodable {
  var scope: String
  var hosts: [LibraryHost]
  var outbox: [OutgoingRecord]
  var conflicts: Int
  var trust: DeviceTrustState
  var syncState: Data?
}

/// The host library as the Apple services see it: a copy the desktop hands
/// over, and the changes iCloud, device trust and a password manager bring,
/// queued for the desktop to take. The desktop is the library's one
/// writer; nothing here opens its database.
@MainActor
@Observable
final class LibraryMirror {
  private(set) var view: LibraryView?
  /// Device trust as the library holds it, with this side's queued
  /// changes laid over it until the desktop takes them.
  private(set) var trust = DeviceTrustState()
  @ObservationIgnored private(set) var changes: [[String: Any]] = []
  /// Set when iCloud needs the library as it stands: read before sending.
  private(set) var wanted = false
  private(set) var syncStatus = "Saved on this device"
  /// Why the last attempt to synchronize could not, when it could not.
  private(set) var syncFailure: String?
  private(set) var lastSynced: Date?
  /// A sync the person asked for is running.
  private(set) var syncing = false
  private(set) var credentials: DeviceCredentialStore
  private(set) var keyBindings: KeyBindingStore?
  private(set) var continuity: ContinuityService?
  /// Nearby handoff. A listener belongs to a window that has appeared.
  let handoff = HandoffService()
  private var cloud: HostCloudSync?
  private let allowCloud: Bool

  init(credentials: DeviceCredentialStore? = nil) {
    allowCloud = credentials == nil
    self.credentials = credentials ?? DeviceCredentialStore(secrets: Keychain(service: ""))
  }

  var scope: String { view?.scope ?? "local" }
  var hosts: [LibraryHost] { view?.hosts ?? [] }
  var outbox: [OutgoingRecord] { view?.outbox ?? [] }
  var wantsLibrary: Bool { view == nil || wanted }

  /// The library the desktop handed over. A new account's library stops
  /// what belonged to the last one.
  func adopt(_ next: LibraryView, credentialService: String?) {
    if let credentialService, allowCloud {
      credentials = DeviceCredentialStore(secrets: Keychain(service: credentialService))
    }
    let switched = view?.scope != next.scope
    view = next
    trust = next.trust
    wanted = false
    if switched {
      continuity?.stop()
      continuity = nil
      keyBindings?.switchAccount(next.scope)
      if cloud != nil { attachContinuity() }
    }
    handoff.refresh()
    cloud?.libraryArrived()
  }

  /// What is queued, handed to the desktop once.
  func take() -> [[String: Any]] {
    defer { changes = [] }
    return changes
  }

  /// A change for the desktop to apply. The sync engine's state replaces
  /// any it has not taken yet: only the latest matters.
  func queue(_ change: [String: Any]) {
    if change["kind"] as? String == "syncState" {
      changes.removeAll { $0["kind"] as? String == "syncState" }
    }
    changes.append(change)
  }

  func wantLibrary() { wanted = true }

  func requestAccount(_ scope: String, importLocal: Bool = false) {
    queue(["kind": "account", "scope": scope, "importLocal": importLocal])
  }

  /// Device trust changed here: laid over the copy at once, and queued
  /// whole. A new identity's key material goes with it, for the desktop to
  /// keep in the keychain before the library points at it.
  func changeTrust(identity: (id: UUID, material: String)? = nil,
    _ change: (inout DeviceTrustState) throws -> Void) throws {
    var next = trust
    try change(&next)
    let encoded = try JSONSerialization.jsonObject(with: JSONEncoder().encode(next))
    var queued: [String: Any] = ["kind": "trust", "trust": encoded]
    if let identity {
      queued["identity"] = ["secretID": identity.id.uuidString, "material": identity.material]
    }
    queue(queued)
    trust = next
  }

  func startSync() async {
    guard allowCloud else { return }
    if cloud == nil { cloud = HostCloudSync(mirror: self) }
    await cloud?.start()
    attachContinuity()
  }

  /// Device approvals for this account, over its iCloud database once the
  /// sync engine for it has started.
  func attachContinuity() {
    if continuity == nil { continuity = ContinuityService(mirror: self, database: cloud?.continuityDatabase) }
    else { continuity?.useDatabase(cloud?.continuityDatabase) }
  }

  /// The account is the library's: switched to once the desktop names it.
  func useKeyBindings(_ bindings: KeyBindingStore) {
    keyBindings = bindings
    if let view { bindings.switchAccount(view.scope) }
    bindings.onChange = { [weak self] in self?.cloud?.enqueue() }
  }

  /// `failure` is what went wrong, for a person who asked to sync.
  func setSyncStatus(_ text: String, failure: String? = nil) {
    syncLog.info("\(text, privacy: .public) \(failure ?? "", privacy: .public)")
    syncStatus = text
    syncFailure = failure
  }

  func didSync() {
    lastSynced = Date()
    syncFailure = nil
  }

  /// The sync button reads the whole library through iCloud again.
  func syncEverything() async {
    guard !syncing else { return }
    syncing = true
    defer { syncing = false }
    if cloud == nil { await startSync() } else { await cloud?.resynchronize() }
  }

  /// This device's signing key, for a handoff that does not go through
  /// iCloud. Nil when the identity is missing or has been revoked.
  func handoffLocal() -> HandoffPrincipal? {
    guard !trust.localRevoked, let card = trust.local, let secretID = trust.secretID,
      let stored = try? credentials.read(secretID),
      let keys = try? JSONDecoder().decode(DeviceKeyMaterial.self, from: Data(stored.utf8)) else { return nil }
    return HandoffPrincipal(card: card, keys: keys, peers: trust.peers)
  }

  /// A paired device that has not been revoked. This device is not its own peer.
  func handoffPeer(_ id: UUID) -> TrustedPeer? {
    guard id != trust.local?.id, let peer = trust.peers[id], !peer.revoked else { return nil }
    return peer
  }
}
