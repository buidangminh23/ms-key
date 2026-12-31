import AppKit
import Carbon
import Foundation
import IOKit.hidsystem

public enum MacKeycode {
    private static let vkMap: [Int: UInt32] = [
        kVK_ANSI_A: 0x41, kVK_ANSI_B: 0x42, kVK_ANSI_C: 0x43, kVK_ANSI_D: 0x44,
        kVK_ANSI_E: 0x45, kVK_ANSI_F: 0x46, kVK_ANSI_G: 0x47, kVK_ANSI_H: 0x48,
        kVK_ANSI_I: 0x49, kVK_ANSI_J: 0x4A, kVK_ANSI_K: 0x4B, kVK_ANSI_L: 0x4C,
        kVK_ANSI_M: 0x4D, kVK_ANSI_N: 0x4E, kVK_ANSI_O: 0x4F, kVK_ANSI_P: 0x50,
        kVK_ANSI_Q: 0x51, kVK_ANSI_R: 0x52, kVK_ANSI_S: 0x53, kVK_ANSI_T: 0x54,
        kVK_ANSI_U: 0x55, kVK_ANSI_V: 0x56, kVK_ANSI_W: 0x57, kVK_ANSI_X: 0x58,
        kVK_ANSI_Y: 0x59, kVK_ANSI_Z: 0x5A,
        kVK_ANSI_0: 0x30, kVK_ANSI_1: 0x31, kVK_ANSI_2: 0x32, kVK_ANSI_3: 0x33,
        kVK_ANSI_4: 0x34, kVK_ANSI_5: 0x35, kVK_ANSI_6: 0x36, kVK_ANSI_7: 0x37,
        kVK_ANSI_8: 0x38, kVK_ANSI_9: 0x39,
        kVK_F1: 0x70, kVK_F2: 0x71, kVK_F3: 0x72, kVK_F4: 0x73,
        kVK_F5: 0x74, kVK_F6: 0x75, kVK_F7: 0x76, kVK_F8: 0x77,
        kVK_F9: 0x78, kVK_F10: 0x79, kVK_F11: 0x7A, kVK_F12: 0x7B,
        kVK_Space: 0x20, kVK_Return: 0x0D, kVK_ANSI_KeypadEnter: 0x0D, kVK_Tab: 0x09,
        kVK_Delete: 0x08, kVK_ForwardDelete: 0x2E, kVK_Escape: 0x1B,
        kVK_ANSI_Semicolon: 0xBA, kVK_ANSI_Equal: 0xBB, kVK_ANSI_Comma: 0xBC,
        kVK_ANSI_Minus: 0xBD, kVK_ANSI_Period: 0xBE, kVK_ANSI_Slash: 0xBF,
        kVK_ANSI_Grave: 0xC0, kVK_ANSI_LeftBracket: 0xDB, kVK_ANSI_Backslash: 0xDC,
        kVK_ANSI_RightBracket: 0xDD, kVK_ANSI_Quote: 0xDE,
        kVK_PageUp: 0x21, kVK_PageDown: 0x22, kVK_End: 0x23, kVK_Home: 0x24,
        kVK_LeftArrow: 0x25, kVK_UpArrow: 0x26, kVK_RightArrow: 0x27, kVK_DownArrow: 0x28,
        kVK_ANSI_Keypad0: 0x60, kVK_ANSI_Keypad1: 0x61, kVK_ANSI_Keypad2: 0x62, kVK_ANSI_Keypad3: 0x63,
        kVK_ANSI_Keypad4: 0x64, kVK_ANSI_Keypad5: 0x65, kVK_ANSI_Keypad6: 0x66, kVK_ANSI_Keypad7: 0x67,
        kVK_ANSI_Keypad8: 0x68, kVK_ANSI_Keypad9: 0x69,
        kVK_ANSI_KeypadMultiply: 0x6A, kVK_ANSI_KeypadPlus: 0x6B, kVK_ANSI_KeypadMinus: 0x6D,
        kVK_ANSI_KeypadDecimal: 0x6E, kVK_ANSI_KeypadDivide: 0x6F,
        kVK_F13: 0x7C, kVK_F14: 0x7D, kVK_F15: 0x7E, kVK_F16: 0x7F,
        kVK_F17: 0x80, kVK_F18: 0x81, kVK_F19: 0x82, kVK_F20: 0x83,
    ]

    private static let unmappedKeyBase: UInt32 = 0x1_0000

