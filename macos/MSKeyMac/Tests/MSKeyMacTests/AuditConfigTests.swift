import AppKit
import Carbon
import ServiceManagement
import XCTest
@testable import MSKeyKit

final class AuditConfigTests: XCTestCase {
    private var dir: URL!
    private var local: URL!
    private var shared: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("mskey-audit-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        local = dir.appendingPathComponent("config.json")
        shared = dir.appendingPathComponent("shared.json")
    }

    override func tearDownWithError() throws {
        try FileManager.default.removeItem(at: dir)
    }

    private func write(_ text: String, to name: String) throws -> URL {
        let url = dir.appendingPathComponent(name)
        try Data(text.utf8).write(to: url)
        return url
    }

    private func syncedConfig() -> MSKeyConfig {
        var config = MSKeyConfig()
        config.syncConfigPath = shared.path
        return config
    }

    func testMacroWithoutEnabledFlagIsImportedAsEnabled() throws {
        let raw = #"{"input_method":"Telex","macros":[{"shortcut":"vn","expansion":"Việt Nam"}]}"#
        let config = try XCTUnwrap(MacConfigStore.importJSON(from: write(raw, to: "in.json")))
        XCTAssertEqual(config.macros, [MacroItem(shortcut: "vn", expansion: "Việt Nam", enabled: true)])
    }

    func testImportRecoversFromUnknownValuesAndByteOrderMark() throws {
        let raw = "\u{FEFF}" + #"{"vietnamese_enabled":false,"charset":"FromTheFuture","macros":[{"shortcut":"vn","expansion":"Việt Nam","enabled":true}]}"#
        let config = try XCTUnwrap(MacConfigStore.importJSON(from: write(raw, to: "in.json")))
        XCTAssertFalse(config.vietnamese_enabled)
        XCTAssertEqual(config.macros.map(\.shortcut), ["vn"])
    }

