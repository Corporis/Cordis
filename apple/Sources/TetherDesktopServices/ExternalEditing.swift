import Foundation
import UniformTypeIdentifiers

/// Whether a remote file may be opened in another app to be edited. One that
/// would run rather than open — an app, a script, a package — is not.
func allowsExternalEditing(_ name: String) -> Bool {
  let ext = (name as NSString).pathExtension.lowercased()
  if riskyExtensions.contains(ext) { return false }
  guard let type = UTType(filenameExtension: ext) else { return true }
  return ![UTType.executable, .application, .applicationBundle, .script, .unixExecutable]
    .contains { type.conforms(to: $0) }
}

private let riskyExtensions: Set<String> = [
    "app", "command", "tool", "pkg", "mpkg", "terminal", "workflow", "action", "sh", "bash",
    "zsh", "csh", "fish", "scpt", "applescript", "jar", "webloc", "inetloc", "fileloc",
]
