import AppKit
import ApplicationServices
import Carbon
import Foundation

public enum MacAppDetector {
    public static func frontmostAppIdentifier() -> String {
        if AXIsProcessTrusted() {
            let sys = AXUIElementCreateSystemWide()
            var focusedRef: CFTypeRef?
            if AXUIElementCopyAttributeValue(sys, kAXFocusedApplicationAttribute as CFString, &focusedRef) == .success,
               let axAppRef = focusedRef {
                let axApp = axAppRef as! AXUIElement
                var pid: pid_t = 0
                if AXUIElementGetPid(axApp, &pid) == .success,
                   let running = NSRunningApplication(processIdentifier: pid) {
                    return canonicalName(for: running)
                }
            }
        }
        if let app = NSWorkspace.shared.frontmostApplication {
            return canonicalName(for: app)
        }
        return ""
    }

    private static func focusedTextField(pid: pid_t, timeout: Float) -> AXUIElement? {
        let application = AXUIElementCreateApplication(pid)
        var focusedRef: CFTypeRef?
        guard !IsSecureEventInputEnabled(),
              AXUIElementSetMessagingTimeout(application, timeout) == .success,
              AXUIElementCopyAttributeValue(application, kAXFocusedUIElementAttribute as CFString, &focusedRef) == .success,
              let focused = focusedRef, CFGetTypeID(focused) == AXUIElementGetTypeID() else { return nil }
        let field = focused as! AXUIElement
        var owner: pid_t = 0
        guard AXUIElementGetPid(field, &owner) == .success, owner == pid,
              AXUIElementSetMessagingTimeout(field, timeout) == .success,
              secureFieldStatus(of: field) == false else { return nil }
        return field
    }

    private static func selectedRange(of field: AXUIElement) -> CFRange? {
        var rangeRef: CFTypeRef?
        guard AXUIElementCopyAttributeValue(field, kAXSelectedTextRangeAttribute as CFString, &rangeRef) == .success,
              let rangeVal = rangeRef,
              CFGetTypeID(rangeVal) == AXValueGetTypeID() else {
            return nil
        }
        var selectedRange = CFRange()
        guard AXValueGetValue(rangeVal as! AXValue, .cfRange, &selectedRange) else { return nil }
        return selectedRange
    }

    static func selectionForReplacement(pid: pid_t) -> CFRange? {
        guard let field = focusedTextField(pid: pid, timeout: 0.002) else { return nil }
        return selectedRange(of: field)
    }

    public static func surroundingWordBeforeCaret(maxChars: Int = 32) -> String? {
        guard AXIsProcessTrusted(), let pid = NSWorkspace.shared.frontmostApplication?.processIdentifier,
              let axEl = focusedTextField(pid: pid, timeout: 0.025),
              let selectedRange = selectedRange(of: axEl),
              selectedRange.length == 0,
              selectedRange.location > 0 else {
            return nil
        }
        let sliceStart = max(0, selectedRange.location - maxChars)
        let sliceLen = selectedRange.location - sliceStart
        guard sliceLen > 0 else { return nil }

        var queryRange = CFRange(location: sliceStart, length: sliceLen)
        var prefixText: String?
        if let paramRange = AXValueCreate(.cfRange, &queryRange) {
            var strRef: CFTypeRef?
            if AXUIElementCopyParameterizedAttributeValue(
                axEl,
                kAXStringForRangeParameterizedAttribute as CFString,
                paramRange,
                &strRef
            ) == .success, let s = strRef as? String {
                prefixText = s
            }
        }
        if prefixText == nil {
            var valRef: CFTypeRef?
            if AXUIElementCopyAttributeValue(axEl, kAXValueAttribute as CFString, &valRef) == .success,
               let full = valRef as? String {
                let ns = full as NSString
                if selectedRange.location <= ns.length {
                    prefixText = ns.substring(with: NSRange(location: sliceStart, length: sliceLen))
                }
            }
        }
        guard let prefix = prefixText, !prefix.isEmpty else { return nil }

        var reversedChars: [Character] = []
        for ch in prefix.reversed() {
            if ch.isLetter {
                reversedChars.append(ch)
            } else {
                break
            }
        }
        guard !reversedChars.isEmpty else { return nil }
        let word = String(reversedChars.reversed()).precomposedStringWithCanonicalMapping
        return word.isEmpty ? nil : word
    }

