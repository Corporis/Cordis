import Foundation

/// One device's open workspace, named by host id.
///
/// The other device looks the host up in its own library and dials itself.
/// A key path, a password and a one-time-code seed never appear here.
struct HandoffSnapshot: Codable, Equatable {
  struct Terminal: Codable, Equatable {
    var id: UUID
    var name: String
    var pinnedName: String?
    var directory: String?
    var index: Int
    var attachments: [Attachment]
  }

  /// A plugin's saved state for one terminal.
  struct Attachment: Equatable, Codable {
    let pluginID: String
    let state: Data
  }

  struct Page: Codable, Equatable {
    var hostID: UUID
    var name: String
    var focused: UUID
    var layout: WorkspaceSplit?
    var terminals: [Terminal]
  }

  var pages: [Page]
  /// Index into `pages` of the workspace that was in front.
  var selected: Int
}

/// A plugin restore the handoff queue applied, keyed by the new tab. Tests
/// read it; the window still restores through the existing path.
struct HandoffRestore: Equatable {
  var tab: UUID
  var pluginID: String
  var state: Data
}
