import AppKit
import ApplicationServices
import Carbon
import Foundation
import XCTest
@testable import MSKeyKit

final class MSKeyMacTests: XCTestCase {
    @MainActor
    func testVietnameseSentenceInTextView() throws {
        _ = NSApplication.shared
        let frame = NSRect(x: 0, y: 0, width: 480, height: 100)
        let window = NSWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: true)
        let editor = NSTextView(frame: frame)
        editor.isAutomaticSpellingCorrectionEnabled = false
        editor.isAutomaticTextCompletionEnabled = false
        window.contentView = editor
        XCTAssertTrue(window.makeFirstResponder(editor))
        XCTAssertFalse(window.isVisible)

        func typeKey(_ keyCode: CGKeyCode, _ string: String) throws {
            let event = try XCTUnwrap(CGEvent(keyboardEventSource: nil, virtualKey: keyCode, keyDown: true))
            event.flags = []
            var units = Array(string.utf16)
            event.keyboardSetUnicodeString(stringLength: units.count, unicodeString: &units)
            editor.interpretKeyEvents([try XCTUnwrap(NSEvent(cgEvent: event))])
        }

        let keyCodes = Dictionary(uniqueKeysWithValues: (UInt16(0)...UInt16(50)).compactMap { code -> (UInt32, UInt16)? in
            let vk = MacKeycode.toPortableVK(code)
            return (65...90).contains(vk) ? (vk + 32, code) : nil
        })
        let expected = "bị nuốt nhiều chữ khi gõ chế độ tiếng việt ý "
        for keys in [
            "bij nuoots nhieeuf chuwx khi gox chees ddooj tieengs vieetj ys ",
            "bij nuoost nhieefu chuwx khi gox chees ddooj tieesng vieejt ys ",
        ] {
            let engine = RustEngine()
            editor.string = ""
            for scalar in keys.unicodeScalars {
                let action = engine.processKey(scalar: scalar.value)
                if action.replace {
                    for _ in 0..<action.backspaces { try typeKey(CGKeyCode(kVK_Delete), "\u{7F}") }
                    CGEventEmitter.postUnicodeText(action.text, paceEachKey: false, delayMs: 0) { event in
                        if event.type == .keyDown, let key = NSEvent(cgEvent: event) {
                            editor.interpretKeyEvents([key])
                        }
                    }
                } else {
                    let keyCode = scalar == " " ? UInt16(kVK_Space) : try XCTUnwrap(keyCodes[scalar.value])
                    try typeKey(keyCode, String(scalar))
                }
            }
            XCTAssertEqual(editor.string, expected, keys)
        }
        XCTAssertFalse(window.isVisible)
    }

    func testReplacementSourceKeepsLocalKeyboardInputEnabled() throws {
        let source = try XCTUnwrap(CGEventEmitter.makeEventSource())
        XCTAssertEqual(source.localEventsSuppressionInterval, 0)
        for state: CGEventSuppressionState in [.eventSuppressionStateSuppressionInterval, .eventSuppressionStateRemoteMouseDrag] {
            XCTAssertTrue(source.getLocalEventsFilterDuringSuppressionState(state).contains(.permitLocalKeyboardEvents))
        }
    }

    func testUnicodeReplacementDeliversEveryScalarAsAKeyPair() {
        let text = "tiếng Việt là 📝e\u{301}"
        for paced in [false, true] {
            var scalars: [UInt32] = []
            var eventTypes: [CGEventType] = []
            CGEventEmitter.postUnicodeText(text, paceEachKey: paced, delayMs: 0) { event in
                XCTAssertEqual(event.getIntegerValueField(.eventSourceUserData), mskeyEventTag)
                eventTypes.append(event.type)
                if let scalar = EventTapManager.extractScalar(from: event, keyCode: 0) {
                    scalars.append(scalar)
                }
            }
            XCTAssertEqual(scalars, text.unicodeScalars.flatMap { [$0.value, $0.value] })
            XCTAssertEqual(eventTypes, text.unicodeScalars.flatMap { _ in [CGEventType.keyDown, .keyUp] })
        }
    }

    func testUnicodeAvoidsHeldKeysAndTheTriggerUntilRelease() {
        var keys = MacHeldKeys()
        let a = CGKeyCode(kVK_ANSI_A)
        let b = CGKeyCode(kVK_ANSI_B)
        let f = CGKeyCode(kVK_ANSI_F)
        XCTAssertEqual(keys.unicodeKey(avoiding: f), a)
        XCTAssertNotEqual(keys.unicodeKey(avoiding: a), a)
        keys.set(a, down: true)
        keys.set(b, down: true)
        let outputKey = keys.unicodeKey(avoiding: f)
        XCTAssertFalse([a, b, f].contains(outputKey))
        var received: [UInt32] = []
        let count = CGEventEmitter.postUnicodeText("ày", keyCode: outputKey, paceEachKey: false, delayMs: 0) { event in
            XCTAssertEqual(event.getIntegerValueField(.keyboardEventKeycode), Int64(outputKey))
            if event.type == .keyDown, let scalar = EventTapManager.extractScalar(from: event, keyCode: outputKey) {
                received.append(scalar)
            }
        }
        XCTAssertEqual(count, 2)
        XCTAssertEqual(received, "ày".unicodeScalars.map(\.value))
        keys.set(b, down: false)
        XCTAssertNotEqual(keys.unicodeKey(avoiding: f), a)
        keys.set(a, down: false)
        XCTAssertEqual(keys.unicodeKey(avoiding: f), a)
    }

    func testHeldBackspaceIsReleasedOnceBeforeReplacement() {
        var keys = MacHeldKeys()
        let delete = CGKeyCode(kVK_Delete)
        for held in [false, true, false] {
            keys.set(delete, down: held)
            var types: [CGEventType] = []
            let count = CGEventEmitter.postBackspaces(2, delayMs: 0, held: keys.contains(delete)) { event in
                XCTAssertEqual(event.getIntegerValueField(.keyboardEventKeycode), Int64(delete))
                XCTAssertEqual(event.getIntegerValueField(.eventSourceUserData), mskeyEventTag)
                XCTAssertEqual(event.getIntegerValueField(.keyboardEventAutorepeat), 0)
                types.append(event.type)
            }
            XCTAssertEqual(count, 2)
            let pairs: [CGEventType] = [.keyDown, .keyUp, .keyDown, .keyUp]
            XCTAssertEqual(types, held ? [.keyUp] + pairs : pairs)
        }
    }

    func testMultiCharacterInputPassesThroughWithoutStartingAWord() throws {
        let event = try XCTUnwrap(CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: true))
        for text in ["as", "được", "e\u{301}", "📝x", "nhiều chữ"] {
            var units = Array(text.utf16)
            event.keyboardSetUnicodeString(stringLength: units.count, unicodeString: &units)
            XCTAssertNil(EventTapManager.extractScalar(from: event, keyCode: 0), text)
        }
    }

    private func typeTelex(_ engine: RustEngine, _ input: String) -> String {
        var out = ""
        for scalar in input.unicodeScalars {
            let res = engine.processKey(scalar: scalar.value)
            if res.replace {
                for _ in 0..<res.backspaces where !out.isEmpty {
                    out.removeLast()
                }
                out.append(res.text)
            } else {
                out.append(Character(scalar))
            }
        }
        return out
    }

    func testRustBridgeTypingWrongWordRestoreAndEscape() {
        let engine = RustEngine()
        engine.syncClockOffset()
        XCTAssertTrue(engine.isEnabled())
        XCTAssertTrue(engine.isActiveDelimiter(scalar: 0x20))
        XCTAssertFalse(engine.isActiveDelimiter(scalar: 0x61))

        XCTAssertEqual(typeTelex(engine, "tieengs Vieejt "), "tiếng Việt ")
        XCTAssertEqual(typeTelex(engine, "window "), "window ")

        let _ = typeTelex(engine, "vieejt")
        let esc = engine.processEscape()
        XCTAssertTrue(esc.replace)
        XCTAssertEqual(esc.text, "vieejt")
    }

    func testSpaceKeepsCommittedVietnameseWord() {
        for (keys, expected) in [
            ("chayj", "chạy"), ("chajy", "chạy"), ("Chayj", "Chạy"),
            ("hoong", "hông"), ("khoong", "không")
        ] {
            let engine = RustEngine()
            XCTAssertEqual(typeTelex(engine, keys), expected, keys)
            XCTAssertEqual(engine.processKey(scalar: 0x20), .passThrough, keys)
        }
    }

    func testConfigJSONRoundTripBackwardCompatAndCharsetConvert() {
        var cfg = MSKeyConfig()
        cfg.input_method = .vni
        cfg.charset = .tcvn3
        cfg.theme = .dark
        cfg.quick_telex = true
        cfg.show_switch_osd = false
        cfg.send_delay_ms = 5
        cfg.macros = [MacroItem(shortcut: "vn", expansion: "Việt Nam\n2026", enabled: true)]

        let data = try? JSONEncoder().encode(cfg)
        XCTAssertNotNil(data)
        let json = data.flatMap { String(data: $0, encoding: .utf8) } ?? "{}"

        let engine = RustEngine(configJSON: json)

        let round = engine.getConfigJSON()
        let decoded = round.data(using: .utf8).flatMap { try? JSONDecoder().decode(MSKeyConfig.self, from: $0) }
        XCTAssertEqual(decoded?.input_method, .vni)
        XCTAssertEqual(decoded?.theme, .dark)
        XCTAssertEqual(decoded?.quick_telex, true)
        XCTAssertEqual(decoded?.send_delay_ms, 5)
        XCTAssertEqual(decoded?.macros.first?.expansion, "Việt Nam\n2026")

        let legacyJSON = "{\"vietnamese_enabled\":false,\"custom_keymap\":{\"acute\":\"s\"}}"
        let legacyDecoded = legacyJSON.data(using: .utf8).flatMap { try? JSONDecoder().decode(MSKeyConfig.self, from: $0) }
        XCTAssertEqual(legacyDecoded?.vietnamese_enabled, false)
        XCTAssertEqual(legacyDecoded?.show_switch_osd, false)
        XCTAssertEqual(legacyDecoded?.showCaretOsd, false)
        XCTAssertEqual(legacyDecoded?.send_delay_ms, 2)
        XCTAssertEqual(legacyDecoded?.auto_start, true)
        XCTAssertEqual(legacyDecoded?.show_on_startup, false)
        XCTAssertEqual(legacyDecoded?.custom_keymap.quick_u_horn, "w")

        let removedKey = "app_rules"
        let oldRulesJSON = "{\"vietnamese_enabled\":false,\"\(removedKey)\":[{\"process_name\":\"Terminal\",\"title_pattern\":\"\",\"behavior\":\"ForceEnglish\"}]}"
        let oldRules = oldRulesJSON.data(using: .utf8).flatMap { try? JSONDecoder().decode(MSKeyConfig.self, from: $0) }
        XCTAssertNotNil(oldRules)
        XCTAssertEqual(oldRules?.vietnamese_enabled, false)
        let oldRulesReencoded = oldRules.flatMap { try? JSONEncoder().encode($0) }.flatMap { String(data: $0, encoding: .utf8) } ?? ""
        XCTAssertFalse(oldRulesReencoded.contains(removedKey))

        let oldOsdJSON = "{\"show_switch_osd\":true,\"show_caret_osd\":true}"
        let oldOsd = oldOsdJSON.data(using: .utf8).flatMap { try? JSONDecoder().decode(MSKeyConfig.self, from: $0) }
        XCTAssertEqual(oldOsd?.show_switch_osd, false)
        XCTAssertEqual(oldOsd?.showCaretOsd, false)
        XCTAssertEqual(oldOsd?.configVersion, 1)
        let chosenOsdJSON = "{\"show_switch_osd\":true,\"show_caret_osd\":true,\"config_version\":1}"
        let chosenOsd = chosenOsdJSON.data(using: .utf8).flatMap { try? JSONDecoder().decode(MSKeyConfig.self, from: $0) }
        XCTAssertEqual(chosenOsd?.show_switch_osd, true)
        XCTAssertEqual(chosenOsd?.showCaretOsd, true)

        let tcvn3 = RustEngine.convertWithEncoding("Tiếng Việt", from: .unicode, to: .tcvn3)
        XCTAssertEqual(RustEngine.detectCharset(tcvn3), .tcvn3)
        XCTAssertEqual(RustEngine.convertWithEncoding(tcvn3, from: .auto, to: .unicode), "Tiếng Việt")

        let viqr = RustEngine.convertWithEncoding("Tiếng Việt", from: .unicode, to: .viqr)
        XCTAssertEqual(RustEngine.convertWithEncoding(viqr, from: .viqr, to: .unicode), "Tiếng Việt")
        XCTAssertEqual(RustEngine.convertWithEncoding("Tiếng Việt", from: .unicode, to: .unicode, caseMode: 5), "Tieng Viet")

        let macroText = RustEngine.formatMacroText(config: cfg)
        let parsedMacros = RustEngine.parseMacroText(macroText)
        XCTAssertEqual(parsedMacros.first?.shortcut, "vn")
        XCTAssertEqual(parsedMacros.first?.expansion, "Việt Nam\n2026")
    }

    func testHotkeyTrackerPresetsPunctuationAndSmartMemory() {
        var tracker = MacHotkeyTracker()
        let conv = HotkeyComboModel()
        let custom = HotkeyComboModel(ctrl: true, alt: true, shift: false, win_cmd: false, key_code: 0x56)

        let ctrlShiftFlags = UInt64(CGEventFlags.maskControl.rawValue | CGEventFlags.maskShift.rawValue)
        XCTAssertEqual(tracker.handleFlagsChanged(preset: .ctrlShift, flags: ctrlShiftFlags, now: 1.0), .none)
        XCTAssertEqual(tracker.handleFlagsChanged(preset: .ctrlShift, flags: 0, now: 1.1), .toggleVE)

        let ctrlMask = UInt64(CGEventFlags.maskControl.rawValue)
        XCTAssertEqual(
            tracker.handleKeyDown(preset: .ctrlSpace, customSwitch: custom, convertHotkey: conv, vk: 0x20, flags: ctrlMask),
            .toggleVE
        )

        let shiftMask = UInt64(CGEventFlags.maskShift.rawValue)
        XCTAssertEqual(tracker.handleFlagsChanged(preset: .shiftShift, flags: shiftMask, now: 2.0), .none)
        XCTAssertEqual(tracker.handleFlagsChanged(preset: .shiftShift, flags: 0, now: 2.1), .none)
        XCTAssertEqual(tracker.handleFlagsChanged(preset: .shiftShift, flags: shiftMask, now: 2.2), .none)
        XCTAssertEqual(tracker.handleFlagsChanged(preset: .shiftShift, flags: 0, now: 2.3), .toggleVE)

        XCTAssertEqual(tracker.handleFlagsChanged(preset: .shiftShift, flags: shiftMask, now: 5.0), .none)
        XCTAssertEqual(tracker.handleFlagsChanged(preset: .shiftShift, flags: 0, now: 5.6), .none)
        XCTAssertEqual(tracker.handleFlagsChanged(preset: .shiftShift, flags: shiftMask, now: 5.7), .none)
        XCTAssertEqual(tracker.handleFlagsChanged(preset: .shiftShift, flags: 0, now: 5.8), .none)

        let altMask = UInt64(CGEventFlags.maskAlternate.rawValue)
        XCTAssertEqual(
            tracker.handleKeyDown(preset: .altZ, customSwitch: custom, convertHotkey: conv, vk: 0x5A, flags: altMask),
            .toggleVE
        )
        XCTAssertEqual(
            tracker.handleKeyDown(preset: .ctrlShift, customSwitch: custom, convertHotkey: conv, vk: 0x75, flags: ctrlShiftFlags),
            .convertClipboard
        )

        XCTAssertEqual(MacKeycode.toPortableVK(UInt16(kVK_ANSI_Z)), 0x5A)
        XCTAssertEqual(MacKeycode.toPortableVK(UInt16(kVK_F6)), 0x75)
        XCTAssertEqual(MacKeycode.toPortableVK(UInt16(kVK_ANSI_LeftBracket)), 0xDB)
        XCTAssertEqual(MacKeycode.toPortableVK(UInt16(kVK_ANSI_Semicolon)), 0xBA)

        let rightShiftFlags = UInt64(CGEventFlags.maskShift.rawValue) | 0x0004
        let leftShiftFlags = UInt64(CGEventFlags.maskShift.rawValue) | 0x0002
        XCTAssertEqual(
            tracker.updateHoldEnglish(holdKey: .rightShift, flags: leftShiftFlags, keyCode: UInt16(kVK_Shift)),
            nil
        )
        XCTAssertFalse(tracker.holdEnglishActive)
        XCTAssertEqual(
            tracker.updateHoldEnglish(holdKey: .rightShift, flags: rightShiftFlags, keyCode: UInt16(kVK_RightShift)),
            true
        )
        XCTAssertEqual(
            tracker.updateHoldEnglish(holdKey: .rightShift, flags: 0, keyCode: UInt16(kVK_RightShift)),
            false
        )

        var capsTracker = MacHotkeyTracker()
        let capsMask = UInt64(CGEventFlags.maskAlphaShift.rawValue)
        XCTAssertEqual(
            capsTracker.handleFlagsChanged(
                preset: .ctrlShift,
                flags: capsMask,
                now: 1.0,
                quickCapslockSwitch: true,
                keyCode: UInt16(kVK_CapsLock)
            ),
            .toggleVE
        )
        XCTAssertEqual(
            capsTracker.handleFlagsChanged(
                preset: .ctrlShift,
                flags: capsMask,
                now: 1.1,
                quickCapslockSwitch: true,
                keyCode: UInt16(kVK_CapsLock)
            ),
            .none
        )

        let undoCombo = HotkeyComboModel(ctrl: true, alt: false, shift: true, win_cmd: false, key_code: 0x5A)
        let selCombo = HotkeyComboModel(ctrl: true, alt: false, shift: true, win_cmd: false, key_code: 0x76)
        XCTAssertEqual(
            tracker.handleKeyDown(
                preset: .ctrlShift,
                customSwitch: custom,
                convertHotkey: conv,
                vk: 0x5A,
                flags: ctrlShiftFlags,
                undoHotkey: undoCombo,
                convertSelectionHotkey: selCombo
            ),
            .undoLastWord
        )
        XCTAssertEqual(
            tracker.handleKeyDown(
                preset: .ctrlShift,
                customSwitch: custom,
                convertHotkey: conv,
                vk: 0x76,
                flags: ctrlShiftFlags,
                undoHotkey: undoCombo,
                convertSelectionHotkey: selCombo
            ),
            .convertSelection
        )
    }

    func testNewConfigFieldsProfilesAndSyncStore() throws {
        var cfg = MSKeyConfig()
        cfg.smartCodeBypass = false
        cfg.macroTriggerTabOnly = true
        cfg.holdEnglishKey = .rightShift
        cfg.quickCapslockSwitch = true
        cfg.undoLastWordHotkey = HotkeyComboModel(ctrl: true, alt: true, shift: false, win_cmd: false, key_code: 0x5A)
        cfg.convertSelectionHotkey = HotkeyComboModel(ctrl: true, alt: false, shift: true, win_cmd: false, key_code: 0x77)
        cfg.showCaretOsd = true
        cfg.reeditSurroundingWord = false
        cfg.checkUpdatesOnStart = true
        cfg.activeProfile = "CustomDev"
        cfg.syncConfigPath = "/tmp/mskey-sync-test.json"
        cfg.saveCurrentAsProfile("CustomDev")

        let data = try JSONEncoder().encode(cfg)
        let json = try XCTUnwrap(String(data: data, encoding: .utf8))
        XCTAssertTrue(json.contains("\"hold_english_key\":\"RightShift\""))
        XCTAssertTrue(json.contains("\"smart_code_bypass\":false"))
        XCTAssertTrue(json.contains("\"macro_trigger_tab_only\":true"))
        XCTAssertTrue(json.contains("\"quick_capslock_switch\":true"))
        XCTAssertTrue(json.contains("\"show_caret_osd\":true"))
        XCTAssertTrue(json.contains("\"reedit_surrounding_word\":false"))
        XCTAssertTrue(json.contains("\"check_updates_on_start\":true"))
        XCTAssertTrue(json.contains("\"sync_config_path\":\"\\/tmp\\/mskey-sync-test.json\"") || json.contains("\"sync_config_path\":\"/tmp/mskey-sync-test.json\""))

        for variant in HoldEnglishKey.allCases {
            let encoded = try JSONEncoder().encode(variant)
            let decoded = try JSONDecoder().decode(HoldEnglishKey.self, from: encoded)
            XCTAssertEqual(decoded, variant)
        }

        let engine = RustEngine(configJSON: json)
        let rustRound = engine.getConfigJSON()
        let decoded = try JSONDecoder().decode(MSKeyConfig.self, from: XCTUnwrap(rustRound.data(using: .utf8)))
        XCTAssertEqual(decoded.smartCodeBypass, false)
        XCTAssertEqual(decoded.macroTriggerTabOnly, true)
        XCTAssertEqual(decoded.holdEnglishKey, .rightShift)
        XCTAssertEqual(decoded.quickCapslockSwitch, true)
        XCTAssertEqual(decoded.undoLastWordHotkey.key_code, 0x5A)
        XCTAssertEqual(decoded.convertSelectionHotkey.key_code, 0x77)
        XCTAssertEqual(decoded.showCaretOsd, true)
        XCTAssertEqual(decoded.reeditSurroundingWord, false)
        XCTAssertEqual(decoded.checkUpdatesOnStart, true)
        XCTAssertEqual(decoded.activeProfile, "CustomDev")
        XCTAssertEqual(decoded.profiles.count, 1)
        XCTAssertEqual(decoded.syncConfigPath, "/tmp/mskey-sync-test.json")

        let legacy = try JSONDecoder().decode(MSKeyConfig.self, from: XCTUnwrap("{}".data(using: .utf8)))
        XCTAssertEqual(legacy.smartCodeBypass, true)
        XCTAssertEqual(legacy.macroTriggerTabOnly, false)
        XCTAssertEqual(legacy.holdEnglishKey, .none)
        XCTAssertEqual(legacy.quickCapslockSwitch, false)
        XCTAssertEqual(legacy.showCaretOsd, false)
        XCTAssertEqual(legacy.reeditSurroundingWord, true)
        XCTAssertEqual(legacy.checkUpdatesOnStart, false)
        XCTAssertEqual(legacy.activeProfile, "Mặc định")

        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("mskey-sync-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let primaryFile = tempDir.appendingPathComponent("config.json")
        let mirrorFile = tempDir.appendingPathComponent("mirror.json")
        var localCfg = MSKeyConfig()
        localCfg.syncConfigPath = mirrorFile.path
        localCfg.modern_tone = true
        MacConfigStore.save(localCfg, to: primaryFile)
        XCTAssertTrue(FileManager.default.fileExists(atPath: mirrorFile.path))

        var remoteCfg = localCfg
        remoteCfg.modern_tone = false
        remoteCfg.syncConfigPath = "/another/path.json"
        let remoteData = try JSONEncoder().encode(remoteCfg)
        try remoteData.write(to: mirrorFile, options: .atomic)
        let futureDate = Date().addingTimeInterval(30)
        try FileManager.default.setAttributes([.modificationDate: futureDate], ofItemAtPath: mirrorFile.path)

        let synced = MacConfigStore.load(from: primaryFile)
        XCTAssertEqual(synced.modern_tone, false)
        XCTAssertEqual(synced.syncConfigPath, mirrorFile.path)

        let formattedDict = MacConfigStore.formatUserDictText(["Swinburne", "Anthropic", "Swinburne"])
        XCTAssertEqual(MacConfigStore.parseUserDictText(formattedDict), ["Swinburne", "Anthropic"])
    }

    func testUserDataSurvivesSharedFilesAndUnreadableConfig() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("mskey-data-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let shared = dir.appendingPathComponent("shared.json")
        let localFile = dir.appendingPathComponent("config.json")

        var other = MSKeyConfig()
        other.macros = [MacroItem(shortcut: "vn", expansion: "Việt Nam", enabled: true)]
        other.syncConfigPath = "/other/machine.json"
        try JSONEncoder().encode(other).write(to: shared)
        var local = MSKeyConfig()
        local.macros = [MacroItem(shortcut: "hn", expansion: "Hà Nội", enabled: true)]
        MacConfigStore.save(local, to: localFile)

        let adopted = try XCTUnwrap(MacConfigStore.adoptSyncFile(at: shared, current: local))
        XCTAssertEqual(adopted.macros.map(\.shortcut), ["vn", "hn"])
        XCTAssertEqual(adopted.syncConfigPath, shared.path)
        MacConfigStore.save(adopted, to: localFile)

        var newer = try XCTUnwrap(MacConfigStore.importJSON(from: shared))
        XCTAssertEqual(newer.macros.map(\.shortcut), ["vn", "hn"])
        newer.macros.append(MacroItem(shortcut: "sg", expansion: "Sài Gòn", enabled: true))
        try JSONEncoder().encode(newer).write(to: shared)
        var stale = adopted
        stale.vietnamese_enabled = false
        stale.modern_tone.toggle()
        MacConfigStore.save(stale, to: localFile)
        let merged = try XCTUnwrap(MacConfigStore.importJSON(from: shared))
        XCTAssertEqual(merged.macros.map(\.shortcut), ["vn", "hn", "sg"])
        XCTAssertEqual(merged.modern_tone, stale.modern_tone)
        XCTAssertTrue(merged.vietnamese_enabled)
        XCTAssertFalse(MacConfigStore.load(from: localFile).vietnamese_enabled)

        let notes = dir.appendingPathComponent("notes.json")
        try Data("not a config".utf8).write(to: notes)
        XCTAssertNil(MacConfigStore.adoptSyncFile(at: notes, current: local))
        var pointed = local
        pointed.syncConfigPath = notes.path
        MacConfigStore.save(pointed, to: localFile)
        XCTAssertEqual(try String(contentsOf: notes, encoding: .utf8), "not a config")

        let raw = #"{"charset":"FromTheFuture","macros":[{"shortcut":"vn","expansion":"Việt Nam","enabled":true}]}"#
        try Data(raw.utf8).write(to: localFile)
        XCTAssertEqual(MacConfigStore.load(from: localFile).macros.map(\.shortcut), ["vn"])
        let copies = try FileManager.default.contentsOfDirectory(atPath: dir.path).filter { $0.contains(".unreadable-") }
        XCTAssertEqual(copies.count, 1)
        XCTAssertEqual(try String(contentsOf: dir.appendingPathComponent(copies[0]), encoding: .utf8), raw)
    }

    func testNewRustBridgeFeatureAPIs() throws {
        XCTAssertEqual(RustEngine.normalizeToneStyle("hòa khóa", modernTone: true), "hoà khoá")
        XCTAssertEqual(RustEngine.normalizeToneStyle("hoà khoá", modernTone: false), "hòa khóa")
        XCTAssertEqual(
            RustEngine.convertWithEncoding("hòa", from: .unicode, to: .unicode, caseTransform: .normalizeModernTone),
            "hoà"
        )
        XCTAssertEqual(
            RustEngine.convertWithEncoding("hoà", from: .unicode, to: .unicode, caseTransform: .normalizeClassicTone),
            "hòa"
        )

        var cfg = MSKeyConfig()
        cfg.macros = [
            MacroItem(shortcut: "cb", expansion: "Hi {clipboard}", enabled: true),
            MacroItem(shortcut: "tag", expansion: "<b>{cursor}</b>", enabled: true),
        ]
        let jsonData = try JSONEncoder().encode(cfg)
        let jsonStr = try XCTUnwrap(String(data: jsonData, encoding: .utf8))
        let engine = RustEngine(configJSON: jsonStr)

        XCTAssertFalse(engine.toggleLastCommittedWord().replace)
        XCTAssertEqual(typeTelex(engine, "vieejt "), "việt ")
        let undoRes = engine.toggleLastCommittedWord()
        XCTAssertTrue(undoRes.replace)
        XCTAssertEqual(undoRes.text, "vieejt ")
        let redoRes = engine.toggleLastCommittedWord()
        XCTAssertTrue(redoRes.replace)
        XCTAssertEqual(redoRes.text, "việt ")

        engine.setTemporaryEnglish(true)
        XCTAssertEqual(typeTelex(engine, "vieetj "), "vieetj ")
        engine.setTemporaryEnglish(false)
        XCTAssertEqual(typeTelex(engine, "vieetj "), "việt ")

        engine.resetWord()
        engine.hydrateWord("xin tiếng")
        let hydratedEdit = engine.processKey(scalar: UnicodeScalar("f").value)
        XCTAssertTrue(hydratedEdit.replace)
        var screen = Array("xin tiếng")
        screen.removeLast(Int(hydratedEdit.backspaces))
        screen.append(contentsOf: hydratedEdit.text)
        XCTAssertEqual(String(screen), "xin tiềng")

        engine.resetWord()
        engine.setClipboardText("Swift6")
        XCTAssertEqual(typeTelex(engine, "cb "), "Hi Swift6 ")
        XCTAssertEqual(engine.takePendingCursorLeft(), 0)
        XCTAssertEqual(typeTelex(engine, "tag "), "<b></b> ")
        XCTAssertGreaterThan(engine.takePendingCursorLeft(), 0)
        XCTAssertEqual(engine.takePendingCursorLeft(), 0)

        let escEngine = RustEngine()
        _ = typeTelex(escEngine, "boo")
        _ = escEngine.processEscape()
        XCTAssertEqual(escEngine.lastWordForDict(), "boo")

        XCTAssertTrue(engine.applyProfile("Lập trình"))
        let profJSON = engine.getConfigJSON()
        let profDecoded = try JSONDecoder().decode(MSKeyConfig.self, from: XCTUnwrap(profJSON.data(using: .utf8)))
        XCTAssertEqual(profDecoded.activeProfile, "Lập trình")
        XCTAssertTrue(profDecoded.macroTriggerTabOnly)
        XCTAssertFalse(engine.applyProfile("NonExistentProfile"))

        XCTAssertTrue(RustEngine.isNewerVersion(current: "0.1.2", candidate: "v0.1.3"))
        XCTAssertFalse(RustEngine.isNewerVersion(current: "0.2.0", candidate: "0.2.0"))
        XCTAssertFalse(RustEngine.isNewerVersion(current: "0.2.0", candidate: "0.1.9"))
    }

    func testUpdateCommandDeadlineStopsAnUnresponsiveSignerAndItsChild() throws {
        let marker = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: marker) }
        let start = ContinuousClock.now
        XCTAssertThrowsError(try UpdateHandoff.runTool(
            "/bin/sh", ["-c", "(sleep 1; touch \"$1\") & wait", "signer", marker.path], "", timeout: 0.15
        )) {
            XCTAssertTrue($0.localizedDescription.contains("hết thời gian chờ"))
        }
        XCTAssertLessThan(start.duration(to: .now), .seconds(3))
        Thread.sleep(forTimeInterval: 1.1)
        XCTAssertFalse(FileManager.default.fileExists(atPath: marker.path))
        XCTAssertNoThrow(try UpdateHandoff.runTool("/usr/bin/true", [], ""))
    }

    func testUpdateCheckerJSONAndSHA256Verification() throws {
        let releaseJSON = """
        {
          "draft": false,
          "tag_name": "v0.2.0",
          "html_url": "https://github.com/buidangminh23/ms-key/releases/tag/v0.2.0",
          "body": "Release notes",
          "assets": [
            {
              "name": "MSKey-0.2.0-macOS.dmg",
              "browser_download_url": "https://example.com/MSKey-0.2.0-macOS.dmg",
              "size": 1048576
            },
            {
              "name": "SHA256SUMS",
              "browser_download_url": "https://example.com/SHA256SUMS",
              "size": 256
            }
          ]
        }
        """
        let info = try XCTUnwrap(UpdateChecker.parseReleaseJSON(releaseJSON))
        XCTAssertEqual(info.version, "0.2.0")
        XCTAssertEqual(UpdateChecker.preferredMacAsset(from: info.assets)?.name, "MSKey-0.2.0-macOS.dmg")
        XCTAssertEqual(UpdateChecker.checksumAsset(from: info.assets)?.name, "SHA256SUMS")

        let payload = Data("mskey-release-binary".utf8)
        let hex = UpdateChecker.sha256Hex(of: payload)
        let sums = UpdateChecker.parseSHA256Sums("\(hex)  *./MSKey-0.2.0-macOS.dmg\n")
        XCTAssertTrue(UpdateChecker.verifySHA256(sums: sums, filename: "MSKey-0.2.0-macOS.dmg", actualHex: hex))
        XCTAssertFalse(UpdateChecker.verifySHA256(sums: sums, filename: "MSKey-0.2.0-macOS.dmg", actualHex: String(repeating: "0", count: 64)))

        let mixedAssets = [
            GitHubReleaseAsset(name: "mskey-cli-0.2.0-macos-universal.tar.gz", downloadURL: "https://example.com/cli.tar.gz"),
            GitHubReleaseAsset(name: "MSKey-0.2.0-macos-universal.dmg", downloadURL: "https://example.com/app.dmg"),
            GitHubReleaseAsset(name: "MSKey-0.2.0-macos-universal.zip", downloadURL: "https://example.com/app.zip"),
        ]
        XCTAssertEqual(
            UpdateChecker.preferredMacAsset(from: mixedAssets, preferZipForSelfUpdate: true)?.name,
            "MSKey-0.2.0-macos-universal.zip"
        )
        XCTAssertEqual(
            UpdateChecker.preferredMacAsset(from: mixedAssets, preferZipForSelfUpdate: false)?.name,
            "MSKey-0.2.0-macos-universal.dmg"
        )
        XCTAssertEqual(UpdateChecker.installArchive(from: mixedAssets)?.name, mixedAssets[2].name)
        XCTAssertNil(UpdateChecker.installArchive(from: Array(mixedAssets.prefix(2))))
        XCTAssertEqual(UpdateChecker.safeAssetName("MSKey-0.2.0-macos-universal.zip"), mixedAssets[2].name)
        XCTAssertNil(UpdateChecker.safeAssetName("../MSKey.app"))
        XCTAssertNil(UpdateChecker.safeAssetName("subfolder\\MSKey.app"))
        XCTAssertNil(UpdateChecker.safeAssetName(".."))
    }

    func testTapHealthRestartsAfterPermissionReturnsAndStopsWhenRevoked() {
        XCTAssertEqual(EventTapManager.healthAction(trusted: true, state: .stopped), .start)
        XCTAssertEqual(EventTapManager.healthAction(trusted: true, state: .disabled), .recover)
        XCTAssertEqual(EventTapManager.healthAction(trusted: true, state: .starting), .none)
        XCTAssertEqual(EventTapManager.healthAction(trusted: true, state: .enabled), .none)
        XCTAssertEqual(EventTapManager.healthAction(trusted: false, state: .enabled), .stop)
        XCTAssertEqual(EventTapManager.healthAction(trusted: false, state: .disabled), .stop)
        XCTAssertEqual(EventTapManager.healthAction(trusted: false, state: .starting), .stop)
        XCTAssertEqual(EventTapManager.healthAction(trusted: false, state: .stopped), .none)
    }

    @MainActor
    func testMenuBarLetterKeepsSizeWhenTypingIsUnavailable() {
        let ready = MenuBarController.letterImage(letter: "V", vietnamese: true)
        let blocked = MenuBarController.letterImage(letter: "V", vietnamese: true, ready: false)
        XCTAssertEqual(ready.size, blocked.size)
        XCTAssertGreaterThanOrEqual(blocked.size.width, 18)
    }
}
