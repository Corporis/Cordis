#if os(macOS)
import Carbon.HIToolbox
import Foundation

/// A chord as the Carbon hotkey API names it, for the quick-terminal shortcut.
extension KeyBinding {
  private static let keyNamesByCode: [UInt16: String] = [
    36: "return", 76: "return", 48: "tab", 49: "space", 51: "backspace", 53: "escape",
    117: "delete", 115: "home", 119: "end", 116: "pageup", 121: "pagedown",
    123: "left", 124: "right", 125: "down", 126: "up",
    122: "f1", 120: "f2", 99: "f3", 118: "f4", 96: "f5", 97: "f6", 98: "f7",
    100: "f8", 101: "f9", 109: "f10", 103: "f11", 111: "f12", 105: "f13",
    107: "f14", 113: "f15", 106: "f16", 64: "f17", 79: "f18", 80: "f19", 90: "f20",
  ]

  /// Carbon registration uses the same ASCII-capable layout as local shortcuts.
  var carbonKeyCode: UInt16? {
    if let code = Self.keyNamesByCode.filter({ $0.value == key }).keys.min() { return code }
    return (UInt16(0)..<128).first {
      Self.asciiCharacter(keyCode: $0)?.lowercased() == key
        || (modifiers.contains(.shift)
          && Self.asciiCharacter(keyCode: $0, modifiers: UInt32(shiftKey >> 8))?.lowercased() == key)
    }
  }

  /// What a key types with no modifiers on the ASCII-capable layout.
  ///
  /// A shortcut is a chord of keys, and macOS reads ⌘ chords from that
  /// layout whatever input method is active: with Pinyin on, the "[" key
  /// types "【", but ⇧⌘[ is still ⇧⌘[. Reading the active input source
  /// instead made the chord depend on what language someone was typing.
  static func asciiCharacter(keyCode: UInt16, modifiers: UInt32 = 0) -> String? {
    guard let source = TISCopyCurrentASCIICapableKeyboardLayoutInputSource()?.takeRetainedValue(),
      let property = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData)
    else { return nil }
    let layout = Unmanaged<CFData>.fromOpaque(property).takeUnretainedValue() as Data
    var deadKeys: UInt32 = 0
    var length = 0
    var characters = [UniChar](repeating: 0, count: 4)
    let status = layout.withUnsafeBytes { raw -> OSStatus in
      guard let keyboard = raw.baseAddress?.assumingMemoryBound(to: UCKeyboardLayout.self) else {
        return OSStatus(paramErr)
      }
      return UCKeyTranslate(
        keyboard, keyCode, UInt16(kUCKeyActionDown), modifiers, UInt32(LMGetKbdType()),
        OptionBits(1 << kUCKeyTranslateNoDeadKeysBit), &deadKeys, characters.count, &length,
        &characters)
    }
    guard status == noErr, length > 0 else { return nil }
    return String(utf16CodeUnits: characters, count: length)
  }
}
#endif
