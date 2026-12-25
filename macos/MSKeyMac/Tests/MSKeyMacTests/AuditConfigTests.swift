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
            XCTAssertNotNil(String(data: try Data(contentsOf: shared), encoding: .utf8))
            XCTAssertEqual(try storedBase()?.beep_on_switch, loaded.beep_on_switch)
            try FileManager.default.removeItem(at: MacConfigStore.syncBaseFile(of: local))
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

    func testSaveNeverReplacesAConfigItCannotRead() throws {
        var config = MSKeyConfig()
        config.macros = [macro("vn")]
        MacConfigStore.save(config, to: local)
        let stored = try Data(contentsOf: local)
        let denied = ConfigFileAccess(read: { _ in throw CocoaError(.fileReadNoPermission) })
        let failure = MacConfigStore.save(MSKeyConfig(), to: local, lastKnown: nil, files: denied)
        XCTAssertEqual(failure?.path, local.path)
        XCTAssertEqual(try Data(contentsOf: local), stored)
    }

    func testStoredHotkeysAreRepairedOnLoad() throws {
        var config = MSKeyConfig()
        config.undoLastWordHotkey = HotkeyComboModel(ctrl: false, alt: false, shift: true, key_code: 0x41)
        config.switch_preset = .ctrlShift
        config.custom_switch_hotkey = config.clipboard_convert_hotkey
        try JSONEncoder().encode(config).write(to: local)
        let loaded = MacConfigStore.load(from: local)
        XCTAssertEqual(loaded.undoLastWordHotkey, MSKeyConfig().undoLastWordHotkey)
        XCTAssertEqual(loaded.custom_switch_hotkey, MSKeyConfig().custom_switch_hotkey)
    }

    func testDisabledMacrosSurviveTheTextFormat() {
        var config = MSKeyConfig()
        config.macros = [macro("vn"), MacroItem(shortcut: "hn", expansion: "Hà Nội", enabled: false)]
        let text = RustEngine.formatMacroText(config: config)
        XCTAssertTrue(text.contains("#off hn:Hà Nội"), text)
        XCTAssertEqual(RustEngine.parseMacroText(text), config.macros)
    }

    func testMacroAfterADotStaysAsTyped() {
        var config = MSKeyConfig()
        config.macros = [macro("vn", "Việt Nam")]
        for (typed, expands) in [("vn", true), ("a.vn", false)] {
            let engine = RustEngine()
            engine.setConfig(config)
            for scalar in typed.unicodeScalars { _ = engine.processKey(scalar: scalar.value) }
            XCTAssertEqual(engine.processKey(scalar: 32).text.contains("Việt Nam"), expands, typed)
        }
    }

    func testChangeSavedWhileSyncFileIsUnreadableIsPushedLater() throws {
        var config = syncedConfig()
        MacConfigStore.save(config, to: local)
        let healthy = try Data(contentsOf: shared)

        try Data("partial".utf8).write(to: shared)
        config.input_method = .vni
        MacConfigStore.save(config, to: local)
        XCTAssertEqual(try storedBase()?.input_method, .telex)

        try healthy.write(to: shared)
        config.modern_tone = false
        MacConfigStore.save(config, to: local)
        let pushed = try XCTUnwrap(MacConfigStore.importJSON(from: shared))
        XCTAssertEqual(pushed.input_method, .vni)
        XCTAssertFalse(pushed.modern_tone)
        XCTAssertEqual(try storedBase()?.input_method, .vni)
        XCTAssertEqual(try storedBase()?.modern_tone, false)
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
        try writeLegacyBase(config)
        config.syncConfigPath = ""
        MacConfigStore.save(config, to: local)
        XCTAssertFalse(FileManager.default.fileExists(atPath: MacConfigStore.legacySyncBaseFile(of: local).path))
        config.input_method = .vni
        MacConfigStore.save(config, to: local)
        XCTAssertEqual(MacConfigStore.importJSON(from: shared)?.input_method, .telex)
        XCTAssertEqual(MacConfigStore.load(from: local).input_method, .vni)
    }

    private func storedBase() throws -> MSKeyConfig? {
        RustEngine.loadConfig(String(decoding: try Data(contentsOf: MacConfigStore.syncBaseFile(of: local)), as: UTF8.self))
    }

    private func writeLegacyBase(_ config: MSKeyConfig) throws {
        try JSONEncoder().encode(config).write(to: MacConfigStore.legacySyncBaseFile(of: local))
    }

    private func writeShared(_ config: MSKeyConfig, newer: Bool = true) throws {
        try JSONEncoder().encode(config).write(to: shared)
        try FileManager.default.setAttributes(
            [.modificationDate: Date().addingTimeInterval(newer ? 60 : -60)], ofItemAtPath: shared.path
        )
    }

    private func macro(_ shortcut: String, _ expansion: String = "x") -> MacroItem {
        MacroItem(shortcut: shortcut, expansion: expansion, enabled: true)
    }

    func testSyncBaseUsesTheSharedFileName() {
        XCTAssertEqual(MacConfigStore.syncBaseFile(of: local).lastPathComponent, "config.synced.json")
        XCTAssertEqual(MacConfigStore.legacySyncBaseFile(of: local).lastPathComponent, "config.json.sync-base")
    }

    func testLegacySyncBaseKeepsUnpushedEditsOnFirstLoad() throws {
        for newer in [true, false] {
            var base = syncedConfig()
            base.macros = [macro("vn"), macro("neverpushed")]
            try writeLegacyBase(base)
            var mine = base
            mine.input_method = .vni
            mine.macros.append(macro("mine"))
            try JSONEncoder().encode(mine).write(to: local)
            var remote = base
            remote.syncConfigPath = ""
            remote.spelling_check.toggle()
            remote.macros = [macro("vn"), macro("theirs")]
            try writeShared(remote, newer: newer)

            let loaded = MacConfigStore.load(from: local)
            XCTAssertEqual(loaded.input_method, .vni)
            XCTAssertEqual(loaded.spelling_check, remote.spelling_check)
            XCTAssertEqual(Set(loaded.macros.map(\.shortcut)), ["vn", "neverpushed", "mine", "theirs"])
            XCTAssertEqual(loaded.syncConfigPath, shared.path)
            XCTAssertFalse(FileManager.default.fileExists(atPath: MacConfigStore.legacySyncBaseFile(of: local).path))

            MacConfigStore.save(loaded, to: local, lastKnown: loaded)
            let pushed = try XCTUnwrap(MacConfigStore.importJSON(from: shared))
            XCTAssertEqual(pushed.input_method, .vni)
            XCTAssertEqual(Set(pushed.macros.map(\.shortcut)), ["vn", "neverpushed", "mine", "theirs"])
            try FileManager.default.removeItem(at: MacConfigStore.syncBaseFile(of: local))
        }
    }

    func testLegacySyncBaseIsPushedOnFirstSave() throws {
        let base = syncedConfig()
        try writeLegacyBase(base)
        var mine = base
        mine.input_method = .vni
        try JSONEncoder().encode(mine).write(to: local)
        var remote = base
        remote.modern_tone.toggle()
        try writeShared(remote)

        MacConfigStore.save(mine, to: local)
        let pushed = try XCTUnwrap(MacConfigStore.importJSON(from: shared))
        XCTAssertEqual(pushed.input_method, .vni)
        XCTAssertEqual(pushed.modern_tone, remote.modern_tone)
        XCTAssertFalse(FileManager.default.fileExists(atPath: MacConfigStore.legacySyncBaseFile(of: local).path))
    }

    func testLegacySyncBaseWaitsWhileTheSyncFileIsMissing() throws {
        try writeLegacyBase(syncedConfig())
        var mine = syncedConfig()
        mine.input_method = .vni
        try JSONEncoder().encode(mine).write(to: local)
        XCTAssertEqual(MacConfigStore.load(from: local).input_method, .vni)
        XCTAssertEqual(try storedBase()?.input_method, .telex)
        XCTAssertFalse(FileManager.default.fileExists(atPath: MacConfigStore.legacySyncBaseFile(of: local).path))
        try writeShared(MSKeyConfig())
        XCTAssertEqual(MacConfigStore.load(from: local).input_method, .vni)
    }

    func testLegacySyncBaseOfAnotherSyncFileOrBesideANewBaseIsDropped() throws {
        var other = syncedConfig()
        other.syncConfigPath = dir.appendingPathComponent("other.json").path
        try writeLegacyBase(other)
        try JSONEncoder().encode(syncedConfig()).write(to: local)
        _ = MacConfigStore.load(from: local)
        XCTAssertFalse(FileManager.default.fileExists(atPath: MacConfigStore.legacySyncBaseFile(of: local).path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: MacConfigStore.syncBaseFile(of: local).path))

        var current = syncedConfig()
        current.input_method = .vni
        try JSONEncoder().encode(current).write(to: MacConfigStore.syncBaseFile(of: local))
        try writeLegacyBase(syncedConfig())
        _ = MacConfigStore.load(from: local)
        XCTAssertEqual(try storedBase()?.input_method, .vni)
        XCTAssertFalse(FileManager.default.fileExists(atPath: MacConfigStore.legacySyncBaseFile(of: local).path))
    }

    func testDeletingAMacroIsNotUndoneBySync() throws {
        var config = syncedConfig()
        config.macros = [macro("a"), macro("b")]
        MacConfigStore.save(config, to: local)
        config.macros.removeFirst()
        MacConfigStore.save(config, to: local)
        XCTAssertEqual(MacConfigStore.importJSON(from: shared)?.macros.map(\.shortcut), ["b"])
        XCTAssertEqual(MacConfigStore.load(from: local).macros.map(\.shortcut), ["b"])
    }

    func testForeignJSONIsNeverOverwrittenBySaving() throws {
        for foreign in [#"{"name":"demo"}"#, "{}", "partial"] {
            try Data(foreign.utf8).write(to: shared)
            let failure = MacConfigStore.save(syncedConfig(), to: local)
            XCTAssertEqual(failure?.path, shared.path, foreign)
            XCTAssertEqual(failure?.savedLocally, true, foreign)
            XCTAssertEqual(RustEngine.decodeConfig(MacConfigStore.readText(from: local)), syncedConfig(), foreign)
            XCTAssertEqual(String(decoding: try Data(contentsOf: shared), as: UTF8.self), foreign)
        }
    }

    func testSavingKeepsEditsMadeOutsideTheApp() throws {
        var opened = MSKeyConfig()
        opened.macros = [macro("vn")]
        MacConfigStore.save(opened, to: local)
        var outside = opened
        outside.macros.append(macro("cli"))
        outside.modern_tone.toggle()
        MacConfigStore.save(outside, to: local)

        var mine = opened
        mine.vietnamese_enabled.toggle()
        MacConfigStore.save(mine, to: local, lastKnown: opened)
        var stored = MacConfigStore.load(from: local)
        XCTAssertEqual(stored.macros.map(\.shortcut), ["vn", "cli"])
        XCTAssertEqual(stored.modern_tone, outside.modern_tone)
        XCTAssertEqual(stored.vietnamese_enabled, mine.vietnamese_enabled)

        let before = mine
        mine.macros = []
        MacConfigStore.save(mine, to: local, lastKnown: before)
        stored = MacConfigStore.load(from: local)
        XCTAssertEqual(stored.macros.map(\.shortcut), ["cli"])
    }

    private let machineKeys = ["vietnamese_enabled", "run_as_admin", "auto_start"]

    private func fields(of url: URL) throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    }

    private func machineValues(_ config: MSKeyConfig) -> [Bool] {
        [config.vietnamese_enabled, config.run_as_admin, config.auto_start]
    }

    func testMachineSettingsStayOutOfTheSharedFile() throws {
        var config = syncedConfig()
        config.vietnamese_enabled = false
        config.run_as_admin = true
        config.auto_start = false
        XCTAssertNil(MacConfigStore.save(config, to: local))
        let pushed = try fields(of: shared)
        XCTAssertEqual(pushed["input_method"] as? String, "Telex")
        XCTAssertTrue(machineKeys.allSatisfy { pushed[$0] == nil })
        XCTAssertEqual(machineValues(MacConfigStore.load(from: local)), [false, true, false])
    }

    func testMachineSettingsWrittenByAnOlderVersionAreLeftAlone() throws {
        var config = syncedConfig()
        MacConfigStore.save(config, to: local)
        try writeShared(MSKeyConfig())
        config.vietnamese_enabled = false
        config.run_as_admin = true
        config.auto_start = false
        config.input_method = .vni
        MacConfigStore.save(config, to: local)
        let pushed = try fields(of: shared)
        XCTAssertEqual(pushed["input_method"] as? String, "Vni")
        XCTAssertEqual(machineKeys.map { pushed[$0] as? Bool }, [true, false, true])
    }

    func testLoadingKeepsTheMachineSettingsOfThisMac() throws {
        for hasBase in [true, false] {
            var mine = syncedConfig()
            mine.vietnamese_enabled = false
            mine.run_as_admin = true
            mine.auto_start = false
            MacConfigStore.save(mine, to: local)
            if !hasBase {
                try FileManager.default.removeItem(at: MacConfigStore.syncBaseFile(of: local))
            }
            var remote = MSKeyConfig()
            remote.input_method = .vni
            try writeShared(remote)
            let loaded = MacConfigStore.load(from: local)
            XCTAssertEqual(loaded.input_method, .vni, "base: \(hasBase)")
            XCTAssertEqual(machineValues(loaded), [false, true, false], "base: \(hasBase)")
            try FileManager.default.removeItem(at: shared)
        }
    }

    func testAdoptingASyncFileKeepsTheMachineSettingsOfThisMac() throws {
        var current = MSKeyConfig()
        current.vietnamese_enabled = false
        current.run_as_admin = true
        current.auto_start = false
        var remote = MSKeyConfig()
        remote.input_method = .vni
        try writeShared(remote)
        let adopted = try XCTUnwrap(MacConfigStore.adoptSyncFile(at: shared, current: current))
        XCTAssertEqual(adopted.input_method, .vni)
        XCTAssertEqual(machineValues(adopted), [false, true, false])
    }

    private func holdConfigLock(until release: DispatchSemaphore) -> DispatchSemaphore {
        let path = local.path
        let held = DispatchSemaphore(value: 0)
        let done = DispatchSemaphore(value: 0)
        Thread.detachNewThread {
            RustEngine.withConfigLock(at: path) {
                held.signal()
                release.wait()
            }
            done.signal()
        }
        held.wait()
        return done
    }

    func testSavingWaitsForTheConfigLockButNotForever() throws {
        let release = DispatchSemaphore(value: 0)
        let done = holdConfigLock(until: release)
        let started = ProcessInfo.processInfo.systemUptime
        XCTAssertNil(MacConfigStore.save(MSKeyConfig(), to: local))
        let waited = ProcessInfo.processInfo.systemUptime - started
        XCTAssertEqual(done.wait(timeout: .now()), .timedOut, "the other holder must still own the lock")
        release.signal()
        done.wait()
        XCTAssertGreaterThanOrEqual(waited, 0.19)
        XCTAssertNotNil(RustEngine.decodeConfig(MacConfigStore.readText(from: local)))
    }

    func testLoadingAlsoWaitsForTheConfigLock() throws {
        MacConfigStore.save(MSKeyConfig(), to: local)
        let release = DispatchSemaphore(value: 0)
        let done = holdConfigLock(until: release)
        let started = ProcessInfo.processInfo.systemUptime
        _ = MacConfigStore.load(from: local)
        let waited = ProcessInfo.processInfo.systemUptime - started
        release.signal()
        done.wait()
        XCTAssertGreaterThanOrEqual(waited, 0.19)
    }

    func testTwoWritersKeepEachOthersEdits() throws {
        for attempt in 0..<20 {
            let file = dir.appendingPathComponent("writers-\(attempt).json")
            let opened = MSKeyConfig()
            MacConfigStore.save(opened, to: file)
            let slowest = Slowest()
            DispatchQueue.concurrentPerform(iterations: 2) { writer in
                var known = opened
                for round in 0..<5 {
                    var next = known
                    next.macros.append(MacroItem(shortcut: "w\(writer)r\(round)", expansion: "x"))
                    slowest.measure { MacConfigStore.save(next, to: file, lastKnown: known) }
                    known = next
                }
            }
            guard slowest.seconds < 0.19 else { continue }
            XCTAssertEqual(MacConfigStore.load(from: file).macros.count, 10)
            return
        }
        throw XCTSkip("the disk was too slow for the lock to exclude the other writer")
    }

    private final class Slowest: @unchecked Sendable {
        private let lock = NSLock()
        private(set) var seconds: TimeInterval = 0

        func measure(_ work: () -> Void) {
            let started = ProcessInfo.processInfo.systemUptime
            work()
            let elapsed = ProcessInfo.processInfo.systemUptime - started
            lock.lock()
            seconds = max(seconds, elapsed)
            lock.unlock()
        }
    }

    func testABackupThatFailsStopsTheBrokenFileFromBeingReplaced() throws {
        struct DiskFull: LocalizedError { var errorDescription: String? { "Ổ đĩa đã đầy." } }
        let broken = Data("{ broken".utf8)
        try broken.write(to: local)
        let full = ConfigFileAccess(backUp: { _, _ in throw DiskFull() })
        XCTAssertEqual(MacConfigStore.load(from: local, files: full), MSKeyConfig())
        let failure = try XCTUnwrap(MacConfigStore.save(MSKeyConfig(), to: local, lastKnown: nil, files: full))
        XCTAssertEqual(failure.path, local.path)
        XCTAssertTrue(failure.reason.contains("Ổ đĩa đã đầy."), failure.reason)
        XCTAssertFalse(failure.savedLocally)
        XCTAssertEqual(try Data(contentsOf: local), broken)
        XCTAssertNil(MacConfigStore.save(MSKeyConfig(), to: local))
        XCTAssertNotNil(RustEngine.decodeConfig(MacConfigStore.readText(from: local)))
    }

    func testLoadingASyncedConfigDoesNotReplaceAFileItCannotBackUp() throws {
        struct DiskFull: Error {}
        let raw = #"{"charset":"FromTheFuture","sync_config_path":"\#(shared.path)"}"#
        try Data(raw.utf8).write(to: local)
        var remote = MSKeyConfig()
        remote.input_method = .vni
        try writeShared(remote)
        let files = ConfigFileAccess(backUp: { _, _ in throw DiskFull() })
        XCTAssertEqual(MacConfigStore.load(from: local, files: files).syncConfigPath, shared.path)
        XCTAssertEqual(try Data(contentsOf: local), Data(raw.utf8))
    }

    func testTwoBrokenFilesInTheSameSecondAreBothBackedUp() throws {
        for text in ["{ one", "{ two", "{ three"] {
            try Data(text.utf8).write(to: local)
            XCTAssertNil(MacConfigStore.save(MSKeyConfig(), to: local))
        }
        let copies = try FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil)
            .filter { $0.lastPathComponent.hasPrefix("config.json.unreadable-") }
        XCTAssertEqual(
            Set(try copies.map { String(decoding: try Data(contentsOf: $0), as: UTF8.self) }), ["{ one", "{ two", "{ three"]
        )
    }

    func testAFailedPushIsReportedAsSavedOnThisMacOnly() throws {
        var config = syncedConfig()
        XCTAssertNil(MacConfigStore.save(config, to: local))
        let healthy = try Data(contentsOf: shared)
        try Data("partial".utf8).write(to: shared)
        config.input_method = .vni
        let failure = try XCTUnwrap(MacConfigStore.save(config, to: local))
        XCTAssertTrue(failure.savedLocally)
        XCTAssertEqual(failure.path, shared.path)
        XCTAssertEqual(RustEngine.decodeConfig(MacConfigStore.readText(from: local))?.input_method, .vni)
        try healthy.write(to: shared)
        XCTAssertNil(MacConfigStore.save(config, to: local))
    }

    func testSavingKeepsUnknownFieldsAndSetsAsideAnInvalidFileOnce() throws {
        var object = try XCTUnwrap(
            JSONSerialization.jsonObject(with: JSONEncoder().encode(MSKeyConfig())) as? [String: Any]
        )
        object["future_option"] = 7
        try JSONSerialization.data(withJSONObject: object).write(to: local)
        XCTAssertNil(MacConfigStore.save(MSKeyConfig(), to: local))
        let kept = try JSONSerialization.jsonObject(with: Data(contentsOf: local)) as? [String: Any]
        XCTAssertEqual(kept?["future_option"] as? Int, 7)

        try Data("{ broken".utf8).write(to: local)
        XCTAssertEqual(MacConfigStore.load(from: local), MSKeyConfig())
        XCTAssertNil(MacConfigStore.save(MSKeyConfig(), to: local))
        let copies = try FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil)
            .filter { $0.lastPathComponent.hasPrefix("config.json.unreadable-") }
        XCTAssertEqual(copies.count, 1)
        XCTAssertEqual(try Data(contentsOf: XCTUnwrap(copies.first)), Data("{ broken".utf8))
        XCTAssertNotNil(RustEngine.decodeConfig(MacConfigStore.readText(from: local)))
    }

    func testLoadingRepairsHotkeysThroughTheCore() throws {
        let bare = HotkeyComboModel(ctrl: false, alt: false, shift: true, win_cmd: false, key_code: 0x41)
        let clash = HotkeyComboModel(ctrl: true, alt: false, shift: true, win_cmd: false, key_code: 0x75)
        var config = MSKeyConfig()
        config.undoLastWordHotkey = bare
        config.custom_switch_hotkey = clash
        config.clipboard_convert_hotkey = clash
        let data = Data([0xEF, 0xBB, 0xBF]) + (try JSONEncoder().encode(config))
        try data.write(to: local)
        let loaded = MacConfigStore.load(from: local)
        XCTAssertEqual(loaded.undoLastWordHotkey, MSKeyConfig().undoLastWordHotkey)
        XCTAssertEqual(loaded.custom_switch_hotkey, MSKeyConfig().custom_switch_hotkey)
        XCTAssertEqual(loaded.clipboard_convert_hotkey, clash)
        XCTAssertEqual(MacConfigStore.importJSON(from: local)?.undoLastWordHotkey, MSKeyConfig().undoLastWordHotkey)
        XCTAssertFalse(try FileManager.default.contentsOfDirectory(atPath: dir.path).contains { $0.contains("unreadable") })
    }

    func testDictionaryTextDropsAByteOrderMark() {
        XCTAssertEqual(MacConfigStore.parseUserDictText("\u{FEFF}Swinburne\n# x\n"), ["Swinburne"])
        XCTAssertEqual(MacConfigStore.parseUserDictText("\u{FEFF}# MS Key\nAnthropic"), ["Anthropic"])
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
        XCTAssertTrue(config.hasCustomProfile(named: "CủA TôI"))
        XCTAssertFalse(config.hasCustomProfile(named: "CỦA TÔI"))
        XCTAssertFalse(config.hasCustomProfile(named: "Lập trình"))
        config.profiles.append(config.snapshotProfile(named: "Lập trình"))
        XCTAssertTrue(config.hasCustomProfile(named: "lập trình"))
    }

    func testStoredProfilesMatchLikeTheCore() throws {
        var config = MSKeyConfig()
        for name in ["SOẠN THẢO", "LậP TRìNH", "e\u{302}", "ê"] {
            config.profiles.append(config.snapshotProfile(named: name))
        }
        config.profiles[0].spellingCheck = false
        config.activeProfile = "SOẠN THẢO"
        XCTAssertEqual(
            config.allProfileNames().map { Array($0.unicodeScalars) },
            (MSKeyConfig.builtinProfileNames + ["SOẠN THẢO", "e\u{302}", "ê"]).map { Array($0.unicodeScalars) }
        )
        XCTAssertTrue(config.hasCustomProfile(named: "SOẠN THẢO"))
        XCTAssertFalse(config.hasCustomProfile(named: "Soạn thảo"))
        XCTAssertEqual(SettingsChoice.profile.selection(in: config), "SOẠN THẢO")

        let engine = RustEngine()
        engine.setConfig(config)
        XCTAssertTrue(engine.applyProfile("SOẠN THẢO"))
        XCTAssertEqual(RustEngine.decodeConfig(engine.getConfigJSON())?.spelling_check, false)
        XCTAssertFalse(config.saveCurrentAsProfile("SOẠN THẢO"))
    }

    func testQuickConvertTargetsTheConfiguredCharsetOrUnicode() {
        XCTAssertEqual(ConvertEncodingKind.quickTarget(detected: .unicode, configured: .unicode), .unicode)
        XCTAssertEqual(ConvertEncodingKind.quickTarget(detected: .tcvn3, configured: .unicode), .unicode)
        XCTAssertEqual(ConvertEncodingKind.quickTarget(detected: .unicode, configured: .tcvn3), .tcvn3)
        XCTAssertEqual(ConvertEncodingKind.quickTarget(detected: .tcvn3, configured: .tcvn3), .unicode)
        XCTAssertEqual(ConvertEncodingKind.quickTarget(detected: .viqr, configured: .vniWindows), .vniWindows)
        let text = "Cộng hoà xã hội chủ nghĩa Việt Nam"
        for charset in [CharsetKind.tcvn3, .vniWindows, .unicodeComposite] {
            let encoded = MSKeyStore.quickConverted(text, charset: charset)
            XCTAssertNotEqual(Array(encoded.unicodeScalars), Array(text.unicodeScalars), charset.rawValue)
            XCTAssertEqual(
                Array(MSKeyStore.quickConverted(encoded, charset: charset).unicodeScalars), Array(text.unicodeScalars),
                charset.rawValue
            )
        }
    }

    func testClockOffsetIsSentOnlyWhenItChanges() {
        let engine = RustEngine()
        let now = TimeZone.current.secondsFromGMT()
        XCTAssertFalse(engine.syncClockOffset(now))
        XCTAssertTrue(engine.syncClockOffset(now + 3600))
        XCTAssertFalse(engine.syncClockOffset(now + 3600))
        XCTAssertTrue(engine.syncClockOffset(now))
    }

    func testAutoStartDecisions() {
        XCTAssertTrue(MacConfigStore.shouldRegisterAtLaunch(autoStart: true, isAppBundle: true, status: .notFound))
        XCTAssertFalse(MacConfigStore.shouldRegisterAtLaunch(autoStart: true, isAppBundle: false, status: .notFound))
        XCTAssertFalse(MacConfigStore.shouldRegisterAtLaunch(autoStart: false, isAppBundle: true, status: .notFound))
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

    func testCaptureRefusesBareAndTakenCombinations() {
        let config = MSKeyConfig()
        let bare = HotkeyComboModel(ctrl: false, alt: false, shift: true, key_code: 0x41)
        XCTAssertEqual(
            HotkeyCaptureOutcome.refusal(of: bare, for: .undoHotkey, in: config),
            "Tổ hợp phải có Control, Option hoặc Command. Riêng F1–F24 dùng được một mình."
        )
        let f24 = HotkeyComboModel(ctrl: false, alt: false, shift: false, key_code: 0x87)
        XCTAssertEqual(f24.displayText, "F24")
        XCTAssertEqual(HotkeyComboModel(shift: false, key_code: 0x2D).displayText, "Ctrl + Insert")
        XCTAssertEqual(HotkeyComboModel(shift: false, key_code: 0x5D).displayText, "Ctrl + Menu")
        XCTAssertNil(HotkeyCaptureOutcome.refusal(of: f24, for: .undoHotkey, in: config))
        XCTAssertNotNil(HotkeyCaptureOutcome.refusal(of: HotkeyComboModel(key_code: 0), for: .undoHotkey, in: config))

        XCTAssertEqual(
            HotkeyCaptureOutcome.refusal(of: config.clipboard_convert_hotkey, for: .undoHotkey, in: config),
            "Tổ hợp Ctrl + Shift + F6 đang được dùng cho “Chuyển mã”. Hãy chọn tổ hợp khác."
        )
        XCTAssertNil(HotkeyCaptureOutcome.refusal(of: config.clipboard_convert_hotkey, for: .convertHotkey, in: config))
        XCTAssertEqual(
            config.hotkeyRefusal(for: .switchLanguage, combo: config.convertSelectionHotkey),
            "Tổ hợp Ctrl + Shift + F7 đang được dùng cho “Chuyển đổi vùng chọn”. Hãy chọn tổ hợp khác."
        )
        XCTAssertEqual(
            config.hotkeyRefusal(for: .switchLanguage, combo: config.undoLastWordHotkey),
            "Tổ hợp Ctrl + Shift + Z đang được dùng cho “Hoàn tác từ vừa gõ”. Hãy chọn tổ hợp khác."
        )
    }

    func testTheSwitchPresetCountsAsATakenCombination() {
        let altZ = HotkeyComboModel(ctrl: false, alt: true, shift: false, key_code: 0x5A)
        let ctrlSpace = HotkeyComboModel(ctrl: true, alt: false, shift: false, key_code: 0x20)
        var config = MSKeyConfig()
        for (preset, taken) in [(SwitchPresetKind.altZ, altZ), (.ctrlSpace, ctrlSpace), (.custom, config.custom_switch_hotkey)] {
            config.switch_preset = preset
            XCTAssertEqual(
                config.hotkeyRefusal(for: .undoLastWord, combo: taken),
                "Tổ hợp \(taken.displayText) đang được dùng cho “Chuyển Việt/Anh”. Hãy chọn tổ hợp khác."
            )
        }
        for preset in [SwitchPresetKind.ctrlShift, .shiftShift] {
            config.switch_preset = preset
            XCTAssertNil(config.activeHotkey(for: .switchLanguage))
            XCTAssertNil(config.hotkeyRefusal(for: .undoLastWord, combo: config.custom_switch_hotkey))
        }
    }

    func testChoosingACollidingSwitchPresetIsRefused() {
        var config = MSKeyConfig()
        XCTAssertTrue(SwitchPresetKind.allCases.allSatisfy { config.switchPresetRefusal($0) == nil })
        config.clipboard_convert_hotkey = HotkeyComboModel(ctrl: false, alt: true, shift: false, key_code: 0x5A)
        config.undoLastWordHotkey = HotkeyComboModel(ctrl: true, alt: false, shift: false, key_code: 0x20)
        config.convertSelectionHotkey = config.custom_switch_hotkey
        XCTAssertEqual(
            config.switchPresetRefusal(.altZ),
            "Tổ hợp Option + Z đang được dùng cho “Chuyển mã”. Hãy chọn tổ hợp khác."
        )
        XCTAssertNotNil(config.switchPresetRefusal(.ctrlSpace))
        XCTAssertEqual(
            RustEngine.switchPresetRefusal(config: config, preset: .altZ, shown: ""),
            "Tổ hợp này đang được dùng cho “Chuyển mã”. Hãy chọn tổ hợp khác."
        )
        XCTAssertNotNil(config.switchPresetRefusal(.custom))
        XCTAssertNil(config.switchPresetRefusal(.ctrlShift))
        XCTAssertNil(config.switchPresetRefusal(.shiftShift))
    }

    func testCapturedHotkeyIsStoredForItsAction() {
        let combo = HotkeyComboModel(ctrl: true, alt: true, shift: true, key_code: 0x51)
        for target in [HotkeyCaptureTarget.switchHotkey, .convertHotkey, .undoHotkey, .convertSelectionHotkey] {
            var config = MSKeyConfig()
            config.switch_preset = .altZ
            config.setHotkey(combo, for: target.action)
            XCTAssertEqual(config.storedHotkey(for: target.action), combo)
            XCTAssertEqual(HotkeyAction.allCases.filter { config.storedHotkey(for: $0) == combo }.count, 1)
            XCTAssertEqual(config.switch_preset, target.action == .switchLanguage ? .custom : .altZ)
        }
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
        let typing: [ActiveSheetKind] = [.macros, .converter, .userDict, .addMacro, .saveProfile, .confirmReset]
        XCTAssertTrue(suspending.allSatisfy(\.suspendsTyping))
        XCTAssertFalse(typing.contains(where: \.suspendsTyping))
    }

    func testClipboardIsOnlyReadForClipboardMacros() {
        var config = MSKeyConfig()
        config.macros = [MacroItem(shortcut: "cb", expansion: "[{clipboard}]")]
        let engine = RustEngine()
        engine.setConfig(config)
        func type(_ word: String) {
            engine.resetAll()
            for scalar in word.unicodeScalars { _ = engine.processKey(scalar: scalar.value) }
        }
        XCTAssertFalse(engine.needsClipboard(for: 32))
        type("ab")
        XCTAssertFalse(engine.needsClipboard(for: 32))
        type("cb")
        XCTAssertTrue(engine.needsClipboard(for: 32))
        XCTAssertFalse(engine.needsClipboard(for: 97))
        type("CB")
        XCTAssertTrue(engine.needsClipboard(for: 32))
        config.macros[0].enabled = false
        engine.setConfig(config)
        type("cb")
        XCTAssertFalse(engine.needsClipboard(for: 32))
    }

    func testBackspaceStepsTheSentenceCapitalBack() {
        var config = MSKeyConfig()
        config.auto_capitalize_sentence = true
        for (typed, expected) in [
            ("abc.\u{8} xin", "abc xin"), ("abc. \u{8}com", "abc.com"),
            ("xong. \u{8}\u{8}a", "xonga"), ("abc. \u{8} xin", "abc. Xin"), ("abc. xin", "abc. Xin"),
        ] {
            let engine = RustEngine()
            engine.setConfig(config)
            var text = String.UnicodeScalarView()
            for scalar in typed.unicodeScalars {
                let act = scalar == "\u{8}" ? engine.processBackspace() : engine.processKey(scalar: scalar.value)
                if act.replace {
                    text.removeLast(act.backspaces)
                    text.append(contentsOf: act.text.unicodeScalars)
                } else if scalar == "\u{8}" {
                    text.removeLast()
                } else {
                    text.append(scalar)
                }
            }
            XCTAssertEqual(String(text), expected)
        }
    }

    func testMacroLookupPrefersTheExactShortcut() {
        var macros = [macro("VN"), macro("vn"), macro("Đc")]
        XCTAssertEqual(MacroItem.findTyped("vn", in: macros), 1)
        XCTAssertEqual(MacroItem.findTyped("Vn", in: macros), 0)
        XCTAssertEqual(MacroItem.findTyped("đC", in: macros), 2)
        XCTAssertNil(MacroItem.findTyped("dc", in: macros))

        macros[2].enabled = false
        XCTAssertNil(MacroItem.store(shortcut: "ĐC", expansion: "được", in: &macros))
        XCTAssertEqual(macros[2], MacroItem(shortcut: "Đc", expansion: "được", enabled: true))
        XCTAssertEqual(macros.count, 3)
    }

    func testMacroShortcutsWithAWordDelimiterAreRefused() throws {
        var macros = [macro("old name")]
        for (shortcut, shown) in [("a@b", "“@”"), ("a b", "khoảng trắng"), ("v.n", "“.”")] {
            let reason = try XCTUnwrap(MacroItem.store(shortcut: shortcut, expansion: "x", in: &macros))
            XCTAssertTrue(reason.hasPrefix("Từ viết tắt không được chứa \(shown), vì ký tự này"), reason)
        }
        XCTAssertEqual(macros.count, 1)
        XCTAssertNil(MacroItem.store(shortcut: "old name", expansion: "y", in: &macros))
        XCTAssertNil(MacroItem.store(shortcut: "dc1", expansion: "địa chỉ", in: &macros))
        XCTAssertEqual(macros.map(\.expansion), ["y", "địa chỉ"])
    }

    func testImportedMacroTextIsMergedLikeOnTheOtherSystems() {
        let parsed = RustEngine.parseMacroText("\u{FEFF}vn:Việt Nam\nBRB:quay lại ngay\nnew:mới\na@b:x\n")
        XCTAssertEqual(parsed.first?.shortcut, "vn")
        var macros = [macro("vn", "cũ"), MacroItem(shortcut: "brb", expansion: "cũ", enabled: false)]
        XCTAssertEqual(MacroItem.merge(parsed, into: &macros), ["a@b"])
        XCTAssertEqual(macros, [
            macro("vn", "Việt Nam"),
            MacroItem(shortcut: "brb", expansion: "quay lại ngay", enabled: false),
            macro("new", "mới"),
        ])
        XCTAssertEqual(MacroItem.refusedNotice([]), "")
        XCTAssertTrue(MacroItem.refusedNotice(["a@b"]).hasSuffix("không bao giờ chạy: a@b"))
        XCTAssertTrue(MacroItem.refusedNotice((1...12).map { "a.\($0)" }).hasSuffix("a.10 … và 2 mục khác"))
    }

    func testAutomaticUpdateCheckWaitsForNetwork() {
        let automatic = UpdateChecker.checkConfiguration(manual: false)
        let manual = UpdateChecker.checkConfiguration(manual: true)
        XCTAssertTrue(automatic.waitsForConnectivity)
        XCTAssertGreaterThan(automatic.timeoutIntervalForResource, manual.timeoutIntervalForResource)
        XCTAssertFalse(manual.waitsForConnectivity)
    }

    @MainActor
    func testQuitClosesDialogsAndUnblocksWindowsBeforeTerminating() {
        let window = NSWindow(contentRect: .zero, styleMask: .titled, backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        var steps: [String] = []
        AppTermination.quit(
            dismissDialogs: { steps.append("dismiss") }, windows: [window],
            terminate: { steps.append(window.preventsApplicationTerminationWhenModal ? "blocked" : "terminate") }
        )
        XCTAssertEqual(steps, ["dismiss", "terminate"])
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
