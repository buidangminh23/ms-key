import AppKit
import Carbon
import SwiftUI
import XCTest
@testable import MSKeyKit

@MainActor
final class SettingsModelTests: XCTestCase {
    private static let unusedOnMac: Set<String> = ["paste_via_shift_insert", "run_as_admin", "config_version"]

    private func fields(_ config: MSKeyConfig) throws -> [String: NSObject] {
        let data = try JSONEncoder().encode(config)
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: NSObject])
    }

    private func changedFields(from before: MSKeyConfig, to after: MSKeyConfig) throws -> Set<String> {
        let old = try fields(before)
        return Set(try fields(after).filter { old[$0.key] != $0.value }.keys)
    }

    private func groups(_ store: MSKeyStore) -> [SettingsGroup] {
        SettingsCatalog.allGroups(in: store.settingsContext(updater: .shared))
    }

    private func quietStore() -> MSKeyStore {
        var config = SettingsSnapshot.fixtureConfig()
        config.beep_on_switch = false
        config.show_switch_osd = false
        return SettingsSnapshot.fixtureStore(config: config)
    }

    private func use(_ row: SettingsRow, in store: MSKeyStore) {
        switch row.control {
        case .tryout: break
        case .toggle(let path): store.binding(path).wrappedValue.toggle()
        case .segmented(let choice), .choice(let choice, _):
            let current = choice.selection(in: store.config)
            for option in choice.options(in: store.config) where option.id != current {
                store.choose(choice, option.id)
                if choice.selection(in: store.config) != current { return }
            }
        case .hotkey(let target):
            let combo = HotkeyComboModel(ctrl: true, alt: true, shift: true, win_cmd: false, key_code: 0x7A)
            store.updateConfig { $0.setHotkey(combo, for: target.action) }
        case .macro(let item): store.removeMacro(item)
        case .actions: break
        }
    }

    func testEveryConfigFieldIsReachableFromThePages() throws {
        var reached: Set<String> = []
        for row in groups(quietStore()).flatMap(\.rows) {
            let store = quietStore()
            let before = store.config
            use(row, in: store)
            let changed = try changedFields(from: before, to: store.config)
            switch row.control {
            case .toggle, .segmented, .choice, .hotkey:
                XCTAssertTrue(changed.contains(row.id), "\(row.id) changes \(changed)")
                reached.insert(row.id)
            case .macro:
                XCTAssertEqual(changed, ["macros"])
                reached.insert("macros")
            case .actions(let actions):
                if actions.contains(where: { $0.sheet != nil || $0 == .chooseSync }) { reached.insert(row.id) }
            case .tryout: break
            }
            if case .choice(_, let actions) = row.control, actions.contains(.saveProfile) {
                XCTAssertTrue(store.saveCurrentAsProfile(named: "Công việc"))
                XCTAssertTrue(try changedFields(from: before, to: store.config).contains("profiles"))
                reached.insert("profiles")
            }
        }
        let modeStore = quietStore()
        let before = modeStore.config
        modeStore.toggleVE()
        XCTAssertEqual(try changedFields(from: before, to: modeStore.config), ["vietnamese_enabled"])
        reached.insert("vietnamese_enabled")

        let expected = Set(try fields(MSKeyConfig()).keys).subtracting(Self.unusedOnMac)
        XCTAssertEqual(expected.subtracting(reached), [])
        XCTAssertTrue(reached.isDisjoint(with: Self.unusedOnMac))
    }

    func testRowIdentifiersAreUniqueOnEachPage() {
        let ids = groups(quietStore()).flatMap(\.rows).map(\.id)
        XCTAssertEqual(ids.count, Set(ids).count)
    }

    func testFoldingIgnoresCaseMarksAndBarredD() {
        XCTAssertEqual(SettingsCatalog.fold("Chính tả"), "chinh ta")
        XCTAssertEqual(SettingsCatalog.fold("ĐỘ TRỄ đường"), "do tre duong")
        XCTAssertEqual(SettingsCatalog.fold("Chính tả".decomposedStringWithCanonicalMapping), "chinh ta")
    }

    func testSearchFindsLabelsWithoutAccents() {
        let context = quietStore().settingsContext(updater: .shared)
        func ids(_ query: String) -> [String] { SettingsCatalog.search(query, in: context).flatMap(\.rows).map(\.id) }
        XCTAssertTrue(ids("chinh ta").contains("spelling_check"))
        XCTAssertEqual(ids("ĐO TRE"), ["send_delay_ms"])
        XCTAssertEqual(ids("chrome"), ["fix_browser_suggest_1"])
        XCTAssertFalse(ids("go tat").contains { $0.hasPrefix("macro.") })
        XCTAssertEqual(ids("xyz"), [])
        XCTAssertEqual(ids("   "), [])
    }

    func testSaveFailureKeepsTheChosenValueUntilARetryWorks() {
        let failure = ConfigSaveFailure(path: "/tmp/mskey/config.json", reason: "Ổ đĩa đã đầy.")
        var isDiskFull = true
        var saved: [MSKeyConfig] = []
        let store = SettingsSnapshot.fixtureStore { config, _ in
            if isDiskFull { return failure }
            saved.append(config)
            return nil
        }
        XCTAssertNil(store.saveFailure)
        store.choose(.method, InputMethodKind.vni.rawValue)
        XCTAssertEqual(store.config.input_method, .vni)
        XCTAssertEqual(store.saveFailure, failure)
        XCTAssertEqual(failure.title, "Chưa lưu được thay đổi")
        XCTAssertEqual(SettingsAction.retrySave.label, "Thử lại")

        store.perform(.retrySave)
        XCTAssertEqual(store.saveFailure, failure)
        isDiskFull = false
        store.perform(.retrySave)
        XCTAssertNil(store.saveFailure)
        XCTAssertEqual(saved.map(\.input_method), [.vni])
    }

    func testSearchTextClearsTheHighlightedPage() {
        let navigation = SettingsNavigation()
        navigation.open(.compat)
        XCTAssertEqual(navigation.highlightedPage, .compat)
        navigation.query = "chinh ta"
        XCTAssertNil(navigation.highlightedPage)
        navigation.query = ""
        XCTAssertEqual(navigation.highlightedPage, .compat)
        navigation.query = "a"
        navigation.open(.tone)
        XCTAssertEqual(navigation.query, "")
        XCTAssertEqual(navigation.highlightedPage, .tone)
    }

    func testRemovedMacroComesBackInItsPlaceUntilThePageIsLeft() {
        let store = quietStore()
        let original = store.config.macros
        store.navigation.open(.macros)
        store.removeMacro(original[1])
        XCTAssertEqual(store.config.macros.count, original.count - 1)
        store.perform(.undoMacro)
        XCTAssertEqual(store.config.macros, original)
        store.removeMacro(original[0])
        store.navigation.open(.typing)
        XCTAssertNil(store.navigation.removedMacro)
    }

    func testRefusedSwitchPresetIsExplainedAndNotApplied() throws {
        var config = MSKeyConfig()
        config.switch_preset = .ctrlShift
        config.clipboard_convert_hotkey = HotkeyComboModel(ctrl: false, alt: true, shift: false, win_cmd: false, key_code: 0x5A)
        let store = SettingsSnapshot.fixtureStore(config: config)
        let refusal = try XCTUnwrap(config.switchPresetRefusal(.altZ))
        store.choose(.switchPreset, SwitchPresetKind.altZ.rawValue)
        XCTAssertEqual(store.config.switch_preset, .ctrlShift)
        let row = groups(store).flatMap(\.rows).first { $0.id == "switch_preset" }
        XCTAssertEqual(row?.notice, refusal)
    }

    func testAccessibilityRowOnlyShowsWhileThePermissionIsMissing() {
        func hasRow(_ granted: Bool) -> Bool {
            groups(SettingsSnapshot.fixtureStore(accessibilityGranted: granted)).flatMap(\.rows).contains { $0.id == "accessibility" }
        }
        XCTAssertTrue(hasRow(false))
        XCTAssertFalse(hasRow(true))
    }

    func testSyncFailureIsShownButTheSavedChangeBecomesTheNewBaseline() {
        let failure = ConfigSaveFailure(path: "/tmp/shared.json", reason: "Mất kết nối.", savedLocally: true)
        var baselines: [MSKeyConfig] = []
        let store = SettingsSnapshot.fixtureStore { _, lastKnown in
            baselines.append(lastKnown)
            return failure
        }
        let opened = store.config
        store.updateConfig { $0.modern_tone.toggle() }
        let first = store.config
        store.updateConfig { $0.free_tone.toggle() }
        XCTAssertEqual(baselines, [opened, first])
        XCTAssertEqual(store.saveFailure, failure)
        XCTAssertEqual(failure.title, "Chưa đồng bộ được thay đổi")
        XCTAssertTrue(failure.alertDetail.hasSuffix("Thay đổi đã được lưu trên máy này."))
    }

    func testCaretIndicatorIsIndependentOfTheSwitchPopup() throws {
        for popup in [true, false] {
            var config = MSKeyConfig()
            config.show_switch_osd = popup
            config.showCaretOsd = false
            XCTAssertEqual(config.showsSwitchIndicator, popup)
            config.showCaretOsd = true
            XCTAssertTrue(config.showsSwitchIndicator)
            let rows = groups(SettingsSnapshot.fixtureStore(config: config)).flatMap(\.rows)
            XCTAssertTrue(try XCTUnwrap(rows.first { $0.id == "show_caret_osd" }).isEnabled)
        }
    }

    func testCapsLockIsNotOfferedAsTheHoldKeyButItsSyncedValueIsKept() {
        var config = MSKeyConfig()
        config.holdEnglishKey = .capsLock
        XCTAssertFalse(SettingsChoice.holdKey.options(in: config).contains { $0.id == HoldEnglishKey.capsLock.rawValue })
        XCTAssertEqual(SettingsChoice.holdKey.selection(in: config), HoldEnglishKey.none.rawValue)
        let store = SettingsSnapshot.fixtureStore(config: config)
        store.updateConfig { $0.modern_tone.toggle() }
        XCTAssertEqual(store.config.holdEnglishKey, .capsLock)
        store.choose(.holdKey, HoldEnglishKey.rightCtrl.rawValue)
        XCTAssertEqual(store.config.holdEnglishKey, .rightCtrl)
    }

    func testDeletingTheActiveProfileRestoresTheDefaultSettings() {
        let store = SettingsSnapshot.fixtureStore()
        store.updateConfig {
            $0.spelling_check = false
            _ = $0.saveCurrentAsProfile("Của tôi")
        }
        store.deleteCustomProfile(named: "của tôi")
        XCTAssertTrue(store.config.profiles.isEmpty)
        XCTAssertEqual(store.config.activeProfile, MSKeyConfig.builtinProfileNames[0])
        XCTAssertTrue(store.config.spelling_check)
    }

    func testDeletingAnotherProfileKeepsTheCurrentSettings() {
        let store = SettingsSnapshot.fixtureStore()
        store.updateConfig {
            _ = $0.saveCurrentAsProfile("Nháp")
            $0.spelling_check = false
            _ = $0.saveCurrentAsProfile("Của tôi")
        }
        store.deleteCustomProfile(named: "Nháp")
        XCTAssertEqual(store.config.activeProfile, "Của tôi")
        XCTAssertFalse(store.config.spelling_check)
    }

    func testSmokeStepsTypeVietnameseAndLayOutTheSettingsWindow() throws {
        let engine = RustEngine()
        var typed = ""
        for scalar in "tieengs Vieejt ".unicodeScalars {
            let action = engine.processKey(scalar: scalar.value)
            if action.replace {
                typed.removeLast(min(Int(action.backspaces), typed.count))
                typed.append(action.text)
            } else {
                typed.append(Character(scalar))
            }
        }
        XCTAssertEqual(typed, "tiếng Việt ")
        var writes = 0
        let store = SettingsSnapshot.fixtureStore { _, _ in
            writes += 1
            return nil
        }
        let host = NSHostingView(rootView: SettingsView(store: store))
        host.frame = NSRect(origin: .zero, size: SettingsWindow.defaultSize)
        host.layoutSubtreeIfNeeded()
        XCTAssertEqual(host.bounds.size, SettingsWindow.defaultSize)
        XCTAssertLessThanOrEqual(host.fittingSize.width, SettingsWindow.defaultSize.width)
        XCTAssertFalse(host.subviews.isEmpty)
        XCTAssertNil(host.window)
        XCTAssertEqual(writes, 0)
    }

    func testPreviewFieldIgnoresFunctionKeys() throws {
        func scalar(_ code: Int, _ text: String) throws -> UInt32? {
            let event = try XCTUnwrap(NSEvent.keyEvent(
                with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil,
                characters: text, charactersIgnoringModifiers: text, isARepeat: false, keyCode: UInt16(code)
            ))
            return TypingPreviewTextView.scalar(of: event)
        }
        XCTAssertNil(try scalar(kVK_F5, "\u{F708}"))
        XCTAssertNil(try scalar(kVK_ForwardDelete, "\u{F728}"))
        XCTAssertEqual(try scalar(kVK_ANSI_A, "a"), 0x61)
        XCTAssertEqual(try scalar(kVK_Return, "\r"), 10)
    }

    func testPreviewFieldAppliesEngineOutputAtTheCaret() {
        let view = TypingPreviewTextView(frame: NSRect(x: 0, y: 0, width: 300, height: 56))
        view.isRichText = false
        for scalar in "vieejt".unicodeScalars {
            view.apply(view.engine.processKey(scalar: scalar.value)) {
                view.insertText(String(scalar), replacementRange: view.selectedRange())
            }
        }
        XCTAssertEqual(view.string, "việt")
    }
}
