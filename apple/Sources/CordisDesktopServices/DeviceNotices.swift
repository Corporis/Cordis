import CloudKit
import Foundation
#if os(iOS)
import UIKit
#endif

/// A plugin's notice for the person's other devices.
///
/// The sending Mac saves it as a record in the private database's default
/// zone, which only that Apple ID's devices read. Each iPhone subscribes to
/// the record type once, and the system shows every new or rewritten record
/// as a notification, whether Cordis is running or not. Records rotate
/// through `slots` fixed names, so the database never holds more than that
/// many: a rewritten slot is a new notice (`firesOnRecordUpdate`). A notice
/// may name the terminal it is about (`target`, JSON the desktop writes and
/// reads); the push carries it.
///
/// A terminal open on the Mac itself is reached through the Mac, by its
/// Handoff offer (Decisions/0042). That holds a login key, so it is not in
/// the notice: it is the one encrypted field of a record of its own, one per
/// Mac, rewritten with each notice and fetched by the phone at the tap.
@MainActor
final class DeviceNotices {
  static let recordType = "CordisNotice"
  static let subscriptionID = "cordis-device-notices"
  static let slots = 32
  static let offerType = "CordisOffer"
  static let offerField = "offer"
  /// How long a tap waits for this account's database: a phone opened by
  /// one has not started its sync engine yet.
  static let databaseWait = Duration.seconds(20)
  private var next = Int.random(in: 0..<slots)
  /// What went wrong last, for the desktop to say.
  private(set) var problem: String?

  /// Save one notice. A body the notice leaves empty repeats its title: a
  /// notification's text is never blank.
  /// The Mac's offer goes first, so it is there at the tap; a notice goes
  /// even when its offer could not.
  func send(_ database: CKDatabase, title: String, body: String, plugin: String, target: String?,
    offer: (mac: String, text: String)? = nil) async throws
  {
    var unsent: String?
    if let offer {
      do { try await save(Self.offerRecord(offer.text, mac: offer.mac), to: database) }
      catch { unsent = error.localizedDescription }
    }
    let slot = next
    next = (next + 1) % Self.slots
    let record = CKRecord(recordType: Self.recordType, recordID: CKRecord.ID(recordName: "notice-\(slot)"))
    record["title"] = title
    record["body"] = body.isEmpty ? title : body
    record["plugin"] = plugin
    record["sent"] = Date()
    // A rewritten slot must not keep the last notice's terminal.
    record["target"] = target
    do {
      try await save(record, to: database)
      problem = unsent
    } catch {
      problem = error.localizedDescription
      throw error
    }
  }

  private func save(_ record: CKRecord, to database: CKDatabase) async throws {
    let results = try await database.modifyRecords(saving: [record], deleting: [], savePolicy: .allKeys,
      atomically: false)
    if case .failure(let error)? = results.saveResults[record.recordID] { throw error }
  }

  static func offerID(_ mac: String) -> CKRecord.ID { CKRecord.ID(recordName: "mac-\(mac.lowercased())") }

  /// A Mac's offer, encrypted: it lets whoever reads it into the Mac.
  static func offerRecord(_ text: String, mac: String) -> CKRecord {
    let record = CKRecord(recordType: offerType, recordID: offerID(mac))
    record.encryptedValues[offerField] = Data(text.utf8)
    record["sent"] = Date()
    return record
  }

  /// `mac`'s offer as it last sent it. `database` is asked until it is there.
  static func offer(from mac: String, database: () -> CKDatabase?) async throws -> String {
    let deadline = ContinuousClock.now + databaseWait
    while database() == nil {
      guard ContinuousClock.now < deadline else { throw OfferError.noCloud }
      try await Task.sleep(for: .milliseconds(250))
    }
    guard let database = database() else { throw OfferError.noCloud }
    do {
      let record = try await database.record(for: offerID(mac))
      guard let text = HostCloudSync.secret(offerField, in: record), !text.isEmpty else {
        throw OfferError.notOffered
      }
      return text
    } catch let error as CKError where error.code == .unknownItem {
      throw OfferError.notOffered
    }
  }

  enum OfferError: LocalizedError {
    case noCloud, notOffered
    var errorDescription: String? {
      switch self {
      case .noCloud: "iCloud is not available on this iPhone right now."
      case .notOffered: "The Mac has not offered its terminals."
      }
    }
  }

  #if os(iOS)
  private(set) var subscribed = false
  private var subscribing = false

  /// Subscribe this iPhone once per launch; saving the same subscription
  /// again replaces it. Registering for remote notifications asks nothing:
  /// whether they show is the person's answer to the desktop's question.
  func subscribe(_ database: CKDatabase) {
    guard !subscribed, !subscribing else { return }
    subscribing = true
    UIApplication.shared.registerForRemoteNotifications()
    let subscription = CKQuerySubscription(recordType: Self.recordType, predicate: NSPredicate(value: true),
      subscriptionID: Self.subscriptionID, options: [.firesOnRecordCreation, .firesOnRecordUpdate])
    let info = CKSubscription.NotificationInfo()
    // The format is the key itself: the record's own fields are the text.
    info.titleLocalizationKey = "%1$@"
    info.titleLocalizationArgs = ["title"]
    info.alertLocalizationKey = "%1$@"
    info.alertLocalizationArgs = ["body"]
    info.soundName = "default"
    info.desiredKeys = ["target"]
    subscription.notificationInfo = info
    Task {
      defer { subscribing = false }
      do {
        _ = try await database.save(subscription)
        subscribed = true
        problem = nil
      } catch {
        problem = error.localizedDescription
      }
    }
  }

  /// The terminal a tapped notice names, from the push's own payload; nil
  /// for any other push, and for a notice that names none.
  static func target(userInfo: [AnyHashable: Any]) -> String? {
    guard let notification = CKNotification(fromRemoteNotificationDictionary: userInfo)
      as? CKQueryNotification, notification.subscriptionID == subscriptionID
    else { return nil }
    return notification.recordFields?["target"] as? String
  }
  #endif
}