    static let letterKeys = vkMap.filter { (0x41...0x5A).contains($0.value) }
        .sorted { $0.value < $1.value }
        .map { CGKeyCode($0.key) }

    public static func toPortableVK(_ keyCode: UInt16) -> UInt32 {
        vkMap[Int(keyCode)] ?? (unmappedKeyBase | UInt32(keyCode))
    }

    public static func isMappedKey(_ keyCode: UInt16) -> Bool {
        vkMap[Int(keyCode)] != nil
    }

    public static func isUsableGlobalHotkey(_ combo: HotkeyComboModel) -> Bool {
        guard combo.key_code != 0 else { return false }
        return combo.ctrl || combo.alt || combo.win_cmd || (0x70...0x87).contains(combo.key_code)
    }

    static func isTypedScalar(_ scalar: UInt32) -> Bool {
        scalar >= 0x20 && scalar != 0x7F && !(0xF700...0xF8FF).contains(scalar)
    }

    static func trailingKeyFlags(_ flags: CGEventFlags) -> CGEventFlags {
        flags.intersection([.maskShift, .maskAlphaShift])
    }

    static func holdStrippedFlags(holdKey: HoldEnglishKey, flags: UInt64) -> UInt64? {
        let control = CGEventFlags.maskControl.rawValue
        let option = CGEventFlags.maskAlternate.rawValue
        let command = CGEventFlags.maskCommand.rawValue
        let held: UInt64
        let rightDevice: UInt64
        let leftDevice: UInt64
        let others: UInt64
        switch holdKey {
        case .rightCtrl:
            (held, rightDevice, leftDevice, others) = (control, 0x2000, 0x0001, option | command)
        case .rightAlt:
            (held, rightDevice, leftDevice, others) = (option, 0x0040, 0x0020, control | command)
        case .none, .rightShift, .leftShift, .capsLock:
            return nil
        }
        guard flags & held != 0, flags & leftDevice == 0, flags & others == 0 else { return nil }
        return flags & ~(held | rightDevice)
    }

    static func holdStrippedKey(
        holdKey: HoldEnglishKey, keyCode: UInt16, flags: UInt64, layout: CFData, keyboardType: UInt32
    ) -> (flags: UInt64, text: String)? {
        guard let stripped = holdStrippedFlags(holdKey: holdKey, flags: flags),
              let text = characters(for: keyCode, flags: stripped, layout: layout, keyboardType: keyboardType),
              text.unicodeScalars.count == 1,
              let scalar = text.unicodeScalars.first?.value, isTypedScalar(scalar) else { return nil }
        return (stripped, text)
    }

    static func characters(for keyCode: UInt16, flags: UInt64, layout: CFData, keyboardType: UInt32) -> String? {
        guard let bytes = CFDataGetBytePtr(layout) else { return nil }
        var modifiers: UInt32 = 0
        if flags & CGEventFlags.maskShift.rawValue != 0 { modifiers |= UInt32(shiftKey >> 8) }
        if flags & CGEventFlags.maskAlphaShift.rawValue != 0 { modifiers |= UInt32(alphaLock >> 8) }
        var deadKeyState: UInt32 = 0
        var length = 0
        var units = [UniChar](repeating: 0, count: 4)
        let status = bytes.withMemoryRebound(to: UCKeyboardLayout.self, capacity: 1) { keyboard in
            UCKeyTranslate(
                keyboard, keyCode, UInt16(kUCKeyActionDown), modifiers, keyboardType,
                OptionBits(1 << kUCKeyTranslateNoDeadKeysBit), &deadKeyState, units.count, &length, &units
            )
        }
        guard status == noErr, length > 0 else { return nil }
        return String(decoding: units.prefix(length), as: UTF16.self)
    }

    public static func isNavigationKey(_ keyCode: UInt16) -> Bool {
        switch Int(keyCode) {
        case kVK_LeftArrow, kVK_RightArrow, kVK_DownArrow, kVK_UpArrow,
             kVK_Home, kVK_End, kVK_PageUp, kVK_PageDown, kVK_ForwardDelete, kVK_Help:
            return true
        default:
            return false
        }
    }

