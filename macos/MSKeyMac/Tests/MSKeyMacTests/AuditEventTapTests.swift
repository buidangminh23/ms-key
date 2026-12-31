import AppKit
import Carbon
import XCTest
@testable import MSKeyKit

final class AuditEventTapTests: XCTestCase {
    private let control = CGEventFlags.maskControl.rawValue
    private let shift = CGEventFlags.maskShift.rawValue
    private let option = CGEventFlags.maskAlternate.rawValue
    private let command = CGEventFlags.maskCommand.rawValue
    private let caps = CGEventFlags.maskAlphaShift.rawValue
    private let proxy = CGEventTapProxy(bitPattern: 1)!

    private func key(_ code: Int, _ text: String? = nil, flags: UInt64 = 0, down: Bool = true) throws -> CGEvent {
        let event = try XCTUnwrap(CGEvent(keyboardEventSource: nil, virtualKey: CGKeyCode(code), keyDown: down))
        event.flags = CGEventFlags(rawValue: flags)
        if let text {
            var units = Array(text.utf16)
            event.keyboardSetUnicodeString(stringLength: units.count, unicodeString: &units)
        }
        return event
    }

    private func modifier(_ code: Int, flags: UInt64) throws -> CGEvent {
        let event = try key(code, flags: flags)
        event.type = .flagsChanged
        return event
    }

    private func passes(_ tap: EventTapManager, _ event: CGEvent) -> Bool {
        tap.handleEvent(proxy: proxy, type: event.type, event: event) != nil
    }

    private func focusEditor(_ tap: EventTapManager) {
        tap.frontmostPID = { 4242 }
        tap.isSecureInputEnabled = { false }
        tap.updateTypingFocus(MacTypingFocus(pid: 4242, appName: "Editor", secureField: false), targetChanged: true)
    }

    private final class ReplacementLog: @unchecked Sendable {
        var selection: CFRange?
        var queries: [pid_t] = []
        var edits: [String] = []
        var composing = false

        func record(_ event: CGEvent) {
            guard event.type == .keyDown else { return }
            let code = UInt16(event.getIntegerValueField(.keyboardEventKeycode))
            if Int(code) == kVK_Delete {
                edits.append("delete")
            } else if let value = EventTapManager.extractScalar(from: event, keyCode: code),
                      let scalar = Unicode.Scalar(value) {
                edits.append(String(scalar))
            }
        }
    }

    private func typeDoubleD(
        selection: CFRange? = CFRange(location: 1, length: 5), app: String = "Editor",
        first: Bool = true, second: Bool = false, secure: Bool = false, loseFocus: Bool = false,
        failAt: Int? = nil
    ) throws -> ReplacementLog {
        var config = MSKeyConfig()
        config.fix_browser_suggest_1 = first
        config.fix_browser_suggest_2 = second
        let tap = EventTapManager(rust: RustEngine(), config: config)
        let log = ReplacementLog()
        log.selection = selection
        tap.frontmostPID = { 4242 }
        tap.isSecureInputEnabled = { false }
        tap.updateTypingFocus(MacTypingFocus(pid: 4242, appName: app, secureField: secure), targetChanged: true)
        tap.selectionForReplacement = { [weak tap] pid in
            log.queries.append(pid)
            if loseFocus { tap?.updateTypingFocus(nil, targetChanged: true) }
            return log.selection
        }
        tap.emitUnicode = { text, code, paced, delay, _ in
            guard failAt != log.edits.count else { return 0 }
            return CGEventEmitter.postUnicodeText(text, keyCode: code, paceEachKey: paced, delayMs: delay, post: log.record)
        }
        tap.emitBackspaces = { count, delay, held, _ in
            guard failAt != log.edits.count else { return 0 }
            return CGEventEmitter.postBackspaces(count, delayMs: delay, held: held, post: log.record)
        }
        XCTAssertTrue(passes(tap, try key(kVK_ANSI_D, "d")))
        XCTAssertTrue(passes(tap, try key(kVK_ANSI_D, "d", down: false)))
        XCTAssertEqual(passes(tap, try key(kVK_ANSI_D, "d")), secure || loseFocus)
        log.composing = tap.isComposingWord
        return log
    }

