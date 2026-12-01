#if os(iOS)
  import ActivityKit
  import Foundation

  /// The Live Activities of the plugins at work. The desktop decides which
  /// (`tether_desktop_core::live`) and hands the whole set each time it
  /// changes; this starts, updates and ends the system's to match. The system
  /// draws them; nothing here asks anything.
  @MainActor
  enum PluginLive {
    /// The set last asked for, applied one at a time in order.
    private static var wanted: [String: PluginLiveAttributes.ContentState]?
    private static var applying = false

    /// `activities`: `[{id, name, detail, tint}]`. Live Activities turned
    /// off in Settings is the person's own no: nothing starts, quietly.
    static func show(_ activities: [[String: Any]]) {
      var set: [String: PluginLiveAttributes.ContentState] = [:]
      for activity in activities {
        guard let id = activity["id"] as? String, !id.isEmpty else { continue }
        set[id] = PluginLiveAttributes.ContentState(
          name: activity["name"] as? String ?? "",
          detail: activity["detail"] as? String ?? "",
          tint: UInt32(truncatingIfNeeded: activity["tint"] as? Int ?? 0))
      }
      wanted = set
      pump()
    }

    private static func pump() {
      guard !applying else { return }
      applying = true
      Task { @MainActor in
        while let set = wanted {
          wanted = nil
          await apply(set)
        }
        applying = false
      }
    }

    /// Ends what is not wanted — the last launch's too — then shows the rest.
    private static func apply(_ set: [String: PluginLiveAttributes.ContentState]) async {
      var running: [String: Activity<PluginLiveAttributes>] = [:]
      for activity in Activity<PluginLiveAttributes>.activities {
        let id = activity.attributes.pluginID
        if set[id] == nil || running[id] != nil {
          await activity.end(nil, dismissalPolicy: .immediate)
        } else {
          running[id] = activity
        }
      }
      guard ActivityAuthorizationInfo().areActivitiesEnabled else { return }
      for (id, state) in set {
        let content = ActivityContent(state: state, staleDate: Date().addingTimeInterval(15 * 60))
        if let activity = running[id] {
          if activity.content.state != state { await activity.update(content) }
        } else {
          _ = try? Activity.request(
            attributes: PluginLiveAttributes(pluginID: id), content: content, pushType: nil)
        }
      }
    }
  }
#endif
