import Foundation
import XCTest
@testable import InstallerCore

final class LocalSigningTests: XCTestCase {
    private var root: URL!
    private var source: URL!
    private var destination: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString).resolvingSymlinksInPath()
        source = root.appendingPathComponent("Source/MSKey.app")
        destination = root.appendingPathComponent("Applications")
        try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: true)
        try fixture(at: source, text: "new version")
        try fixture(at: destination.appendingPathComponent("MSKey.app"), text: "old version")
    }

    override func tearDownWithError() throws {
        try FileManager.default.removeItem(at: root)
    }

    func testBundleDamagedByFailedSigningIsNotInstalled() throws {
        try signer("touch \"$1/Contents/damaged\"\nexit 1\n")
        XCTAssertThrowsError(try install())
        XCTAssertEqual(try installedText(), "old version")
        let names = try FileManager.default.contentsOfDirectory(atPath: destination.path)
        XCTAssertFalse(names.contains { $0.hasPrefix(".MSKey-install-") || $0.hasPrefix(".MSKey-backup-") })
    }

    func testFailedSigningThatLeavesBundleValidStillInstalls() throws {
        try signer("exit 1\n")
        try install()
        XCTAssertEqual(try installedText(), "new version")
    }

    private func install() throws {
        let service = AppInstaller(validate: { app in
            if FileManager.default.fileExists(atPath: app.appendingPathComponent("Contents/damaged").path) {
                throw InstallError.invalidApp("damaged")
            }
        })
        _ = try service.install(
            source: source, destinationDirectory: destination, cancellation: InstallCancellation()
        ) { _ in }
    }

    private func installedText() throws -> String {
        try String(contentsOf: destination.appendingPathComponent("MSKey.app/Contents/MacOS/MSKey"), encoding: .utf8)
    }

    private func signer(_ body: String) throws {
        let resources = source.appendingPathComponent("Contents/Resources")
        try FileManager.default.createDirectory(at: resources, withIntermediateDirectories: true)
        try Data(body.utf8).write(to: resources.appendingPathComponent("macos-local-sign.sh"))
    }

    private func fixture(at app: URL, text: String) throws {
        try FileManager.default.createDirectory(
            at: app.appendingPathComponent("Contents/MacOS"), withIntermediateDirectories: true
        )
        let plist = ["CFBundleIdentifier": "org.mskey.mac", "CFBundlePackageType": "APPL", "CFBundleExecutable": "MSKey"]
        try PropertyListSerialization.data(fromPropertyList: plist, format: .xml, options: 0)
            .write(to: app.appendingPathComponent("Contents/Info.plist"))
        let executable = app.appendingPathComponent("Contents/MacOS/MSKey")
        try Data(text.utf8).write(to: executable)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: executable.path)
    }
}
