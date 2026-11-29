import Foundation
import Observation

struct KeyModifiers: OptionSet, Codable, Hashable {
  let rawValue: Int
  static let control = Self(rawValue: 1 << 0)
  static let option = Self(rawValue: 1 << 1)
  static let shift = Self(rawValue: 1 << 2)
  static let command = Self(rawValue: 1 << 3)
  static let all: Self = [.control, .option, .shift, .command]
}

/// A logical key, independent of a physical keyboard layout. Option is Meta/Alt.
struct KeyBinding: Codable, Hashable {
  let key: String
  let modifiers: KeyModifiers

  init(_ key: String, _ modifiers: KeyModifiers = .command) {
    self.key = key.lowercased()
    self.modifiers = modifiers.intersection(.all)
  }

  static let namedKeys: Set<String> = [
    "left", "right", "up", "down", "return", "tab", "space", "escape",
    "backspace", "delete", "home", "end", "pageup", "pagedown",
  ]

  var isFunctionKey: Bool {
    guard key.hasPrefix("f"), let number = Int(key.dropFirst()) else { return false }
    return (1...20).contains(number) && key == "f\(number)"
  }

  var isValid: Bool {
    let character = key.count == 1 && key.unicodeScalars.allSatisfy {
      !CharacterSet.controlCharacters.contains($0) && !CharacterSet.whitespacesAndNewlines.contains($0)
    }
    return key == key.lowercased() && modifiers.subtracting(.all).isEmpty
      && (character || Self.namedKeys.contains(key) || isFunctionKey)
      && (!modifiers.intersection([.control, .option, .command]).isEmpty || isFunctionKey)
  }
}

/// The sync outbox for shortcuts, partitioned by Apple account. The
/// shortcuts themselves are the desktop's, in `window.json`: it says what
/// changed (`applyDesktopOverrides`), and takes what iCloud brought
/// (`takeDelivered`).
@MainActor @Observable
final class KeyBindingStore {
  static let syncPreferenceKey = "keyBindings.sync.v1"
  private var archive: KeyBindingArchive
  private let defaults: UserDefaults
  @ObservationIgnored var onChange: (() -> Void)?

  var account: String { archive.account }
  var entries: [String: KeyBindingSyncEntry] { archive.accounts[account] ?? [:] }
  var overrides: [String: [KeyBinding?]] { entries.compactMapValues(\.change.bindings) }
  var pending: [String] { entries.filter { $0.value.dirty }.keys.sorted() }
  var needsInitialCloudFetch: Bool { !archive.initializedAccounts.contains(account) }
  /// Commands whose shortcut iCloud changed and the desktop has not taken.
  var delivered: [String] { entries.filter { $0.value.undelivered == true }.keys.sorted() }

  init(defaults: UserDefaults = .standard) {
    self.defaults = defaults
    var saved = defaults.data(forKey: Self.syncPreferenceKey)
      .flatMap { try? JSONDecoder().decode(KeyBindingArchive.self, from: $0) } ?? KeyBindingArchive()
    saved.accounts = saved.accounts.mapValues { $0.filter { $0.value.change.isValid } }
    archive = saved
  }

  /// What iCloud brought, handed to the desktop once: each command and its
  /// pair, `nil` for its defaults.
  func takeDelivered() -> [(String, [KeyBinding?]?)] {
    let taken = delivered.compactMap { id in entries[id].map { (id, $0.change.bindings) } }
    guard !taken.isEmpty else { return [] }
    for (id, _) in taken { archive.accounts[account]?[id]?.undelivered = nil }
    persist()
    return taken
  }

  func applyDesktopOverrides(_ values: [String: [KeyBinding?]], for ids: [String]) {
    for id in ids {
      let next = values[id]
      guard overrides[id] != next else { continue }
      if let next {
        guard next.count == 2, next.compactMap({ $0 }).allSatisfy(\.isValid),
          Set(next.compactMap({ $0 })).count == next.compactMap({ $0 }).count else { continue }
      }
      change(id, bindings: next)
    }
  }

  func switchAccount(_ account: String) {
    guard account != archive.account else { return }
    archive.account = account
    if account.hasPrefix("icloud:") {
      var target = entries
      for (id, entry) in archive.accounts["local"] ?? [:] {
        if target[id] == nil || entry.change.isNewer(than: target[id]!.change) {
          target[id] = KeyBindingSyncEntry(change: entry.change)
        }
      }
      // The account's shortcuts become the desktop's.
      archive.accounts[account] = target.mapValues { entry in
        var delivering = entry
        delivering.undelivered = true
        return delivering
      }
      // Move the local outbox once; signing into a different account cannot
      // export the previous account's settings or reimport stale preferences.
      archive.accounts["local"] = [:]
    }
    persist()
  }

  func receive(_ change: KeyBindingChange, for id: String, systemFields: Data?) throws {
    guard change.isValid else { throw IdentityError.invalidConfiguration }
    let local = entries[id]?.change
    let keepingLocal = local.map { $0.isNewer(than: change) } ?? false
    let arrived = !keepingLocal && local?.bindings != change.bindings
    archive.accounts[account, default: [:]][id] = KeyBindingSyncEntry(
      change: keepingLocal ? local! : change, dirty: keepingLocal, systemFields: systemFields,
      undelivered: arrived ? true : entries[id]?.undelivered)
    persist()
  }

  func didFetchCloud() {
    guard needsInitialCloudFetch else { return }
    archive.initializedAccounts.insert(account)
    persist()
  }

  func didSave(_ sent: KeyBindingChange, for id: String, systemFields: Data) {
    guard var current = entries[id] else { return }
    // An edit made while a save was in flight stays in the outbox.
    current.systemFields = systemFields
    current.dirty = current.change != sent
    archive.accounts[account, default: [:]][id] = current
    persist()
  }

  func prepareReupload() {
    archive.accounts[account] = entries.mapValues { KeyBindingSyncEntry(change: $0.change) }
    persist()
  }

  func removeCloudRecords(_ ids: [String]) {
    guard !ids.isEmpty else { return }
    for id in ids { archive.accounts[account]?[id] = nil }
    persist()
  }

  func retryMissingRecord(_ id: String) {
    guard let current = entries[id] else { return }
    archive.accounts[account]?[id] = KeyBindingSyncEntry(change: current.change)
    persist()
  }

  private func change(_ id: String, bindings: [KeyBinding?]?) {
    let latest = entries.values.map(\.change.modified).max() ?? .distantPast
    let modified = max(Date(), latest.addingTimeInterval(0.001))
    archive.accounts[account, default: [:]][id] = KeyBindingSyncEntry(
      change: KeyBindingChange(bindings: bindings, modified: modified, token: UUID().uuidString),
      systemFields: entries[id]?.systemFields)
    persist()
    onChange?()
  }

  private func persist() {
    if let data = try? JSONEncoder().encode(archive) {
      defaults.set(data, forKey: Self.syncPreferenceKey)
    }
  }
}