    func testDoubleDReplacesSelectedCompletionBeforeDeletingThePrefix() throws {
        let selected = try typeDoubleD()
        XCTAssertEqual(selected.queries, [4242])
        XCTAssertEqual(selected.edits, ["\u{200B}", "delete", "delete", "đ"])
        XCTAssertTrue(selected.composing)
        for range in [CFRange(location: 1, length: 0), CFRange(location: 0, length: 5), nil] {
            XCTAssertEqual(try typeDoubleD(selection: range).edits, ["delete", "đ"])
        }
        let browser = try typeDoubleD(app: "Safari", first: false, second: true)
        XCTAssertEqual(browser.edits, ["\u{202F}", "delete", "delete", "đ"])
        XCTAssertTrue(browser.queries.isEmpty)
    }

    func testReplacementSkipsDisabledTerminalSecureAndStaleSelections() throws {
        for result in [try typeDoubleD(first: false), try typeDoubleD(app: "Terminal")] {
            XCTAssertTrue(result.queries.isEmpty)
            XCTAssertEqual(result.edits, ["delete", "đ"])
        }
        let secure = try typeDoubleD(secure: true)
        XCTAssertTrue(secure.queries.isEmpty)
        XCTAssertTrue(secure.edits.isEmpty)
        let stale = try typeDoubleD(loseFocus: true)
        XCTAssertTrue(stale.edits.isEmpty)
        XCTAssertFalse(stale.composing)
    }

    func testFailedMarkerOrDeleteStopsTheReplacementAndClearsTheWord() throws {
        let sequence = ["\u{200B}", "delete", "delete"]
        for step in sequence.indices {
            let result = try typeDoubleD(failAt: step)
            XCTAssertEqual(result.edits, Array(sequence.prefix(step)))
            XCTAssertFalse(result.composing)
        }
        XCTAssertTrue(try typeDoubleD(selection: nil, failAt: 0).edits.isEmpty)
    }

    func testOnlySingleVietnameseEditsNeedSelectionData() {
        func matches(_ text: String, deleting: Int = 1) -> Bool {
            KeyActionResult(replace: true, backspaces: deleting, text: text).replacesOneVietnameseLetter
        }
        for letter in ["đ", "Đ", "ờ", "ứ", "Á", "Ỵ"] { XCTAssertTrue(matches(letter)) }
        for other in ["d", "dd", "đi", "🙂", ""] { XCTAssertFalse(matches(other)) }
        XCTAssertFalse(matches("đ", deleting: 2))
        XCTAssertFalse(matches("đ", deleting: 0))
    }

