#if os(macOS)
import AppKit
#else
import UIKit
#endif
import AuthenticationServices
import CryptoKit
import Foundation
import ObjectiveC

/// Apple services owned by the application's main actor. Rust calls this
/// through a JSON ABI and supplies the workspace and Settings UI. The host
/// library is Rust's to write (Decisions/0029): it hands the library over
/// (`library`) and takes what arrived here (`takeLibraryChanges`).
@MainActor
private final class DesktopServices {
  static let shared = DesktopServices()
  private let store = LibraryMirror()
  private let bindings = KeyBindingStore()
  private let notices = DeviceNotices()
  /// Settings in iCloud's key-value store, made at the first call: the
  /// state the desktop polls.
  private lazy var settings = SettingsCloud()
  private var started = false
  private var syncStarted = false
  private var importing: UUID?
  private var pending: Pending?
  private var credentialProblem: String?
  /// One-time codes asked of another device, by request: Rust collects each.
  private var codeRequests: [UUID: Answer] = [:]
  #if os(iOS)
  /// Macs' offers a tapped notice asked for, until each is collected.
  private var offerRequests: [UUID: Answer] = [:]
  #endif
  #if os(macOS)
  /// The terminal in front, offered to the person's other devices as Safari
  /// offers a page (Handoff). The desktop decides what it says.
  private var terminalActivity: NSUserActivity?
  #endif

  /// What was asked of another device or of iCloud, collected later.
  private enum Answer {
    case waiting(Task<Void, Never>)
    case answered(String)
    case failed(Error)
  }

  private struct Pending {
    let id: UUID
    let scope: String
    let exporter: String
    let choices: [CredentialExchange.Choice]
  }

  /// iCloud waits for the first library the desktop hands over.
  func start() {
    guard !started else { return }
    started = true
    store.useKeyBindings(bindings)
    #if os(macOS)
    installActivityReceiver()
    #endif
  }

  private func adopt(_ request: [String: Any]) throws {
    guard let raw = request["view"] else { throw IdentityError.invalidConfiguration }
    let view = try JSONDecoder().decode(LibraryView.self, from: JSONSerialization.data(withJSONObject: raw))
    store.adopt(view, credentialService: request["credentialService"] as? String)
    guard !syncStarted else { return }
    syncStarted = true
    Task { await store.startSync() }
  }

  #if os(macOS)
  /// On a Mac the export arrives at AppKit's delegate. On an iPhone GPUI's
  /// scene delegate takes it, so the desktop's platform layer hands the
  /// token over (`credentialToken`).
  private func installActivityReceiver() {
    guard let delegate = NSApplication.shared.delegate else { return }
    let cls: AnyClass = type(of: delegate)
    let will = NSSelectorFromString("application:willContinueUserActivityWithType:")
    let willBlock: @convention(block) (AnyObject, NSApplication, NSString) -> Bool = { _, _, type in
      type as String == ASCredentialExchangeActivity
    }
    let addedWill = class_addMethod(cls, will, imp_implementationWithBlock(willBlock), "B@:@@")
    let resume = NSSelectorFromString("application:continueUserActivity:restorationHandler:")
    typealias Restore = @convention(block) (NSArray) -> Void
    let resumeBlock: @convention(block) (AnyObject, NSApplication, NSUserActivity, Restore) -> Bool = { _, _, activity, _ in
      MainActor.assumeIsolated { DesktopServices.shared.receive(activity) }
    }
    let addedResume = class_addMethod(cls, resume, imp_implementationWithBlock(resumeBlock), "B@:@@@?")
    if addedWill || addedResume {
      // AppKit caches which optional methods the delegate implements.
      NSApplication.shared.delegate = nil
      NSApplication.shared.delegate = delegate
    }
  }

  /// Makes the offer the current activity, or, with none, stops offering.
  /// Every field is a string; the type is the desktop's
  /// (`handoff::ACTIVITY`), declared in both apps' `NSUserActivityTypes`.
  private func advertise(_ request: [String: Any]) throws {
    guard let offer = request["offer"] as? [String: String] else {
      terminalActivity?.invalidate()
      terminalActivity = nil
      return
    }
    guard let type = request["type"] as? String, !type.isEmpty else { throw IdentityError.invalidConfiguration }
    if terminalActivity?.activityType != type {
      terminalActivity?.invalidate()
      terminalActivity = NSUserActivity(activityType: type)
    }
    guard let activity = terminalActivity else { return }
    activity.title = offer["title"]
    activity.userInfo = offer
    activity.isEligibleForHandoff = true
    activity.isEligibleForSearch = false
    activity.isEligibleForPublicIndexing = false
    activity.becomeCurrent()
  }

