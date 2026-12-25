import CloudKit
import Foundation
import Testing
@testable import CordisDesktopServices

/// A Mac's offer as a notice sends it, without an Apple account.
@MainActor
@Suite("Device notices")
struct DeviceNoticesTests {
  @Test("A Mac's offer goes up encrypted, never in the clear")
  func offerIsEncrypted() {
    let record = DeviceNotices.offerRecord("{\"key\":\"secret\"}", mac: "Studio.local")
    #expect(record[DeviceNotices.offerField] == nil)
    #expect(HostCloudSync.secret(DeviceNotices.offerField, in: record) == "{\"key\":\"secret\"}")
  }

  @Test("A Mac has one offer, whatever the case of its name")
  func oneRecordPerMac() {
    #expect(DeviceNotices.offerRecord("a", mac: "Studio.local").recordID == DeviceNotices.offerID("studio.local"))
    #expect(DeviceNotices.offerID("studio.local") != DeviceNotices.offerID("air.local"))
  }
}
