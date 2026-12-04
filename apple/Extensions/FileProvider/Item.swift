import FileProvider
import UniformTypeIdentifiers

/// A file or folder on a host, as the Rust side describes it.
final class Item: NSObject, NSFileProviderItem {
  let itemIdentifier: NSFileProviderItemIdentifier
  let parentItemIdentifier: NSFileProviderItemIdentifier
  let filename: String
  let contentType: UTType
  let documentSize: NSNumber?
  let contentModificationDate: Date?
  let itemVersion: NSFileProviderItemVersion
  private let writable: Bool

  init?(_ value: [String: Any]) {
    guard let id = value["id"] as? String, let parent = value["parent"] as? String,
      let name = value["name"] as? String, let kind = value["kind"] as? String
    else { return nil }
    itemIdentifier = NSFileProviderItemIdentifier(path: id)
    parentItemIdentifier = NSFileProviderItemIdentifier(path: parent)
    filename = name
    let size = (value["size"] as? NSNumber)?.uint64Value ?? 0
    let modified = (value["modified"] as? NSNumber)?.uint64Value
    switch kind {
    case "directory": contentType = .folder
    case "link": contentType = .symbolicLink
    default: contentType = UTType(filenameExtension: (name as NSString).pathExtension) ?? .data
    }
    documentSize = kind == "file" ? NSNumber(value: size) : nil
    contentModificationDate = modified.map { Date(timeIntervalSince1970: TimeInterval($0)) }
    // What a file is, as far as a copy here goes: its size and its time.
    let version = Data("\(size):\(modified ?? 0)".utf8)
    itemVersion = NSFileProviderItemVersion(contentVersion: version, metadataVersion: version)
    let permissions = (value["permissions"] as? NSNumber)?.uint32Value ?? 0o644
    writable = permissions & 0o200 != 0
  }

  var capabilities: NSFileProviderItemCapabilities {
    var allowed: NSFileProviderItemCapabilities = [.allowsReading, .allowsRenaming, .allowsReparenting, .allowsDeleting]
    if contentType == .folder {
      allowed.insert(.allowsContentEnumerating)
      allowed.insert(.allowsAddingSubItems)
    }
    if writable { allowed.insert(.allowsWriting) }
    return allowed
  }
}