  private func receive(_ activity: NSUserActivity) -> Bool {
    guard activity.activityType == ASCredentialExchangeActivity,
      let token = activity.userInfo?[ASCredentialImportToken] as? UUID else { return false }
    receive(token: token)
    return true
  }
  #endif

  /// A password manager's export, by its one-time token.
  private func receive(token: UUID) {
    let request = UUID()
    importing = request
    pending = nil
    credentialProblem = nil
    let scope = store.scope
    Task {
      defer { if importing == request { importing = nil } }
      do {
        let data = try await ASCredentialImportManager().importCredentials(token: token)
        guard importing == request, store.scope == scope else { return }
        let choices = CredentialExchange.choices(for: CredentialExchange.items(in: data), hosts: store.hosts)
        if choices.isEmpty { credentialProblem = "Nothing to import." }
        else { pending = Pending(id: request, scope: scope, exporter: data.exporterDisplayName, choices: choices) }
      } catch let error as ASAuthorizationError where error.code == .canceled {
      } catch is CancellationError {
      } catch {
        if importing == request { credentialProblem = "The credential export could not be read." }
      }
    }
  }

  private func state() throws -> [String: Any] {
    var result: [String: Any] = [
      "wantsLibrary": store.wantsLibrary,
      "libraryChanges": store.changes.count,
      "keyBindingChanges": bindings.delivered.count,
      "settingsChanged": settings.changed,
      "scope": store.scope,
      "localMachine": LocalMachine.name,
      "computerName": Self.deviceName,
      "sync": store.syncStatus,
      "trusted": store.continuity?.peers.filter { !$0.revoked }.map { ["id": $0.id.uuidString, "name": $0.card.name] } ?? [],
      "discovered": store.continuity?.discovered.map { card in
        ["id": card.id.uuidString, "name": card.name,
          "fingerprint": SHA256.hash(data: card.signingKey + card.agreementKey).map { String(format: "%02X", $0) }.joined()]
      } ?? [],
      "deviceEnabled": store.continuity?.local != nil,
    ]
    result["syncFailure"] = store.syncFailure
    result["syncing"] = store.syncing
    result["lastSynced"] = store.lastSynced?.timeIntervalSince1970
    result["keyBindingsPending"] = bindings.pending.count
    result["noticeProblem"] = notices.problem
    #if os(iOS)
    if let database = store.cloudDatabase { notices.subscribe(database) }
    result["noticesSubscribed"] = notices.subscribed
    #endif
    result["intents"] = IntentQueue.shared.count
    result.merge(deviceState()) { _, new in new }
    result["credentialProblem"] = credentialProblem
    if let pending, pending.scope == store.scope {
      result["credential"] = [
        "id": pending.id.uuidString,
        "exporter": pending.exporter,
        "items": pending.choices.map { choice -> [String: Any] in
          var item: [String: Any] = ["id": choice.id.base64EncodedString(), "title": choice.item.title,
            "hasPassword": choice.item.secrets.password != nil, "hasCode": choice.item.secrets.code != nil,
            "hasKey": choice.item.secrets.privateKey != nil,
            "password": choice.password, "code": choice.code, "key": choice.privateKey]
          item["host"] = choice.host?.uuidString
          return item
        },
      ] as [String: Any]
    }
    return result
  }

