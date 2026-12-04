import AppIntents
import ExtensionFoundation
import Foundation

/// Shortcuts' way into Tether. The extension knows no host: it hands the
/// name on as an `ssh://` link, and the app — the library's one reader
/// here — opens the host it names, or a new one filled in.
@main
struct TetherIntents: AppIntentsExtension {}

struct ConnectToHost: AppIntent {
  static let title: LocalizedStringResource = "Connect to Host"
  static let description = IntentDescription("Opens a terminal on a host in Tether.")

  @Parameter(title: "Host", requestValueDialog: "Which host?")
  var host: String

  static var parameterSummary: some ParameterSummary {
    Summary("Connect to \(\.$host)")
  }

  func perform() async throws -> some IntentResult & OpensIntent {
    guard let url = HostLink.url(for: host) else { throw HostLink.Unnamed() }
    return .result(opensIntent: OpenURLIntent(url))
  }
}

struct TetherShortcuts: AppShortcutsProvider {
  static var appShortcuts: [AppShortcut] {
    AppShortcut(
      intent: ConnectToHost(),
      phrases: ["Connect with \(.applicationName)"],
      shortTitle: "Connect to Host",
      systemImageName: "terminal"
    )
  }
}

enum HostLink {
  struct Unnamed: Error, CustomLocalizedStringResourceConvertible {
    var localizedStringResource: LocalizedStringResource { "No Host" }
  }

  /// `ssh://<name>`, the name escaped so a space or an `@` stays a name.
  static func url(for name: String) -> URL? {
    let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
    var kept = CharacterSet.alphanumerics
    kept.insert(charactersIn: "-._~")
    guard !name.isEmpty, let escaped = name.addingPercentEncoding(withAllowedCharacters: kept)
    else { return nil }
    return URL(string: "ssh://\(escaped)")
  }
}
