import CloudKit
import Foundation
import OSLog
import Security

/// What synchronization did, for Console: event kinds and counts, never a
/// host's contents.
let syncLog = Logger(subsystem: "Cordis", category: "sync")

/// CloudKit carries the library for this Apple ID: the host, and the private
/// key, password and one-time-code seed that log into it. Keychain
/// identifiers stay out of the record. All three are encrypted fields, which
/// only this Apple ID's devices can read; none of them is ever logged.
///
/// What arrives is handed to the desktop, the library's one writer
/// (Decisions/0029); what goes up is the desktop's outbox, sent as it is.
@MainActor
final class HostCloudSync: CKSyncEngineDelegate {
  private weak var store: LibraryMirror?
  private var engine: CKSyncEngine?
  private var container: CKContainer?
  private var starting = false
  /// An account change that arrived while `start` was still running.
  private var restartRequested = false
  private let zone = CKRecordZone.ID(zoneName: "CordisHosts")
  private var account: String?
  /// The account whose library the desktop is switching to; the engine
  /// starts once it has been handed over.
  private var activating: (scope: String, container: CKContainer)?
  /// Records iCloud has confirmed since the desktop last handed the
  /// library over: still in that outbox, but not to be sent again.
  private var confirmed: Set<UUID> = []
  private var failureGeneration = 0
  var continuityDatabase: CKDatabase? { engine == nil ? nil : container?.privateCloudDatabase }

  init(mirror: LibraryMirror) { store = mirror }

  func start() async {
    guard !starting else { return }
    if engine != nil { return }
    starting = true
    defer {
      starting = false
      if restartRequested {
        restartRequested = false
        Task { await self.start() }
      }
    }
    // Calling CloudKit from an ad-hoc signed binary can raise an Objective-C
    // exception. Inspect the entitlement before creating a container.
    let identifier: String
    #if os(macOS)
    guard let task = SecTaskCreateFromSelf(nil),
      let identifiers = SecTaskCopyValueForEntitlement(task, "com.apple.developer.icloud-container-identifiers" as CFString, nil) as? [String],
      let configured = identifiers.first
    else {
      store?.setSyncStatus("iCloud unavailable in this build",
        failure: "This build of Cordis is not signed for iCloud.")
      return
    }
    identifier = configured
    #else
    // iOS has no public SecTask entitlement API. A provisioned app build opts in
    // through its Info.plist; simulator/ad-hoc bundles omit this key.
    guard let configured = Bundle.main.object(forInfoDictionaryKey: "CordisCloudContainer") as? String,
      configured.hasPrefix("iCloud.") else {
      store?.setSyncStatus("iCloud unavailable in this build",
        failure: "This build of Cordis is not signed for iCloud.")
      return
    }
    identifier = configured
    #endif
    let container = CKContainer(identifier: identifier)
    self.container = container
    do {
      let status = try await container.accountStatus()
      if status == .noAccount {
        store?.requestAccount("local")
        store?.setSyncStatus("Sign in to iCloud to sync", failure: "Sign in to iCloud in Settings to sync hosts.")
        return
      }
      guard status == .available else {
        store?.setSyncStatus("iCloud temporarily unavailable; using the offline library",
          failure: "iCloud is not available right now. Try again in a moment.")
        return
      }
      let user = try await container.userRecordID()
      let scope = "icloud:" + user.recordName
      activating = (scope, container)
      // The hosts kept while signed out join this account.
      store?.requestAccount(scope, importLocal: true)
      store?.wantLibrary()
    } catch { store?.setSyncStatus("Sync failed", failure: error.localizedDescription) }
  }

  /// The desktop handed the library over: the account being switched to
  /// starts its engine, and what is waiting is queued to go up.
  func libraryArrived() {
    guard let store else { return }
    confirmed = []
    if let activating, engine == nil, store.scope == activating.scope {
      self.activating = nil
      do {
        try activate(activating.scope, container: activating.container)
        Task { await synchronize() }
      } catch { failed(error) }
      return
    }
    enqueue()
  }