    public static func axCaretBoundsInCocoa() -> CGRect? {
        guard AXIsProcessTrusted(), let pid = NSWorkspace.shared.frontmostApplication?.processIdentifier else { return nil }
        let application = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(application, 0.1)
        var focusedRef: CFTypeRef?
        guard AXUIElementCopyAttributeValue(application, kAXFocusedUIElementAttribute as CFString, &focusedRef) == .success,
              let focused = focusedRef else {
            return nil
        }
        let axEl = focused as! AXUIElement
        AXUIElementSetMessagingTimeout(axEl, 0.1)
        var rangeRef: CFTypeRef?
        guard AXUIElementCopyAttributeValue(axEl, kAXSelectedTextRangeAttribute as CFString, &rangeRef) == .success,
              let rangeVal = rangeRef,
              CFGetTypeID(rangeVal) == AXValueGetTypeID() else {
            return nil
        }
        var boundsRef: CFTypeRef?
        guard AXUIElementCopyParameterizedAttributeValue(
            axEl,
            kAXBoundsForRangeParameterizedAttribute as CFString,
            rangeVal,
            &boundsRef
        ) == .success,
              let boundsVal = boundsRef,
              CFGetTypeID(boundsVal) == AXValueGetTypeID() else {
            return nil
        }
        var axRect = CGRect.zero
        guard AXValueGetValue(boundsVal as! AXValue, .cgRect, &axRect),
              !axRect.isNull,
              !axRect.isInfinite,
              axRect.width > 0 || axRect.height > 0 else {
            return nil
        }
        let primaryHeight = NSScreen.screens.first?.frame.height ?? 0
        guard primaryHeight > 0 else { return nil }
        let cocoaRect = CGRect(
            x: axRect.origin.x,
            y: primaryHeight - axRect.origin.y - axRect.size.height,
            width: axRect.size.width,
            height: axRect.size.height
        )
        let onAnyScreen = NSScreen.screens.contains {
            $0.frame.insetBy(dx: -24, dy: -24).contains(cocoaRect.origin)
        }
        return onAnyScreen ? cocoaRect : nil
    }

    public static func anchorPointNearCaretOrCursor() -> NSPoint {
        if let caret = axCaretBoundsInCocoa() {
            return NSPoint(x: caret.maxX, y: caret.maxY)
        }
        return NSEvent.mouseLocation
    }

    public static func canonicalName(for app: NSRunningApplication) -> String {
        if let url = app.executableURL?.lastPathComponent, !url.isEmpty {
            return url
        }
        if let name = app.localizedName, !name.isEmpty {
            return name
        }
        return app.bundleIdentifier ?? ""
    }

    public static func isBrowserOrSpotlight(_ appName: String) -> Bool {
        let lower = appName.lowercased()
        let targets = [
            "chrome", "safari", "firefox", "arc", "brave", "edge", "opera",
            "spotlight", "raycast", "alfred", "vivaldi", "orion",
        ]
        return targets.contains { lower.contains($0) }
    }

    public static func isTerminalApp(_ appName: String) -> Bool {
        let lower = appName.lowercased()
        let targets = [
            "terminal", "iterm", "warp", "alacritty", "kitty",
            "wezterm", "ghostty", "hyper", "tabby", "tmux",
        ]
        return targets.contains { lower.contains($0) }
    }

    public static func isSecureInputOrPasswordFocused() -> Bool {
        if IsSecureEventInputEnabled() {
            return true
        }
        guard AXIsProcessTrusted() else {
            return false
        }
        let sys = AXUIElementCreateSystemWide()
        var focusedRef: CFTypeRef?
        guard AXUIElementCopyAttributeValue(sys, kAXFocusedUIElementAttribute as CFString, &focusedRef) == .success,
              let focused = focusedRef else {
            return false
        }
        return secureFieldStatus(of: focused as! AXUIElement) != false
    }

