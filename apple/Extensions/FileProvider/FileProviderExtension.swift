import FileProvider
import Foundation

/// A host in the Files app (Decisions/0037): one domain per host the desktop
/// shares, its home the root. Every operation is the Rust side's, run off
/// the extension's queue; nothing here asks a question.
final class FileProviderExtension: NSObject, NSFileProviderReplicatedExtension {
  private let host: Host
  private let manager: NSFileProviderManager?

  required init(domain: NSFileProviderDomain) {
    host = Host(id: domain.identifier.rawValue)
    manager = NSFileProviderManager(for: domain)
    super.init()
  }

  func invalidate() {}

  /// `work` on a thread of its own: the Rust side blocks until it is done.
  private func run(_ work: @escaping @Sendable () -> Void) -> Progress {
    let progress = Progress(totalUnitCount: 1)
    DispatchQueue.global(qos: .userInitiated).async {
      work()
      progress.completedUnitCount = 1
    }
    return progress
  }

  func item(
    for identifier: NSFileProviderItemIdentifier, request: NSFileProviderRequest,
    completionHandler: @escaping (NSFileProviderItem?, Error?) -> Void
  ) -> Progress {
    let host = host
    return run {
      do { completionHandler(try host.item(["op": "stat", "path": identifier.path]), nil) } catch {
        completionHandler(nil, error)
      }
    }
  }

  func fetchContents(
    for itemIdentifier: NSFileProviderItemIdentifier, version requestedVersion: NSFileProviderItemVersion?,
    request: NSFileProviderRequest, completionHandler: @escaping (URL?, NSFileProviderItem?, Error?) -> Void
  ) -> Progress {
    let host = host
    let into = (try? manager?.temporaryDirectoryURL()) ?? FileManager.default.temporaryDirectory
    return run {
      let file = into.appending(path: UUID().uuidString)
      do {
        let item = try host.item(["op": "fetch", "path": itemIdentifier.path, "into": file.path])
        completionHandler(file, item, nil)
      } catch {
        completionHandler(nil, nil, error)
      }
    }
  }

  func createItem(
    basedOn itemTemplate: NSFileProviderItem, fields: NSFileProviderItemFields, contents url: URL?,
    options: NSFileProviderCreateItemOptions = [], request: NSFileProviderRequest,
    completionHandler: @escaping (NSFileProviderItem?, NSFileProviderItemFields, Bool, Error?) -> Void
  ) -> Progress {
    let host = host
    let path = Self.path(in: itemTemplate.parentItemIdentifier, named: itemTemplate.filename, host: host)
    let folder = itemTemplate.contentType == .folder
    return run {
      do {
        guard let path = try path() else { throw Host.failure("other", "There is no such folder.") }
        let operation: [String: Any] =
          if folder {
            ["op": "makeDirectory", "path": path]
          } else if let url {
            // A file made here never replaces one already there.
            ["op": "upload", "file": url.path, "path": path, "replace": false]
          } else {
            throw Host.failure("other", "Only files and folders can be made here.")
          }
        completionHandler(try host.item(operation), [], false, nil)
      } catch {
        completionHandler(nil, [], false, error)
      }
    }
  }

  func modifyItem(
    _ item: NSFileProviderItem, baseVersion version: NSFileProviderItemVersion,
    changedFields: NSFileProviderItemFields, contents newContents: URL?,
    options: NSFileProviderModifyItemOptions = [], request: NSFileProviderRequest,
    completionHandler: @escaping (NSFileProviderItem?, NSFileProviderItemFields, Bool, Error?) -> Void
  ) -> Progress {
    let host = host
    let from = item.itemIdentifier.path
    let moved = changedFields.contains(.filename) || changedFields.contains(.parentItemIdentifier)
    let to = Self.path(in: item.parentItemIdentifier, named: item.filename, host: host)
    return run {
      do {
        var path = from
        var changed = try host.item(["op": "stat", "path": from])
        if moved, let to = try to(), to != from {
          changed = try host.item(["op": "rename", "from": from, "to": to])
          path = to
        }
        if changedFields.contains(.contents), let newContents {
          // A save in an app that opened it: what the person asked for.
          changed = try host.item(["op": "upload", "file": newContents.path, "path": path, "replace": true])
        }
        completionHandler(changed, [], false, nil)
      } catch {
        completionHandler(nil, [], false, error)
      }
    }
  }

  func deleteItem(
    identifier: NSFileProviderItemIdentifier, baseVersion version: NSFileProviderItemVersion,
    options: NSFileProviderDeleteItemOptions = [], request: NSFileProviderRequest,
    completionHandler: @escaping (Error?) -> Void
  ) -> Progress {
    let host = host
    let recursive = options.contains(.recursive)
    return run {
      do {
        _ = try host.perform(["op": "remove", "path": identifier.path, "recursive": recursive])
        completionHandler(nil)
      } catch {
        completionHandler(error)
      }
    }
  }

  func enumerator(
    for containerItemIdentifier: NSFileProviderItemIdentifier, request: NSFileProviderRequest
  ) throws -> NSFileProviderEnumerator {
    Folder(host: host, folder: containerItemIdentifier)
  }

  /// The far side's path of `name` in `parent`, the home's resolved by
  /// asking: the root's identifier is not a path.
  private static func path(
    in parent: NSFileProviderItemIdentifier, named name: String, host: Host
  ) -> @Sendable () throws -> String? {
    let folder = parent.path
    return {
      let base: String
      if folder.isEmpty {
        guard let home = try host.perform(["op": "home"]) as? String else { return nil }
        base = home
      } else {
        base = folder
      }
      return base.hasSuffix("/") ? base + name : base + "/" + name
    }
  }
}

/// A folder's contents, listed whole each time: SFTP says nothing of what
/// changed, so a change is a new listing.
final class Folder: NSObject, NSFileProviderEnumerator {
  private let host: Host
  private let folder: NSFileProviderItemIdentifier

  init(host: Host, folder: NSFileProviderItemIdentifier) {
    self.host = host
    self.folder = folder
  }

  func invalidate() {}

  /// Nothing is kept anywhere but on the host: no working set, no trash.
  private var listed: Bool { folder != .workingSet && folder != .trashContainer }

  private func items() throws -> [Item] {
    guard listed else { return [] }
    let value = try host.perform(["op": "list", "path": folder.path]) as? [[String: Any]] ?? []
    return value.compactMap(Item.init)
  }

  func enumerateItems(for observer: NSFileProviderEnumerationObserver, startingAt page: NSFileProviderPage) {
    DispatchQueue.global(qos: .userInitiated).async { [self] in
      do {
        observer.didEnumerate(try items())
        observer.finishEnumerating(upTo: nil)
      } catch {
        observer.finishEnumeratingWithError(error)
      }
    }
  }

  func enumerateChanges(for observer: NSFileProviderChangeObserver, from anchor: NSFileProviderSyncAnchor) {
    DispatchQueue.global(qos: .userInitiated).async { [self] in
      do {
        observer.didUpdate(try items())
        observer.finishEnumeratingChanges(upTo: Self.now, moreComing: false)
      } catch {
        observer.finishEnumeratingWithError(error)
      }
    }
  }

  func currentSyncAnchor(completionHandler: @escaping (NSFileProviderSyncAnchor?) -> Void) {
    completionHandler(Self.now)
  }

  private static var now: NSFileProviderSyncAnchor {
    NSFileProviderSyncAnchor(Data("\(Date().timeIntervalSince1970)".utf8))
  }
}