    public static func selectionDigit(for keyCode: UInt16) -> Int? {
        switch Int(keyCode) {
        case kVK_ANSI_1, kVK_ANSI_Keypad1: return 1
        case kVK_ANSI_2, kVK_ANSI_Keypad2: return 2
        case kVK_ANSI_3, kVK_ANSI_Keypad3: return 3
        case kVK_ANSI_4, kVK_ANSI_Keypad4: return 4
        case kVK_ANSI_5, kVK_ANSI_Keypad5: return 5
        case kVK_ANSI_6, kVK_ANSI_Keypad6: return 6
        case kVK_ANSI_7, kVK_ANSI_Keypad7: return 7
        case kVK_ANSI_8, kVK_ANSI_Keypad8: return 8
        default: return nil
        }
    }
}

struct MacHeldKeys {
    private var mask: UInt64 = 0

    mutating func set(_ key: CGKeyCode, down: Bool) {
        let bit = UInt64(1) << key
        if down { mask |= bit } else { mask &= ~bit }
    }

    func contains(_ key: CGKeyCode) -> Bool {
        mask & (UInt64(1) << key) != 0
    }

    func unicodeKey(avoiding trigger: CGKeyCode) -> CGKeyCode {
        MacKeycode.letterKeys.first { $0 != trigger && !contains($0) } ?? CGKeyCode(kVK_ANSI_0)
    }
}

struct SendOptions {
    let heldKeys: MacHeldKeys
    let useClipboard: Bool
    let standardMode: Bool
    let delayMs: Int
    var browserFix1: Bool
    let browserFix2: Bool
}

extension KeyActionResult {
    private static let vietnameseLetters: Set<Unicode.Scalar> = {
        let letters = "đàáảãạăằắẳẵặâầấẩẫậèéẻẽẹêềếểễệìíỉĩịòóỏõọôồốổỗộơờớởỡợùúủũụưừứửữựỳýỷỹỵ"
        return Set((letters + letters.uppercased()).unicodeScalars)
    }()

    var replacesOneVietnameseLetter: Bool {
        guard replace, backspaces == 1, text.unicodeScalars.count == 1,
              let scalar = text.unicodeScalars.first else { return false }
        return Self.vietnameseLetters.contains(scalar)
    }
}

let mskeyEventTag: Int64 = 0x4D53_4B59

enum MacCapsLock {
    static func setSystemState(_ on: Bool) -> Bool {
        let service = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("IOHIDSystem"))
        guard service != 0 else { return false }
        defer { IOObjectRelease(service) }
        var connection: io_connect_t = 0
        guard IOServiceOpen(service, mach_task_self_, UInt32(kIOHIDParamConnectType), &connection) == KERN_SUCCESS else {
            return false
        }
        defer { IOServiceClose(connection) }
        return IOHIDSetModifierLockState(connection, Int32(kIOHIDCapsLockState), on) == KERN_SUCCESS
    }
}

enum CGEventEmitter {
    static let maxCallbackDelayMs = 200

    static func stepDelay(_ delayMs: Int, steps: Int) -> Int {
        steps > 0 ? min(delayMs, maxCallbackDelayMs / steps) : delayMs
    }

    static func makeEventSource() -> CGEventSource? {
        guard let source = CGEventSource(stateID: .privateState) else { return nil }
        source.localEventsSuppressionInterval = 0
        let permitted: CGEventFilterMask = [.permitLocalKeyboardEvents, .permitLocalMouseEvents, .permitSystemDefinedEvents]
        source.setLocalEventsFilterDuringSuppressionState(permitted, state: .eventSuppressionStateSuppressionInterval)
        source.setLocalEventsFilterDuringSuppressionState(permitted, state: .eventSuppressionStateRemoteMouseDrag)
        return source
    }

    @discardableResult
    static func postVirtualKey(_ vk: CGKeyCode, flags: CGEventFlags, delayMs: Int, proxy: CGEventTapProxy? = nil) -> Bool {
        postKeyStroke(vk, flags: flags, delayMs: delayMs) { event in
            if let proxy {
                event.tapPostEvent(proxy)
            } else {
                event.post(tap: .cghidEventTap)
            }
        }
    }

    private static func postKeyStroke(
        _ vk: CGKeyCode, flags: CGEventFlags, delayMs: Int, post: (CGEvent) -> Void
    ) -> Bool {
        let src = makeEventSource()
        guard let down = CGEvent(keyboardEventSource: src, virtualKey: vk, keyDown: true),
              let up = CGEvent(keyboardEventSource: src, virtualKey: vk, keyDown: false) else { return false }
        down.flags = flags
        up.flags = flags
        down.setIntegerValueField(.eventSourceUserData, value: mskeyEventTag)
        up.setIntegerValueField(.eventSourceUserData, value: mskeyEventTag)
        post(down)
        post(up)
        if delayMs > 0 {
            usleep(UInt32(delayMs) * 1000)
        }
        return true
    }