    static func secureFieldStatus(of element: AXUIElement) -> Bool? {
        var role: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, kAXRoleAttribute as CFString, &role) == .success,
              let name = role as? String else { return nil }
        if name == kAXSecureTextFieldSubrole { return true }
        var subrole: CFTypeRef?
        let status = AXUIElementCopyAttributeValue(element, kAXSubroleAttribute as CFString, &subrole)
        return secureFieldStatus(subrole: subrole as? String, status: status)
    }

    static func secureFieldStatus(subrole: String?, status: AXError) -> Bool? {
        switch status {
        case .success: return subrole.map { $0 == kAXSecureTextFieldSubrole }
        case .attributeUnsupported, .noValue: return false
        default: return nil
        }
    }

    @MainActor
    public static func isUSKeyboardLayout() -> Bool {
        guard let source = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue(),
              let idPtr = TISGetInputSourceProperty(source, kTISPropertyInputSourceID) else {
            return true
        }
        let sourceID = Unmanaged<CFString>.fromOpaque(idPtr).takeUnretainedValue() as String
        return isUSLayout(sourceID: sourceID)
    }

    private static let usLayoutNames: Set<String> = [
        "US", "ABC", "ABC-India", "British", "British-PC", "Australian", "Canadian", "USExtended", "USInternational-PC",
    ]

    static func isUSLayout(sourceID: String) -> Bool {
        if sourceID.hasPrefix("com.apple.inputmethod.") { return false }
        guard let marker = sourceID.range(of: "keylayout.") else { return true }
        return usLayoutNames.contains(String(sourceID[marker.upperBound...]))
    }

    @MainActor
    static func currentLayoutData() -> CFData? {
        guard let source = TISCopyCurrentKeyboardLayoutInputSource()?.takeRetainedValue(),
              let pointer = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) else { return nil }
        return Unmanaged<CFData>.fromOpaque(pointer).takeUnretainedValue()
    }
}

public enum HotkeyEventSignal: Equatable, Sendable {
    case none
    case toggleVE
    case convertClipboard
    case undoLastWord
    case convertSelection
}

struct HotkeyRepeatGuard: Sendable {
    static let repeatWindow: TimeInterval = 1.1
    private var key: UInt16?
    private var lastDown: TimeInterval = 0

    mutating func isRepeat(_ code: UInt16, now: TimeInterval = ProcessInfo.processInfo.systemUptime) -> Bool {
        guard key == code, now - lastDown <= Self.repeatWindow else { return false }
        lastDown = now
        return true
    }

    mutating func hold(_ code: UInt16, now: TimeInterval = ProcessInfo.processInfo.systemUptime) {
        key = code
        lastDown = now
    }

    mutating func release(_ code: UInt16) {
        if key == code { key = nil }
    }
}

public struct MacHotkeyTracker: Sendable {
    private var ctrlShiftPrimed = false
    private var chordTainted = false
    private var ctrlWasDown = false
    private var shiftWasDown = false
    private var shiftPressAt: TimeInterval?
    private var lastShiftTapAt: TimeInterval?
    private var shiftTainted = false
    private var alphaShiftWasDown: Bool?
    public private(set) var holdEnglishActive = false

    public init() {}

    public mutating func reset() {
        ctrlShiftPrimed = false
        ctrlWasDown = false
        shiftWasDown = false
        shiftPressAt = nil
        lastShiftTapAt = nil
        shiftTainted = false
        holdEnglishActive = false
    }

    mutating func forgetCapsLock() {
        alphaShiftWasDown = nil
    }

    mutating func noteCapsLock(on: Bool) {
        alphaShiftWasDown = on
    }

    mutating func taintHeldChord() {
        if ctrlWasDown || shiftWasDown { chordTainted = true }
    }

    public mutating func updateHoldEnglish(
        holdKey: HoldEnglishKey,
        flags: UInt64,
        keyCode: UInt16? = nil
    ) -> Bool? {
        let next = computeHoldEnglish(holdKey: holdKey, flags: flags, keyCode: keyCode)
        if next != holdEnglishActive {
            holdEnglishActive = next
            return next
        }
        return nil
    }

