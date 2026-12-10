import CloudKit
import Foundation
import Testing
@testable import CordisDesktopServices

/// The host record's private key, as the sync engine writes and reads it,
/// without an Apple account.
@MainActor
@Suite("Host record")
struct HostRecordTests {
  private func record() -> CKRecord {
    CKRecord(recordType: "CordisHost", recordID: CKRecord.ID(recordName: UUID().uuidString))
  }

  @Test("A private key goes up encrypted, never in the clear")
  func keyIsEncrypted() {
    let host = record()
    HostCloudSync.carry(privateKey: "-----BEGIN OPENSSH PRIVATE KEY-----", into: host)
    #expect(host["privateKey"] == nil)
    #expect(HostCloudSync.secret(HostCloudSync.keyField, in: host) == "-----BEGIN OPENSSH PRIVATE KEY-----")
    #expect(HostCloudSync.privateKey(in: host) == "-----BEGIN OPENSSH PRIVATE KEY-----")
  }

  @Test("A key written in the clear is still read, and is encrypted when the record is next written")
  func plainKeyMoves() {
    let host = record()
    host["privateKey"] = Data("old".utf8)
    #expect(HostCloudSync.privateKey(in: host) == "old")
    HostCloudSync.carry(privateKey: nil, into: host)
    #expect(host["privateKey"] == nil)
    #expect(HostCloudSync.secret(HostCloudSync.keyField, in: host) == "old")
  }

  @Test("A withdrawn key stays withdrawn; a record without one gains none")
  func withdrawnAndAbsent() {
    let host = record()
    HostCloudSync.carry(privateKey: "", into: host)
    #expect(HostCloudSync.privateKey(in: host) == "")
    let bare = record()
    HostCloudSync.carry(privateKey: nil, into: bare)
    #expect(HostCloudSync.privateKey(in: bare) == nil)
    #expect(bare["privateKey"] == nil)
  }
}
