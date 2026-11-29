import CloudKit
import Foundation
import Testing
@testable import TetherDesktopServices

@MainActor
@Suite("Key binding sync")
struct KeyBindingSyncTests {
  private let first = "test.first"
  private let second = "test.second"

  private func isolated(_ body: (KeyBindingStore, KeyBindingStore, UserDefaults, UserDefaults) throws -> Void) rethrows {
    let names = ("binding-sync-a.\(UUID())", "binding-sync-b.\(UUID())")
    let a = UserDefaults(suiteName: names.0)!, b = UserDefaults(suiteName: names.1)!
    defer { a.removePersistentDomain(forName: names.0); b.removePersistentDomain(forName: names.1) }
    let left = KeyBindingStore(defaults: a), right = KeyBindingStore(defaults: b)
    try body(left, right, a, b)
  }

  private func change(_ key: String?, time: Double = 100, token: Int = 1) -> KeyBindingChange {
    KeyBindingChange(bindings: key.map { [KeyBinding($0, .control), nil] },
      modified: Date(timeIntervalSince1970: time),
      token: String(format: "00000000-0000-0000-0000-%012d", token))
  }

  /// Exercise exactly the record codec used by the sync engine, without
  /// accessing any Apple account or changing the CloudKit schema in tests.
  private func deliver(_ source: KeyBindingStore, to target: KeyBindingStore) throws {
    for (id, entry) in source.entries {
      let record = try KeyBindingCloudRecords.record(id, entry: entry)
      try target.receive(KeyBindingCloudRecords.change(in: record), for: id,
        systemFields: KeyBindingCloudRecords.systemFields(record))
    }
  }

  @Test("same-command edits converge by time and a stable tie breaker")
  func concurrentEdits() throws {
    try isolated { a, b, _, _ in
      let older = change("a"), newer = change("b", token: 2)
      try a.receive(older, for: first, systemFields: nil)
      try a.receive(newer, for: first, systemFields: nil)
      try b.receive(newer, for: first, systemFields: nil)
      try b.receive(older, for: first, systemFields: nil)
      #expect(a.overrides == b.overrides)
      #expect(b.entries[first]?.change == newer)
      #expect(b.pending == [first], "an older server revision leaves the winner queued for retry")
      try b.receive(newer, for: first, systemFields: nil)
      #expect(b.pending.isEmpty)
    }
  }

  @Test("clear and reset are distinct and a stale device cannot resurrect a reset")
  func resetAndClear() throws {
    try isolated { a, b, _, defaults in
      let cleared: [KeyBinding?] = [nil, KeyBinding("t", [.command, .shift])]
      a.applyDesktopOverrides([first: cleared], for: [first])
      try deliver(a, to: b)
      #expect(b.overrides[first] == cleared)
      let stale = try #require(b.entries[first]?.change)
      a.applyDesktopOverrides([:], for: [first])
      try deliver(a, to: b)
      #expect(b.overrides[first] == nil)
      #expect(b.entries[first]?.change.bindings == nil)
      try b.receive(stale, for: first, systemFields: nil)
      #expect(b.overrides[first] == nil)
      let restarted = KeyBindingStore(defaults: defaults)
      #expect(restarted.overrides[first] == nil)
      #expect(restarted.pending == [first])
    }
  }

  @Test("an in-flight acknowledgement preserves newer edits and survives relaunch")
  func outbox() throws {
    try isolated { a, _, defaults, _ in
      a.applyDesktopOverrides([first: [KeyBinding("a", .control), nil]], for: [first])
      let sent = try #require(a.entries[first]?.change)
      let record = try KeyBindingCloudRecords.record(first, entry: try #require(a.entries[first]))
      let fields = KeyBindingCloudRecords.systemFields(record)
      let both = [KeyBinding("a", .control), KeyBinding("b", .control)]
      a.applyDesktopOverrides([first: both], for: [first])
      a.didSave(sent, for: first, systemFields: fields)
      let restarted = KeyBindingStore(defaults: defaults)
      #expect(restarted.pending == [first])
      #expect(restarted.overrides[first] == both)
      restarted.didSave(try #require(restarted.entries[first]?.change), for: first, systemFields: fields)
      #expect(KeyBindingStore(defaults: defaults).pending.isEmpty)
    }
  }

  /// The desktop's `window.json` is the one store of shortcuts: what iCloud
  /// brings is handed to it once, and nothing here keeps a second copy for
  /// an app that is gone.
  @Test("what arrives is delivered to the desktop once, and no downgrade copy is written")
  func delivery() throws {
    try isolated { a, _, defaults, _ in
      a.switchAccount("icloud:A")
      try a.receive(change("c"), for: first, systemFields: nil)
      #expect(a.delivered == [first])
      let taken = a.takeDelivered()
      #expect(taken.map(\.0) == [first])
      #expect(taken.first?.1 == [KeyBinding("c", .control), nil])
      #expect(a.delivered.isEmpty)
      #expect(KeyBindingStore(defaults: defaults).delivered.isEmpty, "taken once, across launches")
      try a.receive(change("o", time: 50), for: first, systemFields: nil)
      #expect(a.delivered.isEmpty, "an older revision is not delivered")
      a.applyDesktopOverrides([second: [nil, KeyBinding("b", .control)]], for: [second])
      #expect(a.delivered.isEmpty, "the desktop's own change is not handed back")
      #expect(defaults.data(forKey: "keyBindings.v1") == nil)
    }
  }

  @Test("invalid cloud values are rejected atomically")
  func invalidRecords() throws {
    try isolated { a, _, _, _ in
      try a.receive(change("x"), for: first, systemFields: nil)
      var invalid = change("y", time: 500)
      invalid.bindings = [KeyBinding("y", [])]
      #expect(throws: (any Error).self) { try a.receive(invalid, for: first, systemFields: nil) }
      invalid.bindings = [KeyBinding("y", .control), KeyBinding("y", .control)]
      #expect(throws: (any Error).self) { try a.receive(invalid, for: first, systemFields: nil) }
      let record = try KeyBindingCloudRecords.record(first, entry: KeyBindingSyncEntry(change: invalid))
      #expect(throws: (any Error).self) { try KeyBindingCloudRecords.change(in: record) }
      #expect(a.overrides[first] == [KeyBinding("x", .control), nil])
    }
  }

}