    private func computeHoldEnglish(holdKey: HoldEnglishKey, flags: UInt64, keyCode: UInt16?) -> Bool {
        switch holdKey {
        case .none, .capsLock:
            return false
        case .rightShift:
            return resolveHoldModifier(
                flagOn: (flags & UInt64(CGEventFlags.maskShift.rawValue)) != 0,
                targetDeviceMask: 0x0004,
                otherDeviceMask: 0x0002,
                targetKeyCode: UInt16(kVK_RightShift),
                otherKeyCode: UInt16(kVK_Shift),
                flags: flags,
                keyCode: keyCode
            )
        case .leftShift:
            return resolveHoldModifier(
                flagOn: (flags & UInt64(CGEventFlags.maskShift.rawValue)) != 0,
                targetDeviceMask: 0x0002,
                otherDeviceMask: 0x0004,
                targetKeyCode: UInt16(kVK_Shift),
                otherKeyCode: UInt16(kVK_RightShift),
                flags: flags,
                keyCode: keyCode
            )
        case .rightAlt:
            return resolveHoldModifier(
                flagOn: (flags & UInt64(CGEventFlags.maskAlternate.rawValue)) != 0,
                targetDeviceMask: 0x0040,
                otherDeviceMask: 0x0020,
                targetKeyCode: UInt16(kVK_RightOption),
                otherKeyCode: UInt16(kVK_Option),
                flags: flags,
                keyCode: keyCode
            )
        case .rightCtrl:
            return resolveHoldModifier(
                flagOn: (flags & UInt64(CGEventFlags.maskControl.rawValue)) != 0,
                targetDeviceMask: 0x2000,
                otherDeviceMask: 0x0001,
                targetKeyCode: UInt16(kVK_RightControl),
                otherKeyCode: UInt16(kVK_Control),
                flags: flags,
                keyCode: keyCode
            )
        }
    }

    private func resolveHoldModifier(
        flagOn: Bool,
        targetDeviceMask: UInt64,
        otherDeviceMask: UInt64,
        targetKeyCode: UInt16,
        otherKeyCode: UInt16,
        flags: UInt64,
        keyCode: UInt16?
    ) -> Bool {
        guard flagOn else { return false }
        if (flags & targetDeviceMask) != 0 { return true }
        if (flags & otherDeviceMask) != 0 { return false }
        if let code = keyCode {
            if code == targetKeyCode { return true }
            if code == otherKeyCode { return false }
        }
        return holdEnglishActive
    }

    public mutating func handleFlagsChanged(
        preset: SwitchPresetKind,
        flags: UInt64,
        now: TimeInterval = ProcessInfo.processInfo.systemUptime,
        quickCapslockSwitch: Bool = false,
        keyCode: UInt16? = nil
    ) -> HotkeyEventSignal {
        let ctrl = (flags & UInt64(CGEventFlags.maskControl.rawValue)) != 0
        let shift = (flags & UInt64(CGEventFlags.maskShift.rawValue)) != 0
        let alt = (flags & UInt64(CGEventFlags.maskAlternate.rawValue)) != 0
        let cmd = (flags & UInt64(CGEventFlags.maskCommand.rawValue)) != 0
        let fn = (flags & UInt64(CGEventFlags.maskSecondaryFn.rawValue)) != 0
        let alphaShift = (flags & UInt64(CGEventFlags.maskAlphaShift.rawValue)) != 0
        if ctrl || shift {
            if alt || cmd || fn { chordTainted = true }
        }

        let capsTriggered: Bool
        if quickCapslockSwitch {
            if keyCode == nil || keyCode == UInt16(kVK_CapsLock) {
                let prev = alphaShiftWasDown ?? !alphaShift
                alphaShiftWasDown = alphaShift
                capsTriggered = (alphaShift != prev) && !ctrl && !shift && !alt && !cmd
            } else {
                alphaShiftWasDown = alphaShift
                capsTriggered = false
            }
        } else {
            alphaShiftWasDown = alphaShift
            capsTriggered = false
        }

        defer {
            ctrlWasDown = ctrl
            shiftWasDown = shift
            if !ctrl && !shift { chordTainted = false }
        }

        if capsTriggered {
            return .toggleVE
        }

        if preset == .ctrlShift {
            shiftPressAt = nil
            lastShiftTapAt = nil
            shiftTainted = false
            if alt || cmd || chordTainted {
                ctrlShiftPrimed = false
                return .none
            }
            if ctrl && shift {
                if !(ctrlWasDown && shiftWasDown) { ctrlShiftPrimed = true }
                return .none
            }
            if ctrlShiftPrimed && (ctrlWasDown || shiftWasDown) && !ctrl && !shift {
                ctrlShiftPrimed = false
                return .toggleVE
            }
            if (ctrl != ctrlWasDown || shift != shiftWasDown) && ctrlShiftPrimed && !(ctrl && shift) {
                ctrlShiftPrimed = false
                return .toggleVE
            }
            return .none
        }

        ctrlShiftPrimed = false
        guard preset == .shiftShift else {
            shiftPressAt = nil
            lastShiftTapAt = nil
            shiftTainted = false
            return .none
        }

        let otherMods = ctrl || alt || cmd
        if otherMods {
            shiftTainted = true
            shiftPressAt = nil
            lastShiftTapAt = nil
            return .none
        }

        if shift && !shiftWasDown {
            if shiftPressAt == nil {
                shiftPressAt = now
                shiftTainted = false
            }
        } else if !shift && shiftWasDown {
            let valid = !shiftTainted
                && (shiftPressAt.map { (now - $0) <= 0.35 } ?? false)
            shiftPressAt = nil
            shiftTainted = false
            if valid {
                if let prev = lastShiftTapAt, (now - prev) <= 0.40 {
                    lastShiftTapAt = nil
                    return .toggleVE
                }
                lastShiftTapAt = now
            } else {
                lastShiftTapAt = nil
            }
        }
        return .none
    }

