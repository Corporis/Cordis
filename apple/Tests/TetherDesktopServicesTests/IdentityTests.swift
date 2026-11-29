import CryptoKit
import Foundation
import Testing
@testable import TetherDesktopServices

@Suite("Identity security boundaries")
struct IdentityTests {
  @Test func totpRFC6238Vectors() throws {
    // Published RFC test seed; no real credential.
    let otp = try TOTP(importing: "otpauth://totp/Test?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=8")
    for (time, expected) in [(59.0, "94287082"), (1111111109.0, "07081804"), (1111111111.0, "14050471"), (1234567890.0, "89005924"), (2000000000.0, "69279037"), (20000000000.0, "65353130")] {
      #expect(try otp.code(at: Date(timeIntervalSince1970: time)) == expected)
    }
  }

  @Test func malformedOTPIsRejected() {
    for text in ["abc!", "otpauth://hotp/X?secret=GEZDGNBVGY3TQOJQ", "otpauth://totp/X?secret=GEZDGNBVGY3TQOJQ&digits=9", "otpauth://totp/X?secret=GEZDGNBVGY3TQOJQ&secret=GEZDGNBVGY3TQOJQ"] {
      #expect(throws: (any Error).self) { try TOTP(importing: text) }
    }
  }

  func device(_ name: String) -> (DeviceCard, DeviceKeyMaterial) {
    let signing = Curve25519.Signing.PrivateKey()
    let agreement = Curve25519.KeyAgreement.PrivateKey()
    return (DeviceCard(id: UUID(), name: name, signingKey: signing.publicKey.rawRepresentation, agreementKey: agreement.publicKey.rawRepresentation),
      DeviceKeyMaterial(signing: signing.rawRepresentation, agreement: agreement.rawRepresentation))
  }

  @Test func envelopesRequirePairedSenderRecipientAndValidLifetime() throws {
    let (mac, macKeys) = device("Mac")
    let (phone, phoneKeys) = device("Phone")
    let (stranger, strangerKeys) = device("Stranger")
    let now = Date(timeIntervalSince1970: 1_000)
    let header = DeviceEnvelope.Header(id: UUID(), sender: mac.id, recipient: phone.id,
      expires: now.addingTimeInterval(60), kind: "test")
    let envelope = try DeviceEnvelope.seal("123456", header: header, keys: macKeys, peer: phone)
    #expect(try envelope.open(String.self, local: phone, keys: phoneKeys, peer: mac, now: now) == "123456")
    #expect(throws: (any Error).self) { try envelope.open(String.self, local: stranger, keys: strangerKeys, peer: mac, now: now) }
    #expect(throws: (any Error).self) { try envelope.open(String.self, local: phone, keys: phoneKeys, peer: stranger, now: now) }
    #expect(throws: (any Error).self) { try envelope.open(String.self, local: phone, keys: phoneKeys, peer: mac, now: now.addingTimeInterval(61)) }
    var tampered = envelope; tampered.ciphertext[0] ^= 1
    #expect(throws: (any Error).self) { try tampered.open(String.self, local: phone, keys: phoneKeys, peer: mac, now: now) }
  }
}