  private func activate(_ scope: String, container: CKContainer) throws {
    guard let store else { return }
    account = scope
    // An older app may have advanced past records it did not understand.
    // Read the account in full once when enabling key binding sync.
    let savedState = store.keyBindings?.needsInitialCloudFetch == true ? nil : store.view?.syncState
    let state = try savedState.map { try JSONDecoder().decode(CKSyncEngine.State.Serialization.self, from: $0) }
    var configuration = CKSyncEngine.Configuration(database: container.privateCloudDatabase,
      stateSerialization: state, delegate: self)
    // Foreground sync is explicit; automatic sync also runs when the system permits.
    configuration.automaticallySync = true
    engine = CKSyncEngine(configuration)
    if state == nil { engine?.state.add(pendingDatabaseChanges: [.saveZone(CKRecordZone(zoneID: zone))]) }
    // Existing installations already have a host sync token. The preferences
    // zone must also be created when upgrading those installations.
    engine?.state.add(pendingDatabaseChanges: [.saveZone(CKRecordZone(zoneID: KeyBindingCloudRecords.zone))])
    store.attachContinuity()
    enqueue()
  }

  func enqueue() {
    guard let store, let engine, account == store.scope else { return }
    var pending = outbox.map {
      CKSyncEngine.PendingRecordZoneChange.saveRecord(CKRecord.ID(recordName: $0.id.uuidString, zoneID: zone))
    }
    let bindingIDs = Set(store.keyBindings?.pending ?? [])
    pending += bindingIDs.map {
      CKSyncEngine.PendingRecordZoneChange.saveRecord(KeyBindingCloudRecords.id($0))
    }
    // Fetching the winning server revision can clean an outbox entry before
    // its queued save is sent. Remove that save from the engine as well.
    engine.state.remove(pendingRecordZoneChanges: engine.state.pendingRecordZoneChanges.filter {
      if case .saveRecord(let id) = $0, id.zoneID == KeyBindingCloudRecords.zone {
        return !bindingIDs.contains(id.recordName)
      }
      return false
    })
    engine.state.add(pendingRecordZoneChanges: pending)
    if store.syncFailure == nil { store.setSyncStatus(pending.isEmpty ? "Synced" : "Changes waiting to sync") }
  }

  /// Forgets how far this device had read and reads the whole library
  /// again. What a person asking to sync is asking for: every host here, not
  /// what changed since a moment that may have gone wrong — a fetched batch
  /// that could not be applied is not fetched a second time otherwise.
  func resynchronize() async {
    guard let store, engine != nil else {
      await start()
      return
    }
    syncLog.info("reading the whole library again")
    engine = nil
    account = nil
    store.queue(["kind": "syncState", "data": NSNull()])
    await start()
  }

  func synchronize() async {
    guard let engine else { await start(); return }
    let failures = failureGeneration
    do {
      store?.setSyncStatus("Syncing")
      try await engine.fetchChanges()
      guard self.engine === engine else { return }
      if failures == failureGeneration { store?.keyBindings?.didFetchCloud() }
      // What was fetched is the desktop's to apply; the library it hands
      // back is what goes up next.
      store?.wantLibrary()
      enqueue()
      try await engine.sendChanges()
      guard self.engine === engine else { return }
      guard failures == failureGeneration else { return }
      let conflicts = (store?.view?.conflicts ?? 0) > 0
      let pending = !outbox.isEmpty || !(store?.keyBindings?.pending.isEmpty ?? true)
      store?.setSyncStatus(conflicts ? "Configuration conflict" : pending ? "Changes waiting to sync" : "Synced")
      store?.didSync()
    } catch { if self.engine === engine { failed(error) } }
  }

  nonisolated func handleEvent(_ event: CKSyncEngine.Event, syncEngine: CKSyncEngine) async {
    await handle(event, engine: syncEngine)
  }