    public mutating func handleKeyDown(
        preset: SwitchPresetKind,
        customSwitch: HotkeyComboModel,
        convertHotkey: HotkeyComboModel,
        vk: UInt32,
        flags: UInt64,
        undoHotkey: HotkeyComboModel? = nil,
        convertSelectionHotkey: HotkeyComboModel? = nil
    ) -> HotkeyEventSignal {
        ctrlShiftPrimed = false
        if flags & (CGEventFlags.maskControl.rawValue | CGEventFlags.maskShift.rawValue) != 0 {
            chordTainted = true
        }
        shiftPressAt = nil
        lastShiftTapAt = nil
        shiftTainted = true
        switch preset {
        case .altZ:
            let alt = (flags & UInt64(CGEventFlags.maskAlternate.rawValue)) != 0
            let ctrl = (flags & UInt64(CGEventFlags.maskControl.rawValue)) != 0
            let shift = (flags & UInt64(CGEventFlags.maskShift.rawValue)) != 0
            let cmd = (flags & UInt64(CGEventFlags.maskCommand.rawValue)) != 0
            if alt && !ctrl && !shift && !cmd && vk == 0x5A {
                return .toggleVE
            }
        case .ctrlSpace:
            let ctrl = (flags & UInt64(CGEventFlags.maskControl.rawValue)) != 0
            let alt = (flags & UInt64(CGEventFlags.maskAlternate.rawValue)) != 0
            let shift = (flags & UInt64(CGEventFlags.maskShift.rawValue)) != 0
            let cmd = (flags & UInt64(CGEventFlags.maskCommand.rawValue)) != 0
            if ctrl && !alt && !shift && !cmd && vk == 0x20 {
                return .toggleVE
            }
        case .custom:
            if matchesCombo(customSwitch, vk: vk, flags: flags) {
                return .toggleVE
            }
        case .ctrlShift, .shiftShift:
            break
        }
        if matchesCombo(convertHotkey, vk: vk, flags: flags) {
            return .convertClipboard
        }
        if let undo = undoHotkey, matchesCombo(undo, vk: vk, flags: flags) {
            return .undoLastWord
        }
        if let convertSel = convertSelectionHotkey, matchesCombo(convertSel, vk: vk, flags: flags) {
            return .convertSelection
        }
        return .none
    }

    private func matchesCombo(_ combo: HotkeyComboModel, vk: UInt32, flags: UInt64) -> Bool {
        guard MacKeycode.isUsableGlobalHotkey(combo) else { return false }
        let ctrl = (flags & UInt64(CGEventFlags.maskControl.rawValue)) != 0
        let shift = (flags & UInt64(CGEventFlags.maskShift.rawValue)) != 0
        let alt = (flags & UInt64(CGEventFlags.maskAlternate.rawValue)) != 0
        let cmd = (flags & UInt64(CGEventFlags.maskCommand.rawValue)) != 0
        return ctrl == combo.ctrl
            && shift == combo.shift
            && alt == combo.alt
            && cmd == combo.win_cmd
            && vk == combo.key_code
    }
}
