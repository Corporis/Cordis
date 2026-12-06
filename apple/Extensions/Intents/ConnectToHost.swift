import AppIntents
import ExtensionFoundation
import Foundation

/// Shortcuts' way into Cordis. The extension knows no host: it hands the
/// name on as a link, and the app — the library's one reader here — opens
/// the host it names, or a new one filled in, and asks before it runs a
/// command there.
@main
struct CordisIntents: AppIntentsExtension {}

struct ConnectToHost: AppIntent {
  static let title: LocalizedStringResource = "Connect to Host"
  static let description = IntentDescription("Opens a terminal on a host in Cordis.")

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

struct RunCommand: AppIntent {
  static let title: LocalizedStringResource = "Run in Terminal"
  static let description = IntentDescription(
    "Opens a terminal on a host in Cordis running a command, once you confirm it.")

  @Parameter(title: "Command", requestValueDialog: "Which command?")
  var command: String

  @Parameter(title: "Host", requestValueDialog: "On which host?")
  var host: String

  static var parameterSummary: some ParameterSummary {
    Summary("Run \(\.$command) on \(\.$host)")
  }

  func perform() async throws -> some IntentResult & OpensIntent {
    guard let url = HostLink.run(command, on: host) else { throw HostLink.Unnamed() }
    return .result(opensIntent: OpenURLIntent(url))
  }
}

struct CordisShortcuts: AppShortcutsProvider {
  static var appShortcuts: [AppShortcut] {
    AppShortcut(
      intent: ConnectToHost(),
      phrases: ["Connect with \(.applicationName)"],
      shortTitle: "Connect to Host",
      systemImageName: "terminal"
    )
    AppShortcut(
      intent: RunCommand(),
      phrases: ["Run a command in \(.applicationName)"],
      shortTitle: "Run in Terminal",
      systemImageName: "apple.terminal"
    )
  }
}

enum HostLink {
  struct Unnamed: Error, CustomLocalizedStringResourceConvertible {
    var localizedStringResource: LocalizedStringResource { "No Host" }
  }

  /// `ssh://<name>`, the name escaped so a space or an `@` stays a name.
  static func url(for name: String) -> URL? {
    guard let escaped = escaped(name) else { return nil }
    return URL(string: "ssh://\(escaped)")
  }

  /// `cordis://run?host=<name>&command=<line>`, both escaped whole.
  static func run(_ command: String, on name: String) -> URL? {
    guard let host = escaped(name), let line = escaped(command) else { return nil }
    return URL(string: "cordis://run?host=\(host)&command=\(line)")
  }

  /// Everything but the unreserved characters escaped: a `&`, `=` or `%`
  /// in a name or a command stays part of it.
  private static func escaped(_ text: String) -> String? {
    let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
    var kept = CharacterSet.alphanumerics
    kept.insert(charactersIn: "-._~")
    guard !text.isEmpty else { return nil }
    return text.addingPercentEncoding(withAllowedCharacters: kept)
  }
}
