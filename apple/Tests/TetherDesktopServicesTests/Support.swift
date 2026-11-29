import Foundation

@testable import TetherDesktopServices

/// A keychain a test can have.
///
/// The real one is the system's, and nothing here may reach it: a unit test
/// that asks for the login keychain gets a prompt on a developer's machine and
/// a refusal on a build server. So no test in this target constructs
/// `Keychain`; every one passes this instead.
final class MemorySecrets: SecretStore, @unchecked Sendable {
  private let lock = NSLock()
  private var items: [UUID: String] = [:]

  func password(for item: UUID) throws -> String? {
    lock.withLock { items[item] }
  }

  /// What the desktop would have kept.
  func put(_ value: String, for item: UUID) {
    lock.withLock { items[item] = value }
  }
}