  private func handle(_ event: CKSyncEngine.Event, engine: CKSyncEngine) {
    guard self.engine === engine, let store else { return }
    syncLog.debug("event \(String(describing: event).prefix(40), privacy: .public)")
    do {
      switch event {
      case .stateUpdate(let update):
        let data = try JSONEncoder().encode(update.stateSerialization)
        store.queue(["kind": "syncState", "data": data.base64EncodedString()])
      case .accountChange(let change):
        try accountChanged(change)
      case .fetchedRecordZoneChanges(let changes):
        syncLog.info("fetched \(changes.modifications.count) changed and \(changes.deletions.count) removed records")
        for modification in changes.modifications { try receive(modification.record) }
        // Cordis deletes with a tombstone, never by removing the record, so
        // a record that is simply gone went with something iCloud did.
        let gone = changes.deletions.filter { $0.recordID.zoneID == zone }
          .compactMap { UUID(uuidString: $0.recordID.recordName) }
        if !gone.isEmpty { store.queue(["kind": "vanish", "ids": gone.map(\.uuidString)]) }
        let removed = changes.deletions.filter { $0.recordID.zoneID == KeyBindingCloudRecords.zone }
          .map { $0.recordID.recordName }
        store.keyBindings?.removeCloudRecords(removed)
        engine.state.remove(pendingRecordZoneChanges: removed.map { .saveRecord(KeyBindingCloudRecords.id($0)) })
        store.wantLibrary()
      case .sentRecordZoneChanges(let changes):
        for record in changes.savedRecords {
          if record.recordID.zoneID == KeyBindingCloudRecords.zone {
            let sent = try KeyBindingCloudRecords.change(in: record)
            store.keyBindings?.didSave(sent, for: record.recordID.recordName,
              systemFields: KeyBindingCloudRecords.systemFields(record))
            continue
          }
          guard let change = carried(record, kind: "sent") else { continue }
          if let id = UUID(uuidString: record.recordID.recordName) { confirmed.insert(id) }
          store.queue(change)
        }
        for failure in changes.failedRecordSaves {
          if failure.error.code == .serverRecordChanged, let server = failure.error.serverRecord {
            try receive(server)
          } else if failure.record.recordID.zoneID == KeyBindingCloudRecords.zone,
            failure.error.code == .zoneNotFound || failure.error.code == .unknownItem {
            if failure.error.code == .zoneNotFound {
              store.keyBindings?.prepareReupload()
              engine.state.add(pendingDatabaseChanges: [.saveZone(CKRecordZone(zoneID: KeyBindingCloudRecords.zone))])
            } else {
              store.keyBindings?.retryMissingRecord(failure.record.recordID.recordName)
            }
          } else {
            failed(failure.error)
          }
        }
        store.wantLibrary()
        enqueue()
      case .fetchedDatabaseChanges(let changes):
        syncLog.info("fetched \(changes.modifications.count) changed and \(changes.deletions.count) removed zones")
        for deletion in changes.deletions where deletion.zoneID == zone {
          if deletion.reason == .encryptedDataReset {
            // Nothing was meant to be deleted; the zone's encryption was
            // reset. Put this device's copy back.
            store.queue(["kind": "reupload"])
            store.wantLibrary()
            engine.state.add(pendingDatabaseChanges: [.saveZone(CKRecordZone(zoneID: zone))])
          } else {
            // Deleted or purged on purpose: do not recreate the library from
            // stale offline data.
            store.queue(["kind": "vanish", "ids": NSNull()])
          }
        }
        for deletion in changes.deletions where deletion.zoneID == KeyBindingCloudRecords.zone {
          if deletion.reason == .encryptedDataReset {
            store.keyBindings?.prepareReupload()
            engine.state.add(pendingDatabaseChanges: [.saveZone(CKRecordZone(zoneID: KeyBindingCloudRecords.zone))])
            enqueue()
          } else {
            let ids = store.keyBindings.map { Array($0.entries.keys) } ?? []
            store.keyBindings?.removeCloudRecords(ids)
            engine.state.remove(pendingRecordZoneChanges: ids.map { .saveRecord(KeyBindingCloudRecords.id($0)) })
          }
        }
      case .sentDatabaseChanges(let changes):
        if let failure = changes.failedZoneSaves.first { failed(failure.error) }
      default: break
      }
    } catch { failed(error) }
  }

  /// A sync engine introduces itself with a sign-in to the account it
  /// started under, so a sign-in to the account already active is not a
  /// change. Anything else retires this engine, and its successor is built
  /// after this callback returns: constructing a `CKSyncEngine` inside its
  /// predecessor's delegate call deadlocks CloudKit's queue, and the system
  /// kills the app for it.
  private func accountChanged(_ change: CKSyncEngine.Event.AccountChange) throws {
    guard let store else { return }
    if case .signIn(let user) = change.changeType, "icloud:" + user.recordName == account { return }
    engine = nil
    account = nil
    activating = nil
    // Invalidate visible sessions before exposing another account's objects.
    store.requestAccount("local")
    if case .signOut = change.changeType {
      store.setSyncStatus("Sign in to iCloud to sync", failure: "Sign in to iCloud in Settings to sync hosts.")
    } else if starting {
      restartRequested = true
    } else {
      Task { await self.start() }
    }
  }

  private func receive(_ record: CKRecord) throws {
    if record.recordID.zoneID == KeyBindingCloudRecords.zone {
      try store?.keyBindings?.receive(KeyBindingCloudRecords.change(in: record),
        for: record.recordID.recordName, systemFields: KeyBindingCloudRecords.systemFields(record))
      return
    }
    guard record.recordType == "CordisHost", let change = carried(record, kind: "receive") else { return }
    store?.queue(change)
  }

