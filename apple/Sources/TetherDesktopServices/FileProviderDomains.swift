import FileProvider
import Foundation

/// The hosts the Files app lists, one domain each (Decisions/0037). The
/// desktop says which; the extension reads everything else from the
/// snapshot the desktop keeps in the keychain. A build that carries no
/// extension — one with no profile for it — lists nothing.
enum FileProviderDomains {
  /// The domains to have, as identifier and name.
  static func wanted(_ request: [String: Any]) -> [(String, String)] {
    (request["domains"] as? [[String: Any]] ?? []).compactMap { domain in
      guard let id = domain["id"] as? String, !id.isEmpty,
        let name = domain["name"] as? String
      else { return nil }
      return (id, name)
    }
  }

  /// Adds the domains not yet there, renames those that changed, and
  /// removes the hosts no longer listed.
  static func set(_ wanted: [(String, String)]) {
    let carried = Bundle.main.builtInPlugInsURL
      .map { FileManager.default.fileExists(atPath: $0.appending(path: "TetherFiles.appex").path) } ?? false
    guard carried else { return }
    Task {
      let present: [NSFileProviderDomain]
      do {
        present = try await NSFileProviderManager.domains()
      } catch {
        report(error)
        return
      }
      let names = Dictionary(wanted, uniquingKeysWith: { first, _ in first })
      for domain in present where names[domain.identifier.rawValue] != domain.displayName {
        do { try await NSFileProviderManager.remove(domain) } catch { report(error) }
      }
      let kept = Set(present.filter { names[$0.identifier.rawValue] == $0.displayName }
        .map(\.identifier.rawValue))
      for (id, name) in wanted where !kept.contains(id) {
        let domain = NSFileProviderDomain(
          identifier: NSFileProviderDomainIdentifier(rawValue: id), displayName: name)
        do { try await NSFileProviderManager.add(domain) } catch { report(error) }
      }
    }
  }

  private static func report(_ error: Error) {
    FileHandle.standardError.write(Data("tether-desktop: Files: \(error.localizedDescription)\n".utf8))
  }
}
