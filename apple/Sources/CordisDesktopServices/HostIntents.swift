import AppIntents
import Foundation

/// Shortcuts' actions that need a login, performed in the app's own process
/// (Decisions/0037): a command's output, a file sent, a file fetched. No
/// secret leaves the app. Each waits here until the desktop takes it
/// (`takeIntents`) and answers it (`intentResult`); the desktop finds the
/// host, logs in as a terminal would, and asks nothing while it is not in
/// front.
@MainActor
final class IntentQueue {
  static let shared = IntentQueue()

  /// How long a request waits for the desktop before the Shortcut is told.
  static let patience: Duration = .seconds(180)

  private var queued: [[String: String]] = []
  private var waiting: [String: CheckedContinuation<IntentReply, Error>] = [:]

  /// Requests not yet taken.
  var count: Int { queued.count }

  /// `request` handed to the desktop, and its answer.
  func ask(_ request: [String: String]) async throws -> IntentReply {
    let id = UUID().uuidString
    var request = request
    request["id"] = id
    queued.append(request)
    Task { [weak self] in
      try? await Task.sleep(for: Self.patience)
      self?.fail(id, IntentFailure("Cordis did not answer."))
    }
    return try await withCheckedThrowingContinuation { waiting[id] = $0 }
  }

  /// Every request not yet taken, once.
  func take() -> [[String: String]] {
    defer { queued.removeAll() }
    return queued
  }

  /// The desktop's answer to one request: a value, or why there is none.
  func answer(_ message: [String: Any]) throws {
    guard let id = message["id"] as? String else { throw IdentityError.invalidConfiguration }
    if let error = message["error"] as? String {
      fail(id, IntentFailure(error))
      return
    }
    let value = message["value"] as? [String: Any] ?? [:]
    let reply = IntentReply(
      stdout: value["stdout"] as? String ?? "",
      stderr: value["stderr"] as? String ?? "",
      status: (value["status"] as? NSNumber)?.intValue,
      path: value["path"] as? String,
      file: value["file"] as? String)
    waiting.removeValue(forKey: id)?.resume(returning: reply)
  }

  private func fail(_ id: String, _ error: Error) {
    queued.removeAll { $0["id"] == id }
    waiting.removeValue(forKey: id)?.resume(throwing: error)
  }
}

/// What the desktop answered.
struct IntentReply: Sendable, Equatable {
  var stdout = ""
  var stderr = ""
  var status: Int?
  var path: String?
  var file: String?
}

/// Why an action failed, in the words the desktop chose.
struct IntentFailure: Error, CustomLocalizedStringResourceConvertible {
  let text: String
  init(_ text: String) { self.text = text }
  var localizedStringResource: LocalizedStringResource { "\(text)" }
}

struct RunCommandOutput: AppIntent {
  static let title: LocalizedStringResource = "Run Command"
  static let description = IntentDescription(
    "Runs a command on a host, without a terminal, and gives back what it printed.")
  // On an iPhone the app comes to the front to run one: a login may have
  // a question, and only a window in front asks it.
  #if os(iOS)
  static let openAppWhenRun = true
  #endif

  @Parameter(title: "Command", requestValueDialog: "Which command?")
  var command: String

  @Parameter(title: "Host", requestValueDialog: "On which host?")
  var host: String

  static var parameterSummary: some ParameterSummary {
    Summary("Run \(\.$command) on \(\.$host)")
  }

  func perform() async throws -> some IntentResult & ReturnsValue<String> {
    let reply = try await IntentQueue.shared.ask(["kind": "run", "host": host, "command": command])
    if let status = reply.status, status != 0 {
      let said = reply.stderr.trimmingCharacters(in: .whitespacesAndNewlines)
      throw IntentFailure(said.isEmpty ? "The command ended with status \(status)." : said)
    }
    return .result(value: reply.stdout)
  }
}

struct UploadFile: AppIntent {
  static let title: LocalizedStringResource = "Upload File"
  static let description = IntentDescription(
    "Copies a file to a folder on a host. A file of the same name there is left alone.")
  // On an iPhone the app comes to the front to run one: a login may have
  // a question, and only a window in front asks it.
  #if os(iOS)
  static let openAppWhenRun = true
  #endif

  @Parameter(title: "File")
  var file: IntentFile

  @Parameter(title: "Host", requestValueDialog: "To which host?")
  var host: String

  @Parameter(title: "Folder", default: "~")
  var folder: String

  static var parameterSummary: some ParameterSummary {
    Summary("Upload \(\.$file) to \(\.$folder) on \(\.$host)")
  }

  func perform() async throws -> some IntentResult & ReturnsValue<String> {
    let staging = FileManager.default.temporaryDirectory
      .appending(path: "cordis-upload-\(UUID().uuidString)", directoryHint: .isDirectory)
    try FileManager.default.createDirectory(at: staging, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: staging) }
    let name = file.filename.isEmpty ? "File" : file.filename
    let source = staging.appending(path: name)
    try file.data.write(to: source)
    let reply = try await IntentQueue.shared.ask(
      ["kind": "upload", "host": host, "file": source.path, "folder": folder])
    return .result(value: reply.path ?? "")
  }
}

struct DownloadFile: AppIntent {
  static let title: LocalizedStringResource = "Download File"
  static let description = IntentDescription("Copies a file from a host to this device.")
  // On an iPhone the app comes to the front to run one: a login may have
  // a question, and only a window in front asks it.
  #if os(iOS)
  static let openAppWhenRun = true
  #endif

  @Parameter(title: "Path", requestValueDialog: "Which file?")
  var path: String

  @Parameter(title: "Host", requestValueDialog: "From which host?")
  var host: String

  static var parameterSummary: some ParameterSummary {
    Summary("Download \(\.$path) from \(\.$host)")
  }

  func perform() async throws -> some IntentResult & ReturnsValue<IntentFile> {
    let into = FileManager.default.temporaryDirectory
      .appending(path: "cordis-download-\(UUID().uuidString)", directoryHint: .isDirectory)
    try FileManager.default.createDirectory(at: into, withIntermediateDirectories: true)
    let reply = try await IntentQueue.shared.ask(
      ["kind": "download", "host": host, "path": path, "into": into.path])
    guard let fetched = reply.file else { throw IntentFailure("Nothing was downloaded.") }
    let url = URL(fileURLWithPath: fetched)
    return .result(value: IntentFile(fileURL: url, filename: url.lastPathComponent))
  }
}
