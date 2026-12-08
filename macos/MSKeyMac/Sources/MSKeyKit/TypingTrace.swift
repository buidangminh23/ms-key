import CMSKeyCore
import Darwin
import Foundation

public enum TypingTraceError: LocalizedError, Equatable {
    case disabled

    public var errorDescription: String? {
        switch self {
        case .disabled: return "chưa bật ghi vết gõ"
        }
    }
}

public enum TypingTrace {
    static let markerFileName = "trace-enabled"
    static let directoryName = "traces"
    static let hiddenKey = "key=hidden"
    static let platform = "macos"

    public static var isEnabled: Bool {
        mskey_trace_enabled()
    }

    public static func record(_ kind: String, _ detail: @autoclosure () -> String) {
        guard mskey_trace_enabled() else { return }
        let text = detail()
        kind.withCString { kindPointer in
            text.withCString { detailPointer in
                mskey_trace_record(kindPointer, detailPointer)
            }
        }
    }

    static func markerURL(in directory: URL) -> URL {
        directory.appendingPathComponent(markerFileName, isDirectory: false)
    }

    @discardableResult
    public static func setEnabled(_ enabled: Bool, in directory: URL = MacConfigStore.configDirectory) -> Bool {
        let marker = markerURL(in: directory)
        let fileManager = FileManager.default
        if enabled {
            try? fileManager.createDirectory(at: directory, withIntermediateDirectories: true)
            if !fileManager.fileExists(atPath: marker.path) {
                _ = fileManager.createFile(atPath: marker.path, contents: Data(), attributes: [.posixPermissions: 0o600])
            }
        } else if fileManager.fileExists(atPath: marker.path) {
            try? fileManager.removeItem(at: marker)
        }
        apply(enabled, source: "menu")
        return fileManager.fileExists(atPath: marker.path) == enabled
    }

    public static func loadAtStartup(from directory: URL = MacConfigStore.configDirectory) {
        apply(FileManager.default.fileExists(atPath: markerURL(in: directory).path), source: "startup")
    }

    private static func apply(_ enabled: Bool, source: String) {
        let wasEnabled = mskey_trace_enabled()
        mskey_trace_set_enabled(enabled)
        if enabled && !wasEnabled {
            let system = ProcessInfo.processInfo.operatingSystemVersion
            let systemText = "\(system.majorVersion).\(system.minorVersion).\(system.patchVersion)"
            record("on", "version=\(MSKeyBrand.version) platform=\(platform) os=\(systemText) src=\(source)")
        }
    }

    static func stamp(_ date: Date, format: String, timeZone: TimeZone) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = timeZone
        formatter.dateFormat = format
        return formatter.string(from: date)
    }

    static func fileName(stamp: String) -> String {
        "mskey-trace-\(stamp).txt"
    }

    static func render(savedAt: String) -> String? {
        let rendered: UnsafeMutablePointer<CChar>? = MSKeyBrand.version.withCString { versionPointer in
            platform.withCString { platformPointer in
                savedAt.withCString { savedPointer in
                    mskey_trace_render(versionPointer, platformPointer, savedPointer)
                }
            }
        }
        guard let rendered else { return nil }
        defer { mskey_free_string(rendered) }
        return String(cString: rendered)
    }

    public static func save(
        in directory: URL = MacConfigStore.configDirectory,
        now: Date = Date(),
        timeZone: TimeZone = .current
    ) throws -> URL {
        let savedAt = stamp(now, format: "yyyy-MM-dd HH:mm:ss ZZZZZ", timeZone: timeZone)
        guard let text = render(savedAt: savedAt) else {
            throw TypingTraceError.disabled
        }
        let fileManager = FileManager.default
        let folder = directory.appendingPathComponent(directoryName, isDirectory: true)
        try fileManager.createDirectory(at: directory, withIntermediateDirectories: true)
        try fileManager.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try fileManager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
        let name = fileName(stamp: stamp(now, format: "yyyyMMdd-HHmmss", timeZone: timeZone))
        let file = folder.appendingPathComponent(name, isDirectory: false)
        try write(text, to: file)
        return file
    }

    private static func write(_ text: String, to file: URL) throws {
        let descriptor = Darwin.open(file.path, O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW, 0o600)
        guard descriptor >= 0 else {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
        }
        let handle = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
        defer { try? handle.close() }
        guard fchmod(descriptor, 0o600) == 0 else {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
        }
        try handle.write(contentsOf: Data(text.utf8))
    }

    static func quoted(_ text: String, tail: Int) -> String {
        var out = "\""
        for scalar in text.unicodeScalars.suffix(max(tail, 0)) {
            switch scalar {
            case "\"":
                out += "\\\""
            case "\\":
                out += "\\\\"
            case "\n":
                out += "\\n"
            case "\r":
                out += "\\r"
            case "\t":
                out += "\\t"
            default:
                if scalar.properties.generalCategory == .control {
                    out += "\\u{" + String(scalar.value, radix: 16) + "}"
                } else {
                    out.unicodeScalars.append(scalar)
                }
            }
        }
        out += "\""
        return out
    }
}