  func call(_ request: [String: Any]) throws -> Any {
    start()
    let action = request["action"] as? String ?? ""
    switch action {
    case "state": return try state()
    #if os(macOS)
    case "canEditDocument":
      guard let name = request["name"] as? String else { return false }
      return allowsExternalEditing(name)
    case "openEditDocument":
      guard let path = request["path"] as? String, path.hasPrefix("/"),
        allowsExternalEditing(URL(fileURLWithPath: path).lastPathComponent)
      else { return false }
      let url = URL(fileURLWithPath: path)
      let application = NSWorkspace.shared.urlForApplication(toOpen: url)
      let identifier = application.flatMap { Bundle(url: $0)?.bundleIdentifier }
      var opened: [String: Any] = ["opened": NSWorkspace.shared.open(url)]
      if let identifier { opened["editor"] = identifier }
      return opened
    case "editApplications":
      return NSWorkspace.shared.runningApplications.filter { !$0.isTerminated }.compactMap(\.bundleIdentifier)
    case "advertise":
      try advertise(request)
    case "carbonKey":
      guard let key = request["key"] as? String, let modifiers = request["modifiers"] as? Int
      else { throw IdentityError.invalidConfiguration }
      let native = KeyBinding(key, KeyModifiers(rawValue: modifiers))
      if let code = native.carbonKeyCode { return Int(code) }
    #else
    case "credentialToken":
      guard let token = uuid(request["token"]) else { throw IdentityError.invalidConfiguration }
      receive(token: token)
    case "liveActivities":
      let activities = request["activities"] as? [[String: Any]] ?? []
      PluginLive.show(activities)
    case "continuedWork":
      return ContinuedWork.show(request["work"] as? [[String: Any]] ?? [])
    #endif
    case "deviceNotice":
      return try sendNotice(request)
    #if os(iOS)
    case "openedNotice":
      return DeviceNotices.target(userInfo: request["userInfo"] as? [String: Any] ?? [:]) ?? NSNull()
    case "noticeOffer":
      return try requestOffer(request)
    case "noticeOfferResult":
      return try collectOffer(request)
    #endif
    case "library":
      try adopt(request)
    case "takeLibraryChanges":
      return store.take()
    case "takeIntents":
      return IntentQueue.shared.take()
    case "intentResult":
      try IntentQueue.shared.answer(request)
    case "fileProviderDomains":
      FileProviderDomains.set(FileProviderDomains.wanted(request))
    case "takeKeyBindingChanges":
      return try bindings.takeDelivered().map { id, change -> [String: Any] in
        ["id": id, "bindings": try object(change) ]
      }
    case "takeSettings":
      return settings.take()
    case "putSettings":
      guard let values = request["settings"] as? [String: String] else {
        throw IdentityError.invalidConfiguration
      }
      try settings.put(values)
    case "sync":
      Task { await store.syncEverything() }
    case "devices":
      Task { await store.continuity?.refresh() }
    case "setUpDevices":
      Task { await store.startSync() }
    case "enableDevice":
      let named = (request["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
      store.continuity?.enable(name: named.isEmpty ? Self.deviceName : named)
      Task { await store.continuity?.refresh() }
    case "reviewDevice", "trustDevice", "respond":
      return try deviceCall(action, request)
    case "otpRequest":
      return try requestCode(request)
    case "otpResult":
      return try collectCode(request)
    case "otpCancel":
      if let id = uuid(request["id"]), case .waiting(let task)? = codeRequests.removeValue(forKey: id) {
        task.cancel()
      }
    case "pair":
      guard let id = uuid(request["id"]), let card = store.continuity?.discovered.first(where: { $0.id == id }),
        let fingerprint = request["fingerprint"] as? String,
        fingerprint == self.fingerprint(card)
      else { throw IdentityError.untrustedDevice }
      store.continuity?.pair(card)
    case "revoke":
      if let id = uuid(request["id"]) { store.continuity?.revoke(id) }
    case "credentialCancel":
      if pending?.id == uuid(request["id"]) { pending = nil }
    case "credentialImport":
      try applyCredentials(request)
    case "shortcuts":
      guard let raw = request["bindings"], let ids = request["ids"] as? [String],
        request["scope"] as? String == store.scope else { throw IdentityError.invalidConfiguration }
      let values = try JSONDecoder().decode([String: [KeyBinding?]].self,
        from: JSONSerialization.data(withJSONObject: raw))
      bindings.applyDesktopOverrides(values, for: ids)
    default: throw IdentityError.invalidConfiguration
    }
    return NSNull()
  }

  /// A plugin's notice for this Apple ID's other devices (`DeviceNotices`).
  /// `false` while there is no iCloud database to carry it; otherwise the
  /// save runs on, and a failure is the state's `noticeProblem`.
  private func sendNotice(_ request: [String: Any]) throws -> Bool {
    guard let title = request["title"] as? String, !title.isEmpty,
      let plugin = request["plugin"] as? String, !plugin.isEmpty
    else { throw IdentityError.invalidConfiguration }
    guard let database = store.cloudDatabase else { return false }
    let body = request["body"] as? String ?? ""
    let target = request["target"] as? String
    var offer: (mac: String, text: String)?
    if let mac = request["mac"] as? String, let text = request["offer"] as? String { offer = (mac, text) }
    let notices = self.notices
    Task { [offer] in
      try? await notices.send(database, title: title, body: body, plugin: plugin, target: target, offer: offer)
    }
    return true
  }

  #if os(iOS)
  /// The offer of the Mac a tapped notice came from, fetched; collected by
  /// the id this answers.
  private func requestOffer(_ request: [String: Any]) throws -> Any {
    guard let mac = request["mac"] as? String, !mac.isEmpty else { throw IdentityError.invalidConfiguration }
    let token = UUID()
    offerRequests[token] = .waiting(Task { [weak self] in
      let outcome: Answer
      do {
        outcome = .answered(try await DeviceNotices.offer(from: mac) { self?.store.cloudDatabase })
      } catch { outcome = .failed(error) }
      self?.offerRequests[token] = outcome
    })
    return ["id": token.uuidString]
  }

  /// An offer once, then the request is gone; `waiting` until iCloud answers.
  private func collectOffer(_ request: [String: Any]) throws -> Any {
    guard let id = uuid(request["id"]), let state = offerRequests[id] else { throw IdentityError.expired }
    switch state {
    case .waiting:
      return ["waiting": true]
    case .answered(let offer):
      offerRequests[id] = nil
      return ["offer": offer]
    case .failed(let error):
      offerRequests[id] = nil
      throw error
    }
  }
  #endif

  private func applyCredentials(_ request: [String: Any]) throws {
    guard let pending, pending.id == uuid(request["id"]), pending.scope == store.scope,
      let items = request["items"] as? [[String: Any]] else { throw IdentityError.invalidConfiguration }
    // Two items may go to one host: its password in one, its code in another.
    var taken: [UUID: CredentialExchange.Secrets] = [:]
    var choices: [CredentialExchange.Choice] = []
    for item in items {
      guard let id = item["id"] as? String,
        let original = pending.choices.first(where: { $0.id.base64EncodedString() == id }),
        let host = uuid(item["host"]),
        store.hosts.contains(where: { $0.id == host }) else { throw IdentityError.invalidConfiguration }
      var choice = original
      choice.host = host
      choice.password = item["password"] as? Bool == true && choice.item.secrets.password != nil
      choice.code = item["code"] as? Bool == true && choice.item.secrets.code != nil
      choice.privateKey = item["key"] as? Bool == true && choice.item.secrets.privateKey != nil
      let secrets = choice.item.secrets
      var kept = taken[host] ?? CredentialExchange.Secrets()
      try Self.claim(&choice.password, secrets.password, &kept.password)
      try Self.claim(&choice.code, secrets.code, &kept.code)
      try Self.claim(&choice.privateKey, secrets.privateKey, &kept.privateKey)
      taken[host] = kept
      if choice.takesAnything { choices.append(choice) }
    }
    guard !choices.isEmpty else { return }
    // The desktop keeps them; what it cannot keep, it says.
    store.queue(["kind": "credentials", "items": choices.compactMap(CredentialExchange.adoption)])
    credentialProblem = nil
    self.pending = nil
  }

  /// One secret of a kind for a host. The same one chosen twice is taken
  /// once; two different ones are a conflict only the person can settle.
  private static func claim<Secret: Equatable>(_ chosen: inout Bool, _ secret: Secret?, _ kept: inout Secret?) throws {
    guard chosen, let secret else { return }
    if let kept {
      guard kept == secret else { throw IdentityError.invalidConfiguration }
      chosen = false
    } else {
      kept = secret
    }
  }

  /// Trusted Devices as `DeviceSettings` shows them: this device's card,
  /// and the other devices' requests for a one-time code.
  private func deviceState() -> [String: Any] {
    var result: [String: Any] = ["deviceAvailable": store.continuity != nil,
      "localRevoked": store.trust.localRevoked]
    result["deviceProblem"] = store.continuity?.problem
    guard let center = store.continuity, let device = center.local else { return result }
    result["deviceFingerprint"] = fingerprint(device)
    result["deviceName"] = device.name
    result["pairingCode"] = device.pairingCode
    result["requests"] = center.requests.map { request -> [String: Any] in
      ["id": request.id.uuidString,
        "device": center.peers.first(where: { $0.id == request.sender })?.card.name ?? "Unknown device",
        "account": "\(request.username)@\(request.hostname):\(request.port)",
        "fingerprint": request.hostFingerprint]
    }
    return result
  }

  /// A pairing code read, trusted, and another device's request answered.
  /// A card is trusted only with the fingerprint the person was shown.
  private func deviceCall(_ action: String, _ request: [String: Any]) throws -> Any {
    guard let center = store.continuity, center.local != nil else { throw IdentityError.untrustedDevice }
    switch action {
    case "reviewDevice":
      let card = try DeviceCard.parse(request["code"] as? String ?? "")
      return ["id": card.id.uuidString, "name": card.name, "fingerprint": fingerprint(card)]
    case "trustDevice":
      let card = try DeviceCard.parse(request["code"] as? String ?? "")
      guard request["fingerprint"] as? String == fingerprint(card) else { throw IdentityError.untrustedDevice }
      center.pair(card)
    default:
      guard let id = uuid(request["id"]), let approve = request["approve"] as? Bool,
        let pending = center.requests.first(where: { $0.id == id }) else { throw IdentityError.expired }
      Task { await center.respond(pending, approve: approve, known: { try KnownHosts.load() }) }
    }
    return NSNull()
  }

  /// A login's code from the MFA Device its host names, as
  /// `AuthenticationCoordinator.savedAnswer` asks for one: started here for
  /// the host key the login verified, then collected by `otpResult`. That
  /// device being this one is said, and this device's seed answers.
  private func requestCode(_ request: [String: Any]) throws -> Any {
    guard let id = uuid(request["host"]), let fingerprint = request["fingerprint"] as? String,
      !fingerprint.isEmpty, let host = store.hosts.first(where: { $0.id == id }),
      let recipient = host.approvalDevice
    else { throw IdentityError.invalidConfiguration }
    guard let center = store.continuity, let local = center.local else { throw IdentityError.untrustedDevice }
    if recipient == local.id { return ["local": true] }
    let token = UUID()
    codeRequests[token] = .waiting(Task { [weak self] in
      let outcome: Answer
      do { outcome = .answered(try await center.requestOTP(host: host, fingerprint: fingerprint)) }
      catch { outcome = .failed(error) }
      // Withdrawn meanwhile: nobody collects it, and the code is not kept.
      guard let self, case .waiting? = self.codeRequests[token] else { return }
      self.codeRequests[token] = outcome
    })
    return ["id": token.uuidString]
  }

  /// A code once, then the request is gone; `waiting` until the device answers.
  private func collectCode(_ request: [String: Any]) throws -> Any {
    guard let id = uuid(request["id"]), let state = codeRequests[id] else { throw IdentityError.expired }
    switch state {
    case .waiting:
      return ["waiting": true]
    case .answered(let code):
      codeRequests[id] = nil
      return ["code": code]
    case .failed(let error):
      codeRequests[id] = nil
      throw error
    }
  }

  private func uuid(_ value: Any?) -> UUID? { (value as? String).flatMap(UUID.init(uuidString:)) }

  private func fingerprint(_ card: DeviceCard) -> String {
    SHA256.hash(data: card.signingKey + card.agreementKey).map { String(format: "%02X", $0) }.joined()
  }

  /// What this device is called, as its owner named it.
  private static var deviceName: String {
    #if os(macOS)
    Foundation.Host.current().localizedName ?? "Mac"
    #else
    UIDevice.current.name
    #endif
  }

  private func object<T: Encodable>(_ value: T) throws -> Any {
    try JSONSerialization.jsonObject(with: JSONEncoder().encode(value), options: .fragmentsAllowed)
  }
}

@_cdecl("cordis_desktop_services_v1")
public func cordisDesktopServicesV1(_ request: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>? {
  guard Thread.isMainThread else { return nil }
  let data = Data(String(cString: request).utf8)
  let response: Data? = MainActor.assumeIsolated {
    let result: [String: Any]
    do {
      guard let message = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
        throw IdentityError.invalidConfiguration
      }
      result = ["value": try DesktopServices.shared.call(message)]
    } catch {
      result = ["error": error.localizedDescription]
    }
    return try? JSONSerialization.data(withJSONObject: result, options: [.sortedKeys])
  }
  return response.flatMap { strdup(String(decoding: $0, as: UTF8.self)) }
}

#if os(macOS)
@_cdecl("cordis_desktop_menu_bar_icon_v1")
public func cordisDesktopMenuBarIconV1() -> UnsafeMutableRawPointer? {
  guard Thread.isMainThread else { return nil }
  let address = MainActor.assumeIsolated {
    UInt(bitPattern: Unmanaged.passRetained(MenuBarMark.image).toOpaque())
  }
  return UnsafeMutableRawPointer(bitPattern: address)
}
#endif