    @discardableResult
    static func postBackspaces(_ count: Int, delayMs: Int, held: Bool, post: (CGEvent) -> Void) -> Int {
        guard count > 0 else { return 0 }
        let delete = CGKeyCode(kVK_Delete)
        if held {
            guard let up = CGEvent(keyboardEventSource: makeEventSource(), virtualKey: delete, keyDown: false) else { return 0 }
            up.flags = []
            up.setIntegerValueField(.eventSourceUserData, value: mskeyEventTag)
            post(up)
        }
        var posted = 0
        for _ in 0..<count {
            guard postKeyStroke(delete, flags: [], delayMs: delayMs, post: post) else { break }
            posted += 1
        }
        return posted
    }

    @discardableResult
    static func postUnicodeText(
        _ text: String, keyCode: CGKeyCode = CGKeyCode(kVK_ANSI_A),
        paceEachKey: Bool, delayMs: Int, post: (CGEvent) -> Void
    ) -> Int {
        let src = makeEventSource()
        var posted = 0
        for scalar in text.unicodeScalars {
            var units = Array(String(scalar).utf16)
            guard let down = CGEvent(keyboardEventSource: src, virtualKey: keyCode, keyDown: true),
                  let up = CGEvent(keyboardEventSource: src, virtualKey: keyCode, keyDown: false) else { return posted }
            for event in [down, up] {
                event.flags = []
                event.setIntegerValueField(.eventSourceUserData, value: mskeyEventTag)
                event.keyboardSetUnicodeString(stringLength: units.count, unicodeString: &units)
                post(event)
            }
            posted += 1
            if paceEachKey && delayMs > 0 {
                usleep(UInt32(delayMs) * 1000)
            }
        }
        if !paceEachKey && delayMs > 0 {
            usleep(UInt32(delayMs) * 1000)
        }
        return posted
    }
}

final class MainWorkTicket: @unchecked Sendable {
    private let lock = NSLock()
    private var settled = false

    func claim() -> Bool { settle() }
    func cancel() -> Bool { settle() }

    private func settle() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard !settled else { return false }
        settled = true
        return true
    }
}

enum MainWork {
    private final class Box<T: Sendable>: @unchecked Sendable {
        var value: T?
    }

    static func run<T: Sendable>(
        waitMs: Int, on queue: DispatchQueue = .main, _ work: @escaping @Sendable (MainWorkTicket) -> T?
    ) -> T? {
        let ticket = MainWorkTicket()
        if queue === DispatchQueue.main && Thread.isMainThread { return work(ticket) }
        let box = Box<T>()
        let done = DispatchSemaphore(value: 0)
        queue.async {
            box.value = work(ticket)
            done.signal()
        }
        if done.wait(timeout: .now() + .milliseconds(waitMs)) == .timedOut {
            if ticket.cancel() { return nil }
            done.wait()
        }
        return box.value
    }
}

struct PendingClipboard {
    let saved: [[(String, Data)]]
    let injectedCount: Int

    static func reusable(_ pending: PendingClipboard?, changeCount: Int) -> [[(String, Data)]]? {
        guard let pending, pending.injectedCount == changeCount else { return nil }
        return pending.saved
    }
}

enum PasteboardSnapshot {
    static func capture(_ pb: NSPasteboard) -> [[(String, Data)]] {
        var result: [[(String, Data)]] = []
        for item in pb.pasteboardItems ?? [] {
            var entries: [(String, Data)] = []
            for type in item.types {
                if let data = item.data(forType: type) {
                    entries.append((type.rawValue, data))
                }
            }
            if !entries.isEmpty {
                result.append(entries)
            }
        }
        return result
    }

    static func restore(_ saved: [[(String, Data)]], to pb: NSPasteboard) {
        pb.clearContents()
        guard !saved.isEmpty else { return }
        var items: [NSPasteboardItem] = []
        for entries in saved {
            let item = NSPasteboardItem()
            for (rawType, data) in entries {
                item.setData(data, forType: NSPasteboard.PasteboardType(rawType))
            }
            items.append(item)
        }
        pb.writeObjects(items)
    }
}
