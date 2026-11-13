import Foundation

// The workspace's own commands and their default chords. The GPUI host
// owns the catalog it shows; this list seeds the store's conflict checks.
enum WorkspaceAction: String, CaseIterable {
  case newTab, closeTerminal, previousTerminal, nextTerminal, renameTab
  case newTerminal, changeHost, closeTab, closeWindow, commandMenu, quickSwitch, inspector, zen
  case switchHost1, switchHost2, switchHost3, switchHost4
  case previousTab, nextTab, renameTerminal, manageHosts
  case toggleTabBar
  case restoreTab
  case splitLeft, splitRight, splitUp, splitDown, joinGroups
  case reconnect
  case takeOver
  case quickTerminal, alwaysOnTop
  case openPath

  /// The tab bar, zen and closing the window belong to a Mac window. The inspector and splits
  /// are here everywhere, and `TabSet.canPerform` keeps them to a window
  /// wide enough for them — an iPad, not a phone.
  static var available: [Self] {
    #if os(macOS)
      allCases
    #else
      allCases.filter {
        $0 != .toggleTabBar && $0 != .zen && $0 != .closeWindow && $0 != .quickTerminal
          && $0 != .alwaysOnTop && $0 != .openPath
      }
    #endif
  }

  var command: KeyBindingCommand {
    // Command shortcuts leave Unix Control/Meta editing keys available to
    // the terminal unless the user explicitly assigns them.
    //
    // Closing goes terminal, tab, window as the modifiers grow — ⌘W, ⌥⌘W,
    // ⇧⌘W — the way terminals with splits do it, so the commonest close
    // takes the least. A tab holding one terminal goes with it either way.
    switch self {
    case .newTerminal: definition("New Terminal", "Terminal", KeyBinding("n"))
    case .newTab: definition("New Tab", "File", KeyBinding("t"))
    case .closeTerminal: definition("Close Terminal", "File", KeyBinding("w"))
    case .previousTerminal: definition("Previous Terminal", "Terminal", KeyBinding("up", [.command, .option]))
    case .nextTerminal: definition("Next Terminal", "Terminal", KeyBinding("down", [.command, .option]))
    case .renameTab: definition("Rename Tab", "File")
    case .changeHost: definition("Change Host…", "Host", KeyBinding("h", [.command, .shift]))
    // The library's order, this machine first. ⌘1 is that first host.
    case .switchHost1: definition("Host 1", "Host", KeyBinding("1"))
    case .switchHost2: definition("Host 2", "Host", KeyBinding("2"))
    case .switchHost3: definition("Host 3", "Host", KeyBinding("3"))
    case .switchHost4: definition("Host 4", "Host", KeyBinding("4"))
    case .closeTab: definition("Close Tab", "File", KeyBinding("w", [.command, .option]))
    case .closeWindow: definition("Close Window", "File", KeyBinding("w", [.command, .shift]))
    case .restoreTab: definition("Reopen Closed Tab", "File", KeyBinding("t", [.command, .shift]))
    // One chord, iTerm2's Open Quickly. Taken before a system menu item on the same keys.
    case .commandMenu: definition("Command Palette", "View", KeyBinding("o", [.command, .shift]))
    case .quickTerminal: definition("Toggle Quick Terminal", "Window", KeyBinding("`", .control))
    case .alwaysOnTop: definition("Keep Window on Top", "Window")
    case .quickSwitch: definition("Quick Switch…", "View", KeyBinding("p"))
    case .inspector: definition("Inspector", "View")
    // No default: ⌘S is Save on a Mac, and hiding the strip is rare.
    case .toggleTabBar: definition("Toggle Tab Bar", "View")
    case .zen: definition("Zen Mode", "View", KeyBinding("z", [.command, .shift]))
    // ⇧⌘[ and ⇧⌘] are what Safari, Terminal and most tabbed Mac apps use.
    case .previousTab:
      definition("Previous Tab", "Window", KeyBinding("left", [.command, .option]), KeyBinding("[", [.command, .shift]))
    case .nextTab:
      definition("Next Tab", "Window", KeyBinding("right", [.command, .option]), KeyBinding("]", [.command, .shift]))
    case .renameTerminal: definition("Rename Terminal", "Terminal", KeyBinding("r"))
    case .manageHosts: definition("Manage Hosts…", "Host")
    case .splitLeft: definition("Split Left", "Terminal")
    case .splitUp: definition("Split Up", "Terminal")
    case .splitRight: definition("Split Right", "Terminal", KeyBinding("\\"))
    case .splitDown: definition("Split Down", "Terminal", KeyBinding("\\", [.command, .shift]))
    case .joinGroups: definition("Join All Splits", "Terminal")
    case .reconnect: definition("Reconnect", "Terminal")
    case .takeOver: definition("Take Over", "Terminal")
    case .openPath: definition("Open Path…", "File", KeyBinding("o"))
    }
  }

  /// Where ⌘1…⌘4 land in the host library. Nil for every other command.
  var hostSlot: Int? {
    switch self {
    case .switchHost1: 0
    case .switchHost2: 1
    case .switchHost3: 2
    case .switchHost4: 3
    default: nil
    }
  }

  static let hostSwitches: [Self] = [.switchHost1, .switchHost2, .switchHost3, .switchHost4]

  /// The commands a chord still reaches while a text field is being edited.
  /// The palettes are opened, swapped and closed from inside their own
  /// search fields, and no field gives these chords a meaning. Every other
  /// chord goes the way it goes in any Mac text field — the field and the
  /// Edit menu first — so ⇧⌘Z there is Redo, not Zen (spec §4).
  static func answersWhileEditingText(_ id: String) -> Bool {
    switch Self(rawValue: id) {
    case .commandMenu, .quickSwitch, .closeTerminal, .closeTab, .closeWindow: true
    default: false
    }
  }

  private func definition(_ title: String, _ group: String,
                          _ primary: KeyBinding? = nil, _ secondary: KeyBinding? = nil) -> KeyBindingCommand {
    KeyBindingCommand(id: rawValue, title: title, group: group, defaults: [primary, secondary])
  }
}
