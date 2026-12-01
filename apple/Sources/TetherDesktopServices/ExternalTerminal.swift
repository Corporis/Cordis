#if os(macOS)
import AppKit
import Foundation

/// A tty that belongs to Terminal.app, not to a tab in this process.
enum ExternalTerminal {
  static func focus(device: String) -> Bool {
    guard let source = script(device: device) else { return false }
    var error: NSDictionary?
    let result = NSAppleScript(source: source)?.executeAndReturnError(&error)
    return error == nil && result?.booleanValue == true
  }

  /// `device` is interpolated into AppleScript, so it has to be a bare tty path.
  static func script(device: String) -> String? {
    guard device.range(of: #"^/dev/(ttys\d+|pts/\d+)$"#, options: .regularExpression) != nil else {
      return nil
    }
    return """
    tell application "Terminal"
      if not running then return false
      repeat with w in windows
        repeat with t in tabs of w
          if tty of t is "\(device)" then
            set selected tab of w to t
            set index of w to 1
            activate
            return true
          end if
        end repeat
      end repeat
      return false
    end tell
    """
  }
}
#endif
