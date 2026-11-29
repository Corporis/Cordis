import Foundation
import Testing

@testable import TetherDesktopServices

/// The library as the Apple services hold it (Decisions/0029): a copy the
/// desktop hands over, and changes queued for the desktop to write.
@MainActor
@Suite("Library mirror")
struct LibraryMirrorTests {
  static let host = UUID()

  static func view(trust: String = #"{"peers":[],"consumed":[],"localRevoked":false,"revocations":[]}"#)
    -> Data {
    Data("""
      {"scope":"icloud:A","conflicts":0,"syncState":"c3RhdGU=","trust":\(trust),
       "hosts":[{"id":"\(host.uuidString)","label":"lab","hostname":"lab.example","port":22,
         "username":"ada","securityDigest":"ab","approved":true,"password":true,"key":false,
         "code":false,"futureField":1}],
       "outbox":[{"id":"\(host.uuidString)","profile":"{\\"id\\":1}","deleted":false,
         "systemFields":null,"password":""}]}
      """.utf8)
  }

  static func mirror() -> LibraryMirror {
    LibraryMirror(credentials: DeviceCredentialStore(secrets: MemorySecrets()))
  }

  @Test("the library handed over is read, and a field it does not need is no failure")
  func adopting() throws {
    let mirror = Self.mirror()
    #expect(mirror.wantsLibrary)
    mirror.adopt(try JSONDecoder().decode(LibraryView.self, from: Self.view()), credentialService: nil)
    #expect(!mirror.wantsLibrary)
    #expect(mirror.scope == "icloud:A")
    #expect(mirror.hosts.map(\.id) == [Self.host])
    #expect(mirror.outbox.first?.password == "", "a withdrawal is carried as empty")
    #expect(mirror.outbox.first?.profile == #"{"id":1}"#, "the profile is sent as the desktop wrote it")
    #expect(mirror.view?.syncState == Data("state".utf8))
  }

  /// A view this side cannot read is an error the desktop says, not a
  /// library quietly left as it was.
  @Test("a library that will not read is refused")
  func refusing() {
    #expect(throws: (any Error).self) {
      try JSONDecoder().decode(LibraryView.self, from: Self.view(trust: #"{"peers":7}"#))
    }
  }

  @Test("what is queued is taken once, and only the latest sync state")
  func taking() {
    let mirror = Self.mirror()
    mirror.queue(["kind": "syncState", "data": "a"])
    mirror.requestAccount("icloud:A", importLocal: true)
    mirror.queue(["kind": "syncState", "data": "b"])
    let taken = mirror.take()
    #expect(taken.map { $0["kind"] as? String } == ["account", "syncState"])
    #expect(taken.last?["data"] as? String == "b")
    #expect(mirror.take().isEmpty)
  }

  /// Trust changes show at once and go to the desktop whole; one that
  /// throws changes nothing and queues nothing.
  @Test("device trust is laid over the copy and queued whole")
  func trusting() throws {
    let mirror = Self.mirror()
    mirror.adopt(try JSONDecoder().decode(LibraryView.self, from: Self.view()), credentialService: nil)
    let secret = UUID()
    let card = DeviceCard(id: UUID(), name: "Mac", signingKey: Data([1]), agreementKey: Data([2]))
    try mirror.changeTrust(identity: (secret, "material")) { $0.local = card; $0.secretID = secret }
    #expect(mirror.trust.local == card)
    #expect(throws: IdentityError.self) {
      try mirror.changeTrust { _ in throw IdentityError.untrustedDevice }
    }
    let taken = mirror.take()
    #expect(taken.count == 1)
    let identity = try #require(taken.first?["identity"] as? [String: Any])
    #expect(identity["secretID"] as? String == secret.uuidString)
    let trust = try #require(taken.first?["trust"] as? [String: Any])
    #expect(trust["secretID"] as? String == secret.uuidString)

    mirror.adopt(try JSONDecoder().decode(LibraryView.self, from: Self.view()), credentialService: nil)
    #expect(mirror.trust.local == nil, "the library is the truth once it is handed back")
  }
}
