import Foundation

struct RemoteAuthorization: Codable, Equatable, Identifiable, Sendable {
  enum State: String, Codable { case awaitingAdministrator, installed, verified, revocationPending, revoked, failed }
  var id = UUID()
  var hostID: UUID
  var publicKey: String
  var deviceLabel: String
  var provider: String
  var state: State
  var detail: String?
}