    private func layoutData(_ id: String) throws -> CFData {
        let filter = [kTISPropertyInputSourceID as String: id] as CFDictionary
        let list = try XCTUnwrap(TISCreateInputSourceList(filter, true)?.takeRetainedValue() as? [TISInputSource])
        let source = try XCTUnwrap(list.first)
        let pointer = try XCTUnwrap(TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData))
        return Unmanaged<CFData>.fromOpaque(pointer).takeUnretainedValue()
    }

    func testLayoutIdentifiersMatchExactly() {
        for name in ["US", "ABC", "ABC-India", "British", "British-PC", "Australian", "Canadian", "USExtended", "USInternational-PC"] {
            XCTAssertTrue(MacAppDetector.isUSLayout(sourceID: "com.apple.keylayout.\(name)"), name)
        }
        for name in ["ABC-AZERTY", "ABC-QWERTZ", "CanadianFrench-PC", "Canadian-CSA", "French", "Dvorak"] {
            XCTAssertFalse(MacAppDetector.isUSLayout(sourceID: "com.apple.keylayout.\(name)"), name)
        }
        XCTAssertFalse(MacAppDetector.isUSLayout(sourceID: "com.apple.inputmethod.SCIM.ITABC"))
        XCTAssertTrue(MacAppDetector.isUSLayout(sourceID: "org.example.custom"))
    }

    func testPortableKeyCodesNeverCollide() {
        let expected: [Int: UInt32] = [
            kVK_LeftArrow: 0x25, kVK_UpArrow: 0x26, kVK_RightArrow: 0x27, kVK_DownArrow: 0x28,
            kVK_PageUp: 0x21, kVK_PageDown: 0x22, kVK_End: 0x23, kVK_Home: 0x24,
            kVK_ANSI_Keypad0: 0x60, kVK_ANSI_Keypad4: 0x64, kVK_ANSI_Keypad9: 0x69,
            kVK_ANSI_KeypadMultiply: 0x6A, kVK_ANSI_KeypadDivide: 0x6F, kVK_ANSI_KeypadEnter: 0x0D,
            kVK_F12: 0x7B, kVK_F13: 0x7C, kVK_F20: 0x83,
        ]
        for (code, vk) in expected {
            XCTAssertEqual(MacKeycode.toPortableVK(UInt16(code)), vk, "\(code)")
            XCTAssertTrue(MacKeycode.isMappedKey(UInt16(code)))
        }
        XCTAssertFalse(MacKeycode.isMappedKey(UInt16(kVK_Help)))
        XCTAssertEqual(MacKeycode.toPortableVK(UInt16(kVK_Help)), 0x1_0000 | UInt32(kVK_Help))
        var seen: [UInt32: Int] = [:]
        for code in 0..<128 where code != kVK_ANSI_KeypadEnter {
            let vk = MacKeycode.toPortableVK(UInt16(code))
            XCTAssertNil(seen[vk], "\(code) and \(seen[vk] ?? -1) share \(vk)")
            seen[vk] = code
        }
    }

    func testHotkeysWithoutACommandModifierAreRefused() {
        func combo(ctrl: Bool = false, alt: Bool = false, shift: Bool = false, cmd: Bool = false, _ vk: UInt32) -> HotkeyComboModel {
            HotkeyComboModel(ctrl: ctrl, alt: alt, shift: shift, win_cmd: cmd, key_code: vk)
        }
        XCTAssertFalse(MacKeycode.isUsableGlobalHotkey(combo(0x41)))
        XCTAssertFalse(MacKeycode.isUsableGlobalHotkey(combo(shift: true, 0x41)))
        for vk in UInt32(0x70)...0x87 {
            XCTAssertTrue(MacKeycode.isUsableGlobalHotkey(combo(vk)), "\(vk)")
        }
        XCTAssertFalse(MacKeycode.isUsableGlobalHotkey(combo(0x6F)))
        XCTAssertFalse(MacKeycode.isUsableGlobalHotkey(combo(0x88)))
        XCTAssertFalse(MacKeycode.isUsableGlobalHotkey(combo(ctrl: true, 0)))
        XCTAssertTrue(MacKeycode.isUsableGlobalHotkey(combo(0x70)))
        XCTAssertTrue(MacKeycode.isUsableGlobalHotkey(combo(shift: true, 0x7B)))
        XCTAssertTrue(MacKeycode.isUsableGlobalHotkey(combo(ctrl: true, 0x41)))
        XCTAssertTrue(MacKeycode.isUsableGlobalHotkey(combo(alt: true, 0x41)))
        XCTAssertTrue(MacKeycode.isUsableGlobalHotkey(combo(cmd: true, 0x41)))

        var tracker = MacHotkeyTracker()
        XCTAssertEqual(
            tracker.handleKeyDown(preset: .custom, customSwitch: combo(0x41), convertHotkey: HotkeyComboModel(), vk: 0x41, flags: 0),
            .none
        )
        XCTAssertEqual(
            tracker.handleKeyDown(preset: .custom, customSwitch: combo(0x70), convertHotkey: HotkeyComboModel(), vk: 0x70, flags: 0),
            .toggleVE
        )
    }

    func testACombinationAssignedTwiceRunsInTheSharedOrder() {
        let shared = HotkeyComboModel(ctrl: true, alt: false, shift: true, key_code: 0x75)
        let other = HotkeyComboModel(ctrl: true, alt: true, shift: false, key_code: 0x51)
        let flags = control | shift
        func press(switchTo: HotkeyComboModel, convert: HotkeyComboModel, undo: HotkeyComboModel, selection: HotkeyComboModel) -> HotkeyEventSignal {
            var tracker = MacHotkeyTracker()
            return tracker.handleKeyDown(
                preset: .custom, customSwitch: switchTo, convertHotkey: convert, vk: 0x75, flags: flags,
                undoHotkey: undo, convertSelectionHotkey: selection
            )
        }
        XCTAssertEqual(press(switchTo: shared, convert: shared, undo: shared, selection: shared), .toggleVE)
        XCTAssertEqual(press(switchTo: other, convert: shared, undo: shared, selection: shared), .convertClipboard)
        XCTAssertEqual(press(switchTo: other, convert: other, undo: shared, selection: shared), .undoLastWord)
        XCTAssertEqual(press(switchTo: other, convert: other, undo: other, selection: shared), .convertSelection)
        XCTAssertEqual(press(switchTo: other, convert: other, undo: other, selection: other), .none)

        for (preset, vk, held) in [(SwitchPresetKind.altZ, UInt32(0x5A), option), (.ctrlSpace, 0x20, control)] {
            var tracker = MacHotkeyTracker()
            let combo = HotkeyComboModel(ctrl: held == control, alt: held == option, shift: false, key_code: vk)
            XCTAssertEqual(
                tracker.handleKeyDown(preset: preset, customSwitch: other, convertHotkey: combo, vk: vk, flags: held),
                .toggleVE
            )
        }
    }

    func testAnUnsetHotkeyNeverMatches() {
        let unset = HotkeyComboModel(ctrl: true, alt: false, shift: false, key_code: 0)
        var tracker = MacHotkeyTracker()
        XCTAssertEqual(
            tracker.handleKeyDown(
                preset: .custom, customSwitch: unset, convertHotkey: unset, vk: 0, flags: control,
                undoHotkey: unset, convertSelectionHotkey: unset
            ),
            .none
        )
        XCTAssertEqual(unset.displayText, "Chưa đặt")
    }

    func testAltZIgnoresShift() {
        var tracker = MacHotkeyTracker()
        func press(_ flags: UInt64) -> HotkeyEventSignal {
            tracker.handleKeyDown(preset: .altZ, customSwitch: HotkeyComboModel(), convertHotkey: HotkeyComboModel(), vk: 0x5A, flags: flags)
        }
        XCTAssertEqual(press(option | shift), .none)
        XCTAssertEqual(press(option), .toggleVE)
    }

    func testCtrlShiftChordUsedForAShortcutDoesNotToggle() {
        var tracker = MacHotkeyTracker()
        func change(_ flags: UInt64) -> HotkeyEventSignal { tracker.handleFlagsChanged(preset: .ctrlShift, flags: flags) }
        func press(_ flags: UInt64) {
            _ = tracker.handleKeyDown(preset: .ctrlShift, customSwitch: HotkeyComboModel(), convertHotkey: HotkeyComboModel(), vk: 0x54, flags: flags)
        }

        XCTAssertEqual([control, control | shift, control | shift | option, control | shift, control, 0].map(change), Array(repeating: .none, count: 6))
        XCTAssertEqual([control, control | shift, control].map(change), [.none, .none, .toggleVE])
        XCTAssertEqual(change(0), .none)

        _ = change(control | shift)
        press(control | shift)
        XCTAssertEqual([control, control | shift, control, 0].map(change), Array(repeating: .none, count: 4))
        XCTAssertEqual([control | shift, 0].map(change), [.none, .toggleVE])

        _ = change(control | shift)
        tracker.taintHeldChord()
        tracker.reset()
        XCTAssertEqual([control | shift | caps, control, 0].map(change), Array(repeating: .none, count: 3))

        press(0)
        XCTAssertEqual([control | shift, shift].map(change), [.none, .toggleVE])
    }

    func testCapsLockReleaseEchoDoesNotToggleAgainEvenAfterAReset() {
        var tracker = MacHotkeyTracker()
        func tap(_ flags: UInt64) -> HotkeyEventSignal {
            tracker.handleFlagsChanged(preset: .altZ, flags: flags, quickCapslockSwitch: true, keyCode: UInt16(kVK_CapsLock))
        }
        XCTAssertEqual(tap(caps), .toggleVE)
        tracker.noteCapsLock(on: false)
        tracker.reset()
        XCTAssertEqual(tap(0), .none)
        XCTAssertEqual(tap(caps), .toggleVE)
    }

    func testQuickCapsSwitchReleasesCapsLockThroughTheInjectedSetter() throws {
        final class Calls: @unchecked Sendable {
            let lock = NSLock()
            var states: [Bool] = []
        }
        var config = MSKeyConfig()
        config.quickCapslockSwitch = true
        let engine = RustEngine()
        let tap = EventTapManager(rust: engine, config: config)
        let calls = Calls()
        let released = expectation(description: "caps lock released")
        tap.setSystemCapsLock = { state in
            calls.lock.lock()
            calls.states.append(state)
            calls.lock.unlock()
            released.fulfill()
            return true
        }
        let before = engine.isEnabled()
        XCTAssertTrue(passes(tap, try modifier(kVK_CapsLock, flags: caps)))
        XCTAssertTrue(passes(tap, try modifier(kVK_CapsLock, flags: 0)))
        wait(for: [released], timeout: 2)
        XCTAssertEqual(calls.states, [false])
        XCTAssertEqual(engine.isEnabled(), !before)

        config.holdEnglishKey = .capsLock
        tap.updateConfig(config)
        let releasedAgain = expectation(description: "caps lock released with a synced hold key")
        tap.setSystemCapsLock = { on in
            XCTAssertFalse(on)
            releasedAgain.fulfill()
            return true
        }
        let enabled = engine.isEnabled()
        XCTAssertTrue(passes(tap, try modifier(kVK_CapsLock, flags: caps)))
        wait(for: [releasedAgain], timeout: 2)
        XCTAssertEqual(engine.isEnabled(), !enabled)
    }

    func testCapsLockNeverHoldsEnglish() {
        var tracker = MacHotkeyTracker()
        for flags in [caps, 0, caps] {
            XCTAssertNil(tracker.updateHoldEnglish(holdKey: .capsLock, flags: flags, keyCode: UInt16(kVK_CapsLock)))
            XCTAssertFalse(tracker.holdEnglishActive)
        }
        XCTAssertEqual(tracker.updateHoldEnglish(holdKey: .rightShift, flags: shift | 0x0004, keyCode: UInt16(kVK_RightShift)), true)
    }

    func testClipboardMacroDoesNotWaitForABusyMainThread() {
        let queue = DispatchQueue(label: "mskey.test.clipboard")
        XCTAssertEqual(EventTapManager.clipboardTextForMacro(on: queue) { "đã chép" }, "đã chép")
        XCTAssertEqual(EventTapManager.clipboardTextForMacro(on: queue) { nil }, "")
        let gate = DispatchSemaphore(value: 0)
        queue.async { gate.wait() }
        XCTAssertEqual(EventTapManager.clipboardTextForMacro(on: queue) { "đã chép" }, "")
        gate.signal()
        queue.sync {}
    }

    func testOnlyCommandCOrXCountsAsTheUsersOwnCopy() {
        func copies(_ code: Int, _ flags: UInt64, _ text: String?) -> Bool {
            EventTapManager.isCopyOrCut(keyCode: UInt16(code), flags: flags, scalar: text?.unicodeScalars.first?.value)
        }
        XCTAssertTrue(copies(kVK_ANSI_C, command, "c"))
        XCTAssertTrue(copies(kVK_ANSI_X, command | shift, "X"))
        XCTAssertTrue(copies(kVK_ANSI_I, command, "c"))
        XCTAssertTrue(copies(kVK_ANSI_C, command, "с"))
        XCTAssertTrue(copies(kVK_ANSI_C, command, nil))
        XCTAssertFalse(copies(kVK_ANSI_C, command, "j"))
        XCTAssertFalse(copies(kVK_ANSI_V, command, "v"))
        XCTAssertFalse(copies(kVK_ANSI_C, control, nil))
        XCTAssertFalse(copies(kVK_ANSI_C, option, "ç"))
    }

    func testSuspendedCapturePassesHotkeysThrough() throws {
        var config = MSKeyConfig()
        config.switch_preset = .ctrlSpace
        let engine = RustEngine()
        let tap = EventTapManager(rust: engine, config: config)
        let enabled = engine.isEnabled()
        tap.setCaptureSuspended(true)
        XCTAssertTrue(passes(tap, try key(kVK_Space, " ", flags: control)))
        XCTAssertTrue(passes(tap, try key(kVK_Space, " ", flags: control, down: false)))
        XCTAssertEqual(engine.isEnabled(), enabled)
        tap.setCaptureSuspended(false)
        XCTAssertFalse(passes(tap, try key(kVK_Space, " ", flags: control)))
        XCTAssertEqual(engine.isEnabled(), !enabled)
    }

    func testTogglingWhileHoldingTheEnglishKeyKeepsTemporaryEnglish() throws {
        var config = MSKeyConfig()
        config.vietnamese_enabled = false
        config.switch_preset = .ctrlSpace
        config.holdEnglishKey = .rightShift
        let engine = RustEngine()
        let tap = EventTapManager(rust: engine, config: config)
        tap.updateConfig(config)
        config.switch_preset = .custom
        config.custom_switch_hotkey = HotkeyComboModel(ctrl: true, alt: false, shift: true, win_cmd: false, key_code: 0x20)
        tap.updateConfig(config)
        XCTAssertTrue(passes(tap, try modifier(kVK_RightShift, flags: shift | 0x0004)))
        XCTAssertFalse(passes(tap, try key(kVK_Space, " ", flags: shift | control | 0x0004)))
        XCTAssertTrue(engine.isEnabled())
        for scalar in "as".unicodeScalars {
            XCTAssertEqual(engine.processKey(scalar: scalar.value), .passThrough)
        }
    }

    func testBackspacingTheWholeWordEndsComposition() throws {
        var config = MSKeyConfig()
        config.reeditSurroundingWord = false
        let tap = EventTapManager(rust: RustEngine(), config: config)
        tap.updateConfig(config)
        focusEditor(tap)
        XCTAssertTrue(passes(tap, try key(kVK_ANSI_X, "x")))
        let composing = tap.isComposingWord
        XCTAssertTrue(passes(tap, try key(kVK_Delete, "\u{7F}")))
        let afterDelete = tap.isComposingWord
        XCTAssertTrue(composing)
        XCTAssertFalse(afterDelete)
    }

    @MainActor
    func testHeldRightControlTypesPlainEnglishLetters() throws {
        var config = MSKeyConfig()
        config.holdEnglishKey = .rightCtrl
        let tap = EventTapManager(rust: RustEngine(), config: config)
        tap.updateConfig(config)
        tap.updateKeyboardLayout(isUS: true, layout: try layoutData("com.apple.keylayout.US"))
        focusEditor(tap)
        let held = control | 0x2000
        XCTAssertTrue(passes(tap, try modifier(kVK_RightControl, flags: held)))
        let down = try key(kVK_ANSI_H, "\u{8}", flags: held)
        let up = try key(kVK_ANSI_H, "\u{8}", flags: held, down: false)
        XCTAssertTrue(passes(tap, down))
        XCTAssertTrue(passes(tap, up))
        let both = try key(kVK_ANSI_H, "\u{8}", flags: held | 0x0001)
        XCTAssertTrue(passes(tap, both))
        XCTAssertFalse(down.flags.contains(.maskControl))
        XCTAssertFalse(up.flags.contains(.maskControl))
        XCTAssertNotEqual(EventTapManager.extractScalar(from: down, keyCode: UInt16(kVK_ANSI_H)), nil)
        XCTAssertTrue(both.flags.contains(.maskControl))
    }

    func testHoldModifierIsStrippedOnlyWhenItIsTheOnlyShortcutModifier() {
        func strip(_ key: HoldEnglishKey, _ flags: UInt64) -> UInt64? { MacKeycode.holdStrippedFlags(holdKey: key, flags: flags) }
        XCTAssertEqual(strip(.rightCtrl, control | 0x2000), 0)
        XCTAssertEqual(strip(.rightCtrl, control | 0x2000 | shift | 0x0002), shift | 0x0002)
        XCTAssertEqual(strip(.rightAlt, option | 0x0040), 0)
        XCTAssertNil(strip(.rightCtrl, control | 0x2000 | 0x0001))
        XCTAssertNil(strip(.rightAlt, option | 0x0040 | 0x0020))
        XCTAssertNil(strip(.rightCtrl, control | 0x2000 | command))
        XCTAssertNil(strip(.rightAlt, option | 0x0040 | control))
        XCTAssertNil(strip(.rightCtrl, 0))
        XCTAssertNil(strip(.rightShift, shift | 0x0004))
    }

    @MainActor
    func testCharactersFollowTheLayoutWithShiftAndCapsOnly() throws {
        let layout = try layoutData("com.apple.keylayout.US")
        func text(_ code: Int, _ flags: UInt64) -> String? {
            MacKeycode.characters(for: UInt16(code), flags: flags, layout: layout, keyboardType: UInt32(LMGetKbdType()))
        }
        XCTAssertEqual(text(kVK_ANSI_H, 0), "h")
        XCTAssertEqual(text(kVK_ANSI_H, shift), "H")
        XCTAssertEqual(text(kVK_ANSI_H, caps), "H")
        XCTAssertEqual(text(kVK_ANSI_1, shift), "!")
        XCTAssertEqual(text(kVK_ANSI_1, caps), "1")
    }

    @MainActor
    func testHoldModifierIsStrippedOnlyFromKeysThatTypeText() throws {
        let layout = try layoutData("com.apple.keylayout.US")
        let holds: [(HoldEnglishKey, UInt64)] = [(.rightCtrl, control | 0x2000), (.rightAlt, option | 0x0040)]
        for (hold, held) in holds {
            func strip(_ code: Int, _ extra: UInt64 = 0) -> (flags: UInt64, text: String)? {
                MacKeycode.holdStrippedKey(
                    holdKey: hold, keyCode: UInt16(code), flags: held | extra, layout: layout, keyboardType: UInt32(LMGetKbdType())
                )
            }
            for code in [
                kVK_LeftArrow, kVK_RightArrow, kVK_UpArrow, kVK_DownArrow, kVK_Delete, kVK_ForwardDelete, kVK_Tab,
                kVK_Return, kVK_ANSI_KeypadEnter, kVK_Home, kVK_End, kVK_PageUp, kVK_PageDown, kVK_Escape, kVK_F5,
            ] {
                XCTAssertNil(strip(code), "\(hold) \(code)")
            }
            XCTAssertEqual(strip(kVK_ANSI_H)?.text, "h")
            XCTAssertEqual(strip(kVK_ANSI_H)?.flags, 0)
            XCTAssertEqual(strip(kVK_ANSI_H, shift)?.text, "H")
            XCTAssertEqual(strip(kVK_ANSI_H, shift)?.flags, shift)
            XCTAssertEqual(strip(kVK_Space)?.text, " ")
            XCTAssertNil(strip(kVK_ANSI_H, command))
        }
    }

    func testFunctionKeyCharactersAreNotTypedText() throws {
        for text in ["\u{10}", "\u{1B}", "\u{7F}", "\u{F708}"] {
            XCTAssertNil(EventTapManager.extractScalar(from: try key(kVK_F5, text), keyCode: UInt16(kVK_F5)))
        }
        for text in ["a", " ", "ế", "\u{E000}"] {
            XCTAssertEqual(EventTapManager.extractScalar(from: try key(kVK_ANSI_A, text), keyCode: 0), text.unicodeScalars.first?.value)
        }
        XCTAssertEqual(EventTapManager.extractScalar(from: try key(kVK_Return, "\r"), keyCode: UInt16(kVK_Return)), 10)
        XCTAssertEqual(EventTapManager.extractScalar(from: try key(kVK_Tab, "\t"), keyCode: UInt16(kVK_Tab)), 9)
    }

    func testTrailingKeyKeepsShiftAndCapsLockOnly() {
        XCTAssertEqual(MacKeycode.trailingKeyFlags([.maskShift, .maskNumericPad]), .maskShift)
        XCTAssertEqual(MacKeycode.trailingKeyFlags([.maskShift, .maskAlphaShift, .maskSecondaryFn]), [.maskShift, .maskAlphaShift])
        XCTAssertEqual(MacKeycode.trailingKeyFlags([]), [])
    }

    func testTotalDelayInsideTheCallbackIsBounded() {
        XCTAssertEqual(CGEventEmitter.stepDelay(2, steps: 10), 2)
        XCTAssertEqual(CGEventEmitter.stepDelay(25, steps: 100), 2)
        XCTAssertEqual(CGEventEmitter.stepDelay(25, steps: 500), 0)
        XCTAssertEqual(CGEventEmitter.stepDelay(25, steps: 0), 25)
        for steps in 1...600 {
            XCTAssertLessThanOrEqual(CGEventEmitter.stepDelay(25, steps: steps) * steps, CGEventEmitter.maxCallbackDelayMs)
        }
    }

    func testSavedClipboardIsReusedOnlyWhileUnchanged() {
        let pending = PendingClipboard(saved: [[("public.utf8-plain-text", Data("link".utf8))]], injectedCount: 7)
        XCTAssertEqual(PendingClipboard.reusable(pending, changeCount: 7)?.first?.first?.1, Data("link".utf8))
        XCTAssertNil(PendingClipboard.reusable(pending, changeCount: 8))
        XCTAssertNil(PendingClipboard.reusable(nil, changeCount: 7))
    }

    func testLateCopyIsUndoneUnlessTheUserActedMeanwhile() {
        func needs(_ now: Int, _ action: TimeInterval) -> Bool {
            EventTapManager.lateCopyNeedsRestore(countBefore: 3, countNow: now, copyPostedAt: 10, lastUserCopy: action)
        }
        XCTAssertTrue(needs(4, 9))
        XCTAssertFalse(needs(3, 9))
        XCTAssertFalse(needs(4, 11))
    }

    func testAnObservedCopyIsUndoneOnlyWhileItIsStillOnTheClipboard() {
        func needs(_ now: Int) -> Bool {
            EventTapManager.lateCopyNeedsRestore(
                countBefore: 3, countNow: now, countObserved: 4, copyPostedAt: 10, lastUserCopy: 9
            )
        }
        XCTAssertTrue(needs(4))
        XCTAssertFalse(needs(5))
    }

    func testCopyPollingStopsOnceTheUserIssuesACommand() {
        func outcome(_ now: Int, _ action: TimeInterval) -> EventTapManager.CopyPollOutcome {
            EventTapManager.copyPollOutcome(countBefore: 3, countNow: now, copyPostedAt: 10, lastUserCommand: action)
        }
        XCTAssertEqual(outcome(3, 9), .waiting)
        XCTAssertEqual(outcome(4, 9), .captured)
        XCTAssertEqual(outcome(3, 11), .abandoned)
        XCTAssertEqual(outcome(4, 11), .abandoned)
    }

    func testBusyQueueTimesOutWithoutClaimingTheWork() {
        final class Flag: @unchecked Sendable { var claimed: Bool? }
        let queue = DispatchQueue(label: "mskey.test.busy")
        XCTAssertEqual(MainWork.run(waitMs: 1000, on: queue) { $0.claim() ? 5 : nil }, 5)

        let gate = DispatchSemaphore(value: 0)
        queue.async { gate.wait() }
        let flag = Flag()
        let late: Int? = MainWork.run(waitMs: 20, on: queue) { ticket in
            flag.claimed = ticket.claim()
            return 1
        }
        XCTAssertNil(late)
        gate.signal()
        queue.sync {}
        XCTAssertEqual(flag.claimed, false)
    }
}
