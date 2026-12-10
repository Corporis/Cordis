#if os(iOS)
  import BackgroundTasks
  import Foundation

  /// The system's continued work (`BGContinuedProcessingTask`): a task for
  /// each kind of work the desktop wants kept running while the app is away
  /// — copies in flight, sessions kept — which the system shows as a Live
  /// Activity with Stop. The desktop decides what is wanted
  /// (`cordis_desktop_core::background`) and hands the whole set each second
  /// while any is; this submits, updates and completes the system's tasks to
  /// match, and answers which the system ended — expired, or stopped by the
  /// person — and which it would not start. Nothing here asks anything.
  @MainActor
  enum ContinuedWork {
    private struct Wanted: Equatable {
      var title: String
      var subtitle: String
      var done: Int64
      var total: Int64
    }

    private enum Slot {
      /// Submitted, not yet launched by the system.
      case submitted(String)
      case running(String, BGContinuedProcessingTask)
    }

    private static var slots: [String: Slot] = [:]
    private static var latest: [String: Wanted] = [:]
    /// Ended by the system since the desktop last asked.
    private static var ended: [String] = []
    /// Kinds not submitted again until the desktop stops wanting them: the
    /// system ended or refused their task, and the desktop is told so.
    private static var held: Set<String> = []

    /// `work`: `[{kind, title, subtitle, done, total}]`. Answers
    /// `{ended: [kind], refused: {kind: reason}}`.
    static func show(_ work: [[String: Any]]) -> [String: Any] {
      var wanted: [String: Wanted] = [:]
      for item in work {
        guard let kind = item["kind"] as? String, !kind.isEmpty else { continue }
        wanted[kind] = Wanted(
          title: item["title"] as? String ?? "",
          subtitle: item["subtitle"] as? String ?? "",
          done: (item["done"] as? NSNumber)?.int64Value ?? 0,
          total: (item["total"] as? NSNumber)?.int64Value ?? 0)
      }
      latest = wanted
      for (kind, slot) in slots where wanted[kind] == nil {
        finish(slot)
        slots[kind] = nil
      }
      held = held.filter { wanted[$0] != nil }
      var refused: [String: String] = [:]
      for (kind, want) in wanted {
        switch slots[kind] {
        case .running(_, let task)?:
          apply(want, to: task)
        case .submitted?:
          break
        case nil:
          guard !held.contains(kind) else { continue }
          do {
            try submit(kind, want)
          } catch {
            held.insert(kind)
            refused[kind] = reason(error)
          }
        }
      }
      let answer: [String: Any] = ["ended": ended, "refused": refused]
      ended = []
      return answer
    }

    /// A request for `kind`'s task, under an identifier of its own: the
    /// system kills an app that registers one identifier twice. Its prefix
    /// is in `BGTaskSchedulerPermittedIdentifiers` (`<bundle>.<kind>.*`).
    private static func submit(_ kind: String, _ want: Wanted) throws {
      let bundle = Bundle.main.bundleIdentifier ?? ""
      let identifier = "\(bundle).\(kind).\(UUID().uuidString)"
      let registered = BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: .main) {
        task in
        MainActor.assumeIsolated { launched(task, kind: kind, identifier: identifier) }
      }
      guard registered else { throw BGTaskScheduler.Error(.notPermitted) }
      let request = BGContinuedProcessingTaskRequest(
        identifier: identifier, title: want.title, subtitle: want.subtitle)
      // Copies wait their turn; a keep the person just asked for starts now or says why not.
      request.strategy = kind == "keep" ? .fail : .queue
      try BGTaskScheduler.shared.submit(request)
      slots[kind] = .submitted(identifier)
    }

    private static func launched(_ task: BGTask, kind: String, identifier: String) {
      guard let task = task as? BGContinuedProcessingTask,
        case .submitted(let submitted)? = slots[kind], submitted == identifier,
        let want = latest[kind]
      else {
        task.setTaskCompleted(success: true)
        return
      }
      task.expirationHandler = {
        Task { @MainActor in expired(kind: kind, identifier: identifier) }
      }
      slots[kind] = .running(identifier, task)
      apply(want, to: task)
    }

    /// The system's end: its time, its conditions, or the person's Stop.
    private static func expired(kind: String, identifier: String) {
      guard case .running(let running, let task)? = slots[kind], running == identifier else { return }
      task.setTaskCompleted(success: false)
      slots[kind] = nil
      held.insert(kind)
      ended.append(kind)
    }

    private static func apply(_ want: Wanted, to task: BGContinuedProcessingTask) {
      if task.title != want.title || task.subtitle != want.subtitle {
        task.updateTitle(want.title, subtitle: want.subtitle)
      }
      task.progress.totalUnitCount = want.total
      task.progress.completedUnitCount = min(want.done, want.total)
    }

    /// The work is over, or no longer wanted: done, as far as the system goes.
    private static func finish(_ slot: Slot) {
      switch slot {
      case .submitted(let identifier):
        BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: identifier)
      case .running(_, let task):
        task.setTaskCompleted(success: true)
      }
    }

    private static func reason(_ error: Error) -> String {
      switch (error as? BGTaskScheduler.Error)?.code {
      case .unavailable?: "Background work is turned off for this app."
      case .notPermitted?: "This app may not run in the background."
      case .immediateRunIneligible?: "The system cannot run it now."
      case .tooManyPendingTaskRequests?: "Too much background work is waiting."
      default: error.localizedDescription
      }
    }
  }
#endif
