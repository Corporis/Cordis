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
/// reads); the push carries it, so a tap opens it with nothing fetched.
@MainActor
final class DeviceNotices {
  static let recordType = "CordisNotice"
  static let subscriptionID = "cordis-device-notices"
  static let slots = 32
  private var next = Int.random(in: 0..<slots)
  /// What went wrong last, for the desktop to say.
  private(set) var problem: String?

  /// Save one notice. A body the notice leaves empty repeats its title: a
  /// notification's text is never blank.
  func send(_ database: CKDatabase, title: String, body: String, plugin: String, target: String?)
    async throws
  {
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
      let results = try await database.modifyRecords(saving: [record], deleting: [], savePolicy: .allKeys,
        atomically: false)
      if case .failure(let error)? = results.saveResults[record.recordID] { throw error }
      problem = nil
    } catch {
      problem = error.localizedDescription
      throw error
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