    func testImportRejectsForeignJSONWithoutTouchingAnything() throws {
        for raw in ["{}", #"{"name":"demo","version":"1.0.0"}"#, "[1,2]", "not json"] {
            let url = try write(raw, to: "foreign.json")
            XCTAssertNil(MacConfigStore.importJSON(from: url), raw)
            XCTAssertEqual(
                MacConfigStore.importJSON(from: url, replacing: MSKeyConfig(), storedAt: local),
                .failure(.notConfig)
            )
        }
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: dir.path), ["foreign.json"])
        XCTAssertEqual(
            MacConfigStore.importJSON(from: dir.appendingPathComponent("none"), replacing: MSKeyConfig(), storedAt: local),
            .failure(.unreadable)
        )
    }

    func testImportBacksUpCurrentConfigAndKeepsItsSyncPath() throws {
        var current = syncedConfig()
        current.macros = [MacroItem(shortcut: "hn", expansion: "Hà Nội")]
        var other = MSKeyConfig()
        other.input_method = .vni
        other.syncConfigPath = "/other/machine.json"
        let file = dir.appendingPathComponent("other.json")
        XCTAssertTrue(MacConfigStore.exportJSON(to: file, config: other))

        let next = try MacConfigStore.importJSON(from: file, replacing: current, storedAt: local).get()
        XCTAssertEqual(next.input_method, .vni)
        XCTAssertEqual(next.syncConfigPath, shared.path)
        let backups = try FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "bak" }
        XCTAssertEqual(backups.count, 1)
        XCTAssertEqual(MacConfigStore.importJSON(from: try XCTUnwrap(backups.first)), current)
    }

    func testImportStopsWhenBackupCannotBeWritten() throws {
        let file = dir.appendingPathComponent("other.json")
        XCTAssertTrue(MacConfigStore.exportJSON(to: file, config: MSKeyConfig()))
        let blocked = file.appendingPathComponent("config.json")
        guard case .failure(.backupFailed) = MacConfigStore.importJSON(
            from: file, replacing: MSKeyConfig(), storedAt: blocked
        ) else { return XCTFail("import must stop") }
    }

    func testForeignJSONIsNeverAdoptedOrLoadedAsSyncFile() throws {
        try Data(#"{"name":"demo"}"#.utf8).write(to: shared)
        XCTAssertNil(MacConfigStore.adoptSyncFile(at: shared, current: MSKeyConfig()))
        var config = syncedConfig()
        config.input_method = .vni
        try JSONEncoder().encode(config).write(to: local)
        try FileManager.default.setAttributes(
            [.modificationDate: Date().addingTimeInterval(60)], ofItemAtPath: shared.path
        )
        XCTAssertEqual(MacConfigStore.load(from: local).input_method, .vni)
        try Data().write(to: shared)
        XCTAssertNotNil(MacConfigStore.adoptSyncFile(at: shared, current: MSKeyConfig()))
    }

    func testUTF16SyncFileIsAdoptedLoadedAndPushed() throws {
        for (mark, encoding) in [([0xFF, 0xFE], String.Encoding.utf16LittleEndian), ([0xFE, 0xFF], .utf16BigEndian)] {
            var remote = MSKeyConfig()
            remote.input_method = .vni
            let json = try XCTUnwrap(String(data: JSONEncoder().encode(remote), encoding: .utf8))
            let encoded = Data(mark.map(UInt8.init)) + (try XCTUnwrap(json.data(using: encoding)))
            try encoded.write(to: shared)

            let adopted = try XCTUnwrap(MacConfigStore.adoptSyncFile(at: shared, current: MSKeyConfig()))
            XCTAssertEqual(adopted.input_method, .vni)

            try JSONEncoder().encode(syncedConfig()).write(to: local)
            try FileManager.default.setAttributes(
                [.modificationDate: Date().addingTimeInterval(60)], ofItemAtPath: shared.path
            )
            var loaded = MacConfigStore.load(from: local)
            XCTAssertEqual(loaded.input_method, .vni)

            loaded.beep_on_switch.toggle()
            XCTAssertNil(MacConfigStore.save(loaded, to: local))
            XCTAssertFalse(FileManager.default.fileExists(atPath: MacConfigStore.syncBaseFile(of: local).path))
            let pushed = try XCTUnwrap(MacConfigStore.importJSON(from: shared))
            XCTAssertEqual(pushed.beep_on_switch, loaded.beep_on_switch)
            XCTAssertEqual(pushed.input_method, .vni)
        }
    }

    @MainActor
    func testSaveFailureNoticeUsesASheetOnlyOnAVisibleWindow() {
        let window = NSWindow(contentRect: .zero, styleMask: .titled, backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        XCTAssertNil(WarningNotice.sheetHost(nil))
        XCTAssertNil(WarningNotice.sheetHost(window))

        let notice = WarningNotice()
        let first = notice.prepare("Lỗi", "Chi tiết")
        XCTAssertEqual(first.buttons.map(\.title), ["Đóng"])
        let second = notice.prepare("Lỗi", "Chi tiết khác")
        XCTAssertTrue(notice.alert === second)
        notice.dismiss()
        XCTAssertNil(notice.alert)
    }

    func testSaveReportsWriteFailure() throws {
        XCTAssertNil(MacConfigStore.save(MSKeyConfig(), to: local))
        let blocked = local.appendingPathComponent("config.json")
        let failure = try XCTUnwrap(MacConfigStore.save(MSKeyConfig(), to: blocked))
        XCTAssertEqual(failure.path, blocked.path)
        XCTAssertFalse(failure.reason.isEmpty)
    }

    func testChangeSavedWhileSyncFileIsUnreadableIsPushedLater() throws {
        var config = syncedConfig()
        MacConfigStore.save(config, to: local)
        let healthy = try Data(contentsOf: shared)

        try Data("partial".utf8).write(to: shared)
        config.input_method = .vni
        MacConfigStore.save(config, to: local)
        XCTAssertTrue(FileManager.default.fileExists(atPath: MacConfigStore.syncBaseFile(of: local).path))

        try healthy.write(to: shared)
        config.modern_tone = false
        MacConfigStore.save(config, to: local)
        let pushed = try XCTUnwrap(MacConfigStore.importJSON(from: shared))
        XCTAssertEqual(pushed.input_method, .vni)
        XCTAssertFalse(pushed.modern_tone)
        XCTAssertFalse(FileManager.default.fileExists(atPath: MacConfigStore.syncBaseFile(of: local).path))
    }

    func testPendingChangeSurvivesNewerSyncFileOnLoad() throws {
        var config = syncedConfig()
        MacConfigStore.save(config, to: local)
        try Data("partial".utf8).write(to: shared)
        config.input_method = .vni
        MacConfigStore.save(config, to: local)

        var remote = MSKeyConfig()
        remote.spelling_check = false
        try JSONEncoder().encode(remote).write(to: shared)
        try FileManager.default.setAttributes(
            [.modificationDate: Date().addingTimeInterval(60)], ofItemAtPath: shared.path
        )
        var loaded = MacConfigStore.load(from: local)
        XCTAssertEqual(loaded.input_method, .vni)
        XCTAssertFalse(loaded.spelling_check)
        XCTAssertEqual(loaded.syncConfigPath, shared.path)

        remote.modern_tone = false
        try JSONEncoder().encode(remote).write(to: shared)
        loaded.beep_on_switch = true
        MacConfigStore.save(loaded, to: local)
        let pushed = try XCTUnwrap(MacConfigStore.importJSON(from: shared))
        XCTAssertEqual(pushed.input_method, .vni)
        XCTAssertTrue(pushed.beep_on_switch)
        XCTAssertFalse(pushed.modern_tone)
    }

    func testTurningSyncOffDropsPendingBase() throws {
        var config = syncedConfig()
        MacConfigStore.save(config, to: local)
        try Data("partial".utf8).write(to: shared)
        MacConfigStore.save(config, to: local)
        XCTAssertTrue(FileManager.default.fileExists(atPath: MacConfigStore.syncBaseFile(of: local).path))
        config.syncConfigPath = ""
        MacConfigStore.save(config, to: local)
        XCTAssertFalse(FileManager.default.fileExists(atPath: MacConfigStore.syncBaseFile(of: local).path))
    }

    func testKeymapKeepsExactlyOneScalarPerKey() throws {
        XCTAssertEqual(CustomKeyMapModel.singleScalar("", default: "s"), "s")
        XCTAssertEqual(CustomKeyMapModel.singleScalar("ab", default: "s"), "a")
        XCTAssertEqual(CustomKeyMapModel.singleScalar("e\u{301}", default: "s"), "\u{E9}")
        XCTAssertEqual(CustomKeyMapModel.singleScalar("👨‍👩‍👧", default: "s"), "s")
        let raw = #"{"acute":"","grave":"xy"}"#
        let map = try JSONDecoder().decode(CustomKeyMapModel.self, from: Data(raw.utf8))
        XCTAssertEqual(map.acute, "s")
        XCTAssertEqual(map.grave, "x")
    }

    func testEngineAcceptsConfigWithBrokenKeymap() throws {
        var config = MSKeyConfig()
        config.input_method = .vni
        config.custom_keymap.acute = ""
        config.custom_keymap.grave = "👨‍👩‍👧"
        let engine = RustEngine()
        XCTAssertTrue(engine.setConfig(config))
        XCTAssertEqual(RustEngine.decodeConfig(engine.getConfigJSON())?.input_method, .vni)
    }

    func testMacroEditingEscapeRoundTrips() {
        for text in ["a\nb", #"C:\new\n"#, "\r\n", #"\"#, #"\\n"#, "x\\\ny", "Việt Nam"] {
            let shown = MacroItem.escapeForEditing(text)
            XCTAssertFalse(shown.unicodeScalars.contains { $0 == "\n" || $0 == "\r" })
            XCTAssertEqual(MacroItem.unescapeFromEditing(shown), text)
        }
        XCTAssertEqual(MacroItem.unescapeFromEditing(#"a\nb"#), "a\nb")
        XCTAssertEqual(MacroItem.unescapeFromEditing(#"\d\"#), #"\d\"#)
    }

    func testTextDecoderHandlesCommonEncodings() throws {
        let text = "vn:Việt Nam"
        XCTAssertEqual(MacConfigStore.decodeText(Data(text.utf8)), text)
        XCTAssertEqual(MacConfigStore.decodeText(Data([0xEF, 0xBB, 0xBF]) + Data(text.utf8)), text)
        let little = try XCTUnwrap(text.data(using: .utf16LittleEndian))
        let big = try XCTUnwrap(text.data(using: .utf16BigEndian))
        XCTAssertEqual(MacConfigStore.decodeText(Data([0xFF, 0xFE]) + little), text)
        XCTAssertEqual(MacConfigStore.decodeText(Data([0xFE, 0xFF]) + big), text)
        XCTAssertNil(MacConfigStore.decodeText(Data([0x56, 0xE9, 0x74])))
    }

    func testEVKeyTreeIsRecognised() {
        XCTAssertTrue(MacConfigStore.isEVKeyTree("setting {\r\n  inputmethod=0\r\n}\r\n"))
        XCTAssertTrue(MacConfigStore.isEVKeyTree("[macro]\nvn:Việt Nam\n"))
        XCTAssertFalse(MacConfigStore.isEVKeyTree(""))
        XCTAssertFalse(MacConfigStore.isEVKeyTree("setting {\n}\n"))
        XCTAssertFalse(MacConfigStore.isEVKeyTree("other {\na=b\n}\n"))
        XCTAssertFalse(MacConfigStore.isEVKeyTree(#"{"input_method":"Telex"}"#))
    }

    func testBuiltinProfileNamesAreReserved() {
        var config = MSKeyConfig()
        for name in ["Lập trình", " SOẠN THẢO ", "mặc định", "  "] {
            XCTAssertFalse(config.saveCurrentAsProfile(name), name)
        }
        XCTAssertTrue(config.profiles.isEmpty)
        XCTAssertEqual(config.activeProfile, "Mặc định")
        XCTAssertTrue(config.saveCurrentAsProfile("Của tôi"))
        XCTAssertTrue(config.hasCustomProfile(named: "CỦA TÔI"))
        XCTAssertFalse(config.hasCustomProfile(named: "Lập trình"))
        config.profiles.append(config.snapshotProfile(named: "Lập trình"))
        XCTAssertTrue(config.hasCustomProfile(named: "lập trình"))
    }

    func testAutoStartDecisions() {
        XCTAssertTrue(MacConfigStore.shouldRegisterAtLaunch(autoStart: true, isAppBundle: true, status: .notRegistered))
        XCTAssertFalse(MacConfigStore.shouldRegisterAtLaunch(autoStart: true, isAppBundle: true, status: .requiresApproval))
        XCTAssertFalse(MacConfigStore.shouldRegisterAtLaunch(autoStart: true, isAppBundle: true, status: .enabled))
        XCTAssertFalse(MacConfigStore.shouldRegisterAtLaunch(autoStart: true, isAppBundle: false, status: .notRegistered))
        XCTAssertFalse(MacConfigStore.shouldRegisterAtLaunch(autoStart: false, isAppBundle: true, status: .notRegistered))
        XCTAssertEqual(MacConfigStore.autoStartAction(enable: true, status: .notRegistered), .register)
        XCTAssertEqual(MacConfigStore.autoStartAction(enable: true, status: .requiresApproval), .none)
        XCTAssertEqual(MacConfigStore.autoStartAction(enable: false, status: .enabled), .unregister)
        XCTAssertEqual(MacConfigStore.autoStartAction(enable: false, status: .notRegistered), .none)
        XCTAssertNil(MacConfigStore.autoStartNotice(enable: true, status: .enabled))
        XCTAssertNil(MacConfigStore.autoStartNotice(enable: false, status: .notRegistered))
        XCTAssertNotNil(MacConfigStore.autoStartNotice(enable: true, status: .requiresApproval))
        XCTAssertNotNil(MacConfigStore.autoStartNotice(enable: true, status: .notRegistered))
        XCTAssertNotNil(MacConfigStore.autoStartNotice(enable: false, status: .enabled))
    }

    func testHotkeyCaptureOutcome() {
        XCTAssertEqual(HotkeyCaptureOutcome.resolve(keyCode: UInt16(kVK_Escape), flags: []), .dismiss)
        XCTAssertEqual(HotkeyCaptureOutcome.resolve(keyCode: UInt16(kVK_Escape), flags: .capsLock), .dismiss)
        XCTAssertEqual(HotkeyCaptureOutcome.resolve(keyCode: 0x7F, flags: .control), .ignore)
        XCTAssertEqual(
            HotkeyCaptureOutcome.resolve(keyCode: UInt16(kVK_LeftArrow), flags: [.control, .numericPad, .function]),
            .capture(HotkeyComboModel(ctrl: true, alt: false, shift: false, win_cmd: false, key_code: 0x25))
        )
    }

    func testEveryMappedKeyHasAReadableName() {
        for code in UInt16(0)...127 where MacKeycode.isMappedKey(code) {
            let combo = HotkeyComboModel(ctrl: true, alt: false, shift: false, win_cmd: false, key_code: MacKeycode.toPortableVK(code))
            XCTAssertFalse(combo.displayText.contains("0x"), "\(code): \(combo.displayText)")
        }
    }

    func testOnlyKeyEditingSheetsSuspendTyping() {
        let suspending: [ActiveSheetKind] = [
            .customKeymap, .captureSwitchHotkey, .captureConvertHotkey, .captureUndoHotkey, .captureConvertSelectionHotkey,
        ]
        let typing: [ActiveSheetKind] = [.macros, .converter, .sandbox, .extras, .userDict]
        XCTAssertTrue(suspending.allSatisfy(\.suspendsTyping))
        XCTAssertFalse(typing.contains(where: \.suspendsTyping))
    }

    func testClipboardIsOnlyReadForClipboardMacros() {
        var config = MSKeyConfig()
        config.macros = [MacroItem(shortcut: "cb", expansion: "[{clipboard}]")]
        let engine = RustEngine()
        engine.setConfig(config)
        XCTAssertTrue(engine.needsClipboard(for: 32, config: config))
        XCTAssertFalse(engine.needsClipboard(for: 97, config: config))
        config.macros[0].enabled = false
        XCTAssertFalse(engine.needsClipboard(for: 32, config: config))
        XCTAssertFalse(engine.needsClipboard(for: 32, config: nil))
    }

    func testAutomaticUpdateCheckWaitsForNetwork() {
        let automatic = UpdateChecker.checkConfiguration(manual: false)
        let manual = UpdateChecker.checkConfiguration(manual: true)
        XCTAssertTrue(automatic.waitsForConnectivity)
        XCTAssertGreaterThan(automatic.timeoutIntervalForResource, manual.timeoutIntervalForResource)
        XCTAssertFalse(manual.waitsForConnectivity)
    }

    @MainActor
    func testRestartAllowsTerminationOfModalWindows() {
        let window = NSWindow(contentRect: .zero, styleMask: .titled, backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        XCTAssertTrue(window.preventsApplicationTerminationWhenModal)
        UpdateChecker.allowTerminationWithOpenSheets(in: [window])
        XCTAssertFalse(window.preventsApplicationTerminationWhenModal)
    }
}
