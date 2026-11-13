import CryptoKit
import Foundation
import Testing

@testable import TetherDesktopServices
import struct TetherDesktopServices.Host

@MainActor
@Suite("Handoff")
struct HandoffTests {
  private func device(_ name: String) -> (DeviceCard, DeviceKeyMaterial) {
    IdentityTests().device(name)
  }

  private func principal(_ name: String, peers: [TrustedPeer] = []) -> HandoffPrincipal {
    let (card, keys) = device(name)
    return HandoffPrincipal(card: card, keys: keys, peers: Dictionary(uniqueKeysWithValues: peers.map { ($0.id, $0) }))
  }

  private func snapshot() -> HandoffSnapshot {
    let host = Host(label: "lab", hostname: "lab.example", port: 22, username: "ada", keyPath: nil)
    let terminal = UUID()
    return HandoffSnapshot(
      pages: [.init(hostID: host.id, name: "shell", focused: terminal, layout: nil, terminals: [
        .init(id: terminal, name: "shell", pinnedName: nil, directory: nil, index: 0, attachments: []),
      ])],
      selected: 0)
  }

  private func open(_ left: HandoffExchange, _ right: HandoffExchange) {
    let helloLeft = left.start()
    let helloRight = right.start()
    guard case .reply(let proofLeft) = left.receive(helloRight),
      case .reply(let proofRight) = right.receive(helloLeft) else {
      Issue.record("a trusted hello did not produce a proof")
      return
    }
    _ = left.receive(proofRight)
    _ = right.receive(proofLeft)
  }

  @Test("a snapshot is sealed only after both proofs, and a stranger or a revoked peer gets nothing")
  func provesThenSeals() throws {
    let (macCard, macKeys) = device("Mac")
    let (phoneCard, phoneKeys) = device("Phone")
    let (strangerCard, strangerKeys) = device("Stranger")
    let mac = HandoffExchange(principal: HandoffPrincipal(card: macCard, keys: macKeys, peers: [
      phoneCard.id: TrustedPeer(card: phoneCard),
    ]))
    let phone = HandoffExchange(principal: HandoffPrincipal(card: phoneCard, keys: phoneKeys, peers: [
      macCard.id: TrustedPeer(card: macCard),
    ]))
    let sample = snapshot()
    #expect(mac.seal(sample) == nil)
    _ = mac.start()
    #expect(mac.seal(sample) == nil)
    open(mac, phone)
    #expect(mac.phase == .open)
    #expect(phone.phase == .open)
    let sealed = try #require(mac.seal(sample))
    #expect(phone.open(sealed) == sample)
    var tampered = sealed
    tampered.payload?[0] ^= 0xff
    #expect(phone.open(tampered) == nil)

    let stranger = HandoffExchange(principal: HandoffPrincipal(card: strangerCard, keys: strangerKeys, peers: [:]))
    let strangerHello = stranger.start()
    let refused = mac.receive(strangerHello)
    guard case .reply(let refusal) = refused else {
      Issue.record("a stranger was not refused")
      return
    }
    #expect(refusal.kind == "refuse")
    #expect(mac.phase == .refused)
    #expect(mac.seal(sample) == nil)
    if case .reply(let again) = mac.receive(strangerHello) {
      #expect(again.kind == "refuse")
    } else {
      Issue.record("a repeated hello left the refusal")
    }
    #expect(mac.phase == .refused)

    var revoked = TrustedPeer(card: phoneCard)
    revoked.revoked = true
    let wary = HandoffExchange(principal: HandoffPrincipal(card: macCard, keys: macKeys, peers: [phoneCard.id: revoked]))
    _ = wary.start()
    guard case .reply(let revokedReply) = wary.receive(phone.start()) else {
      Issue.record("a revoked peer was not refused")
      return
    }
    #expect(revokedReply.kind == "refuse")
    #expect(wary.seal(sample) == nil)

    let early = HandoffExchange(principal: HandoffPrincipal(card: macCard, keys: macKeys, peers: [
      phoneCard.id: TrustedPeer(card: phoneCard),
    ]))
    _ = early.start()
    guard case .reply(let earlyReply) = early.receive(HandoffWire(kind: "proof", payload: Data(repeating: 1, count: 64))) else {
      Issue.record("a proof before the hello was accepted")
      return
    }
    #expect(earlyReply.kind == "refuse")
    #expect(early.phase == .refused)
    #expect(early.seal(sample) == nil)
  }

  @Test("a split frame waits, and a length past the cap fails the stream")
  func frames() throws {
    let wire = HandoffWire(kind: "hello", id: UUID(), nonce: Data(repeating: 3, count: 32))
    let framed = try #require(HandoffFramer.frame(wire))
    var framer = HandoffFramer()
    #expect(framer.append(framed.prefix(3)).isEmpty)
    #expect(!framer.failed)
    #expect(framer.append(framed.dropFirst(3)) == [wire])

    var oversize = HandoffFramer()
    _ = oversize.append(Data([0x01, 0x00, 0x00, 0x01]))
    #expect(oversize.failed)
    #expect(oversize.append(framed).isEmpty)
  }

  @Test("the saved snapshot is readable once and then gone")
  func archives() throws {
    let root = FileManager.default.temporaryDirectory.appending(path: "tether-handoff-\(UUID().uuidString)")
    let file = root.appending(path: "handoff.json")
    let archive = HandoffArchive(file: file)
    let sample = snapshot()
    archive.save(sample)
    #expect(archive.load() == sample)
    let mode = try #require(FileManager.default.attributesOfItem(atPath: file.path)[.posixPermissions] as? Int)
    #expect(mode & 0o777 == 0o600)
    #expect(archive.consume() == sample)
    #expect(archive.load() == nil)
    #expect(!FileManager.default.fileExists(atPath: file.path))
    try? FileManager.default.removeItem(at: root)
  }
}