  /// A host record as the desktop takes it: the profile as the text it
  /// carried, never decoded here, and each secret as it was in the record.
  private func carried(_ record: CKRecord, kind: String) -> [String: Any]? {
    guard record.recordID.zoneID == zone, let payload = record["profile"] as? Data,
      let profile = String(data: payload, encoding: .utf8) else { return nil }
    var change: [String: Any] = [
      "kind": kind, "id": record.recordID.recordName, "profile": profile,
      "deleted": (record["deleted"] as? Int64 ?? 0) != 0,
      "systemFields": Self.systemFields(record).base64EncodedString(),
    ]
    change["privateKey"] = Self.privateKey(in: record)
    change["password"] = Self.secret("password", in: record)
    change["code"] = Self.secret("code", in: record)
    return change
  }

  /// An encrypted field as text: `nil` when the record does not carry it,
  /// `""` when it withdraws it.
  static func secret(_ key: String, in record: CKRecord) -> String? {
    guard let data = record.encryptedValues[key] as? Data else { return nil }
    return String(data: data, encoding: .utf8) ?? ""
  }

  /// The encrypted field the private key is in. CloudKit will not make a
  /// plain field encrypted, nor have one name be both, so it is not
  /// `privateKey`: records written before carry the key in that plain
  /// field, which is read until the record is next written.
  static let keyField = "key"
  static let plainKeyField = "privateKey"

  static func privateKey(in record: CKRecord) -> String? {
    if let key = secret(keyField, in: record) { return key }
    guard let plain = record[plainKeyField] as? Data else { return nil }
    return String(data: plain, encoding: .utf8) ?? ""
  }

  /// Puts `key` in the record's encrypted field, or, when there is no new
  /// one, moves a plain one there: the record keeps no key in the clear.
  static func carry(privateKey key: String?, into record: CKRecord) {
    guard let key = key ?? privateKey(in: record) else { return }
    record[plainKeyField] = nil
    record.encryptedValues[keyField] = Data(key.utf8)
  }

  nonisolated func nextRecordZoneChangeBatch(_ context: CKSyncEngine.SendChangesContext,
    syncEngine: CKSyncEngine) async -> CKSyncEngine.RecordZoneChangeBatch? {
    await batch(context, engine: syncEngine)
  }

  private func batch(_ context: CKSyncEngine.SendChangesContext, engine: CKSyncEngine) -> CKSyncEngine.RecordZoneChangeBatch? {
    guard self.engine === engine, let store, store.scope == account else { return nil }
    do {
      var records = try outbox.prefix(100).compactMap { entry -> CKRecord? in
        let id = CKRecord.ID(recordName: entry.id.uuidString, zoneID: zone)
        guard context.options.scope.contains(id) else { return nil }
        let record: CKRecord
        if let data = entry.systemFields {
          let decoder = try NSKeyedUnarchiver(forReadingFrom: data)
          decoder.requiresSecureCoding = true
          defer { decoder.finishDecoding() }
          guard let restored = CKRecord(coder: decoder) else { throw IdentityError.invalidConfiguration }
          record = restored
        } else { record = CKRecord(recordType: "CordisHost", recordID: id) }
        record["profile"] = Data(entry.profile.utf8)
        record["deleted"] = Int64(entry.deleted ? 1 : 0)
        Self.carry(privateKey: entry.privateKey, into: record)
        if let password = entry.password { record.encryptedValues["password"] = Data(password.utf8) }
        if let code = entry.code { record.encryptedValues["code"] = Data(code.utf8) }
        return record
      }
      if let bindings = store.keyBindings {
        for id in bindings.pending where context.options.scope.contains(KeyBindingCloudRecords.id(id)) {
          if records.count >= 100 { break }
          if let entry = bindings.entries[id] { records.append(try KeyBindingCloudRecords.record(id, entry: entry)) }
        }
      }
      return records.isEmpty ? nil : CKSyncEngine.RecordZoneChangeBatch(recordsToSave: records)
    } catch { failed(error); return nil }
  }

  /// The desktop's outbox, without what iCloud confirmed since.
  private var outbox: [OutgoingRecord] {
    (store?.outbox ?? []).filter { !confirmed.contains($0.id) }
  }

  private func failed(_ error: Error) {
    failureGeneration += 1
    store?.setSyncStatus("Sync failed", failure: error.localizedDescription)
  }

  private static func systemFields(_ record: CKRecord) -> Data {
    let archiver = NSKeyedArchiver(requiringSecureCoding: true)
    record.encodeSystemFields(with: archiver)
    archiver.finishEncoding()
    return archiver.encodedData
  }
}
