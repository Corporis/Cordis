import Foundation

enum IdentityError: LocalizedError {
  case invalidConfiguration, missingCredential, needsReview, unsupportedRoute, storage(String), expired, untrustedDevice
  /// The server's key is not the one pinned for it. Not a question to answer
  /// mid-login: someone rotating a key and someone in the middle look alike.
  case hostKeyChanged
  /// The same, where the key on record is system ssh's, in `known_hosts`.
  case systemHostKeyChanged
  /// A question the login asked went unanswered for too long.
  case unanswered
  /// A question the login asked could not be put on screen.
  case unshown
  var errorDescription: String? {
    switch self {
    case .invalidConfiguration: "Invalid authentication configuration."
    case .missingCredential: "Set up this device’s identity before connecting."
    case .needsReview: "Review this host’s authentication settings before connecting."
    case .unsupportedRoute: "This route requires an SSH transport that is not available on this device."
    case .storage(let message): message
    case .expired: "The authentication request expired."
    case .untrustedDevice: "This device is not authorized for this operation."
    case .hostKeyChanged: "This host’s key has changed. Forget the old key in Settings to trust the new one."
    case .systemHostKeyChanged: "This host’s key differs from the one ssh recorded in known_hosts."
    case .unanswered: "No answer in time."
    case .unshown: "The login asked a question that could not be shown."
    }
  }
}
