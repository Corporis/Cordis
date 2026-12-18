import Foundation

/// The settings that follow the Apple ID, kept in iCloud's key-value store:
/// a deleted app, a new Mac or an iPhone finds them there. The desktop owns
/// them, in `window.json`: it hands over what changed (`put`) and takes what
/// iCloud brought (`take`). Each setting is one key, its JSON as a string;
/// the store merges by key, the last writer winning, and keeps working
/// offline and with no account signed in.
@MainActor
final class SettingsCloud {
  /// The store's keys are the desktop's names behind this prefix, so nothing
  /// else kept in the store is taken for a setting.
  static let prefix = "setting."
  /// iCloud refuses a value past 1 MB; a setting is far smaller.
  static let largest = 64 * 1024

  private let store: NSUbiquitousKeyValueStore
  /// Held for the services' life, which is the app's.
  private var observer: NSObjectProtocol?
  /// iCloud changed a setting, or the desktop has not read them yet since launch.
  private(set) var changed = true

  init(store: NSUbiquitousKeyValueStore = .default) {
    self.store = store
    observer = NotificationCenter.default.addObserver(
      forName: NSUbiquitousKeyValueStore.didChangeExternallyNotification, object: store, queue: .main
    ) { [weak self] _ in
      MainActor.assumeIsolated { self?.changed = true }
    }
    store.synchronize()
  }

  /// Every setting the store holds, by the desktop's name.
  func take() -> [String: String] {
    changed = false
    var settings: [String: String] = [:]
    for (key, value) in store.dictionaryRepresentation where key.hasPrefix(Self.prefix) {
      guard let text = value as? String, text.utf8.count <= Self.largest else { continue }
      settings[String(key.dropFirst(Self.prefix.count))] = text
    }
    return settings
  }

  /// The desktop's settings that changed: written where they differ.
  func put(_ settings: [String: String]) throws {
    guard settings.allSatisfy({ !$0.key.isEmpty && $0.value.utf8.count <= Self.largest }) else {
      throw IdentityError.invalidConfiguration
    }
    var wrote = false
    for (name, text) in settings where store.string(forKey: Self.prefix + name) != text {
      store.set(text, forKey: Self.prefix + name)
      wrote = true
    }
    if wrote { store.synchronize() }
  }
}
