import AppKit
import Foundation
import XCTest
@testable import MSKeyKit

final class TypingTraceTests: XCTestCase {
    private func makeDirectory() throws -> URL {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("mskey-trace-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }

    private func cleanUp(_ directory: URL) {
        TypingTrace.setEnabled(false, in: directory)
        try? FileManager.default.removeItem(at: directory)
    }

    private func permissions(of url: URL) throws -> Int? {
        let attributes = try FileManager.default.attributesOfItem(atPath: url.path)
        return (attributes[.posixPermissions] as? NSNumber)?.intValue
    }

    func testMarkerFileSwitchesTracingOnAndOff() throws {
        let directory = try makeDirectory()
        defer { cleanUp(directory) }
        let marker = directory.appendingPathComponent("trace-enabled")
        let elsewhere = directory.appendingPathComponent("elsewhere", isDirectory: true)

        TypingTrace.loadAtStartup(from: directory)
        XCTAssertFalse(TypingTrace.isEnabled)
        XCTAssertFalse(FileManager.default.fileExists(atPath: marker.path))

        XCTAssertTrue(TypingTrace.setEnabled(true, in: directory))
        XCTAssertTrue(TypingTrace.isEnabled)
        XCTAssertTrue(FileManager.default.fileExists(atPath: marker.path))
        XCTAssertEqual(try Data(contentsOf: marker).count, 0)

        TypingTrace.loadAtStartup(from: elsewhere)
        XCTAssertFalse(TypingTrace.isEnabled)
        XCTAssertTrue(FileManager.default.fileExists(atPath: marker.path))
        TypingTrace.loadAtStartup(from: directory)
        XCTAssertTrue(TypingTrace.isEnabled)

        XCTAssertTrue(TypingTrace.setEnabled(false, in: directory))
        XCTAssertFalse(TypingTrace.isEnabled)
        XCTAssertFalse(FileManager.default.fileExists(atPath: marker.path))
        TypingTrace.loadAtStartup(from: directory)
        XCTAssertFalse(TypingTrace.isEnabled)
    }

    func testSaveWritesRecordedEventsToAPrivateFile() throws {
        let directory = try makeDirectory()
        defer { cleanUp(directory) }
        let zone = try XCTUnwrap(TimeZone(secondsFromGMT: 7 * 3600))
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        let parts = DateComponents(year: 2026, month: 12, day: 9, hour: 10, minute: 11, second: 12)
        let moment = try XCTUnwrap(calendar.date(from: parts))

        TypingTrace.setEnabled(true, in: directory)
        TypingTrace.record("key", "kc=28 ch=\(TypingTrace.quoted("k", tail: 4)) dn -> eat")
        TypingTrace.record("out", "bs=1 text=\(TypingTrace.quoted("không", tail: 24))")
        TypingTrace.record("strange", "marker=fallback")

        let file = try TypingTrace.save(in: directory, now: moment, timeZone: zone)
        let folder = file.deletingLastPathComponent()
        XCTAssertEqual(file.lastPathComponent, "mskey-trace-20261209-101112.txt")
        XCTAssertEqual(folder.lastPathComponent, "traces")
        XCTAssertEqual(folder.deletingLastPathComponent().standardizedFileURL.path, directory.standardizedFileURL.path)
        XCTAssertEqual(try permissions(of: file), 0o600)
        XCTAssertEqual(try permissions(of: folder), 0o700)

        let text = try String(contentsOf: file, encoding: .utf8)
        let lines = text.components(separatedBy: "\n")
        XCTAssertEqual(lines.first, "MS Key typing trace")
        XCTAssertTrue(lines.contains("app: MS Key \(MSKeyBrand.version) (macos)"), text)
        XCTAssertTrue(lines.contains("saved: 2026-12-09 10:11:12 +07:00"), text)
        XCTAssertTrue(lines.contains { $0.contains(" on    version=\(MSKeyBrand.version) platform=macos ") }, text)
        XCTAssertTrue(lines.contains { $0.hasSuffix(" key   kc=28 ch=\"k\" dn -> eat") }, text)
        XCTAssertTrue(lines.contains { $0.hasSuffix(" out   bs=1 text=\"không\"") }, text)
        XCTAssertTrue(lines.contains { $0.hasSuffix(" info  marker=fallback") }, text)

        let again = try TypingTrace.save(in: directory, now: moment, timeZone: zone)
        XCTAssertEqual(again.path, file.path)
        XCTAssertEqual(try permissions(of: again), 0o600)
    }

    func testSaveWhileDisabledFailsCleanly() throws {
        let directory = try makeDirectory()
        defer { cleanUp(directory) }
        TypingTrace.setEnabled(false, in: directory)

        XCTAssertThrowsError(try TypingTrace.save(in: directory)) { error in
            XCTAssertEqual(error as? TypingTraceError, .disabled)
            XCTAssertEqual(error.localizedDescription, "chưa bật ghi vết gõ")
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: directory.appendingPathComponent("traces").path))
    }

    func testRecordBuildsDetailOnlyWhileEnabledAndTurningOffDropsEvents() throws {
        let directory = try makeDirectory()
        defer { cleanUp(directory) }
        var built = 0
        func detail() -> String {
            built += 1
            return "marker=lazy"
        }

        TypingTrace.setEnabled(false, in: directory)
        TypingTrace.record("key", detail())
        XCTAssertEqual(built, 0)
        XCTAssertNil(TypingTrace.render(savedAt: "now"))

        TypingTrace.setEnabled(true, in: directory)
        TypingTrace.record("key", detail())
        XCTAssertEqual(built, 1)
        let text = try XCTUnwrap(TypingTrace.render(savedAt: "now"))
        XCTAssertTrue(text.contains(" key   marker=lazy\n"), text)

        TypingTrace.setEnabled(false, in: directory)
        XCTAssertNil(TypingTrace.render(savedAt: "now"))
        TypingTrace.setEnabled(true, in: directory)
        let fresh = try XCTUnwrap(TypingTrace.render(savedAt: "now"))
        XCTAssertFalse(fresh.contains("marker=lazy"), fresh)
    }

    func testQuotedTextStaysOnOneLineAndKeepsTheTail() {
        XCTAssertEqual(TypingTrace.quoted("a\"b\\c\n\t\r\u{8}", tail: 16), "\"a\\\"b\\\\c\\n\\t\\r\\u{8}\"")
        XCTAssertEqual(TypingTrace.quoted("không", tail: 16), "\"không\"")
        XCTAssertEqual(TypingTrace.quoted("người", tail: 3), "\"ười\"")
        XCTAssertEqual(TypingTrace.quoted("ab", tail: 5), "\"ab\"")
        XCTAssertEqual(TypingTrace.quoted("ab", tail: 0), "\"\"")
    }

    func testEmitterReportsHowManyScalarsWerePosted() {
        var events = 0
        let posted = CGEventEmitter.postUnicodeText("aế", paceEachKey: false, delayMs: 0) { _ in
            events += 1
        }
        XCTAssertEqual(posted, 2)
        XCTAssertEqual(events, 4)
    }
}
