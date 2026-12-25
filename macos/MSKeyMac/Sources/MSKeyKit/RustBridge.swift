import CMSKeyCore
import Foundation

public struct KeyActionResult: Equatable, Sendable {
    public let replace: Bool
    public let backspaces: Int
    public let text: String

    public static let passThrough = KeyActionResult(replace: false, backspaces: 0, text: "")

    init(from cAction: MsKeyAction) {
        self.replace = cAction.kind == 1
        self.backspaces = Int(cAction.backspaces)
        if let ptr = cAction.text {
            self.text = String(cString: ptr)
        } else {
            self.text = ""
        }
    }

    public init(replace: Bool, backspaces: Int, text: String) {
        self.replace = replace
        self.backspaces = backspaces
        self.text = text
    }
}

public final class RustEngine: @unchecked Sendable {
    private let lock = NSLock()
    private var handle: OpaquePointer?
    private var sentClockOffset: Int?

    public init(configJSON: String? = nil) {
        if let json = configJSON {
            self.handle = json.withCString { mskey_create($0) }
        } else {
            self.handle = mskey_create(nil)
        }
        syncClockOffset()
    }

    deinit {
        lock.lock()
        let h = handle
        handle = nil
        lock.unlock()
        if let h {
            mskey_destroy(h)
        }
    }

    public static func defaultConfigJSON() -> String {
        guard let ptr = mskey_default_config_json() else { return "{}" }
        defer { mskey_free_string(ptr) }
        return String(cString: ptr)
    }

    public func getConfigJSON() -> String {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle, let ptr = mskey_get_config_json(h) else { return "{}" }
        defer { mskey_free_string(ptr) }
        return String(cString: ptr)
    }

    @discardableResult
    public func setConfig(_ config: MSKeyConfig) -> Bool {
        var clean = config
        clean.custom_keymap = config.custom_keymap.normalized()
        guard let json = Self.encodeConfig(clean) else { return false }
        if setConfigJSON(json) { return true }
        guard let recovered = Self.loadConfig(json).flatMap(Self.encodeConfig) else { return false }
        return setConfigJSON(recovered)
    }

    @discardableResult
    public func setConfigJSON(_ json: String) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle else { return false }
        let ok = json.withCString { mskey_set_config_json(h, $0) }
        sendClockOffset(TimeZone.current.secondsFromGMT(), to: h)
        return ok
    }

    @discardableResult
    public func syncClockOffset(_ seconds: Int = TimeZone.current.secondsFromGMT()) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle, sentClockOffset != seconds else { return false }
        sendClockOffset(seconds, to: h)
        return true
    }

    private func sendClockOffset(_ seconds: Int, to handle: OpaquePointer) {
        mskey_set_clock_offset(handle, Int64(seconds))
        sentClockOffset = seconds
    }

    public func isActiveDelimiter(scalar: UInt32) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle else { return false }
        return mskey_is_active_delimiter(h, scalar)
    }

    public func setEnabled(_ enabled: Bool) {
        lock.lock()
        defer { lock.unlock() }
        if let h = handle {
            mskey_set_enabled(h, enabled)
        }
    }

    public func isEnabled() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle else { return false }
        return mskey_is_enabled(h)
    }

    public func resetWord() {
        lock.lock()
        defer { lock.unlock() }
        if let h = handle {
            mskey_reset_word(h)
        }
    }

    public func resetAll() {
        lock.lock()
        defer { lock.unlock() }
        if let h = handle {
            mskey_reset_all(h)
        }
    }

    public func processKey(scalar: UInt32) -> KeyActionResult {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle else { return .passThrough }
        let act = mskey_process_key(h, scalar)
        let res = KeyActionResult(from: act)
        mskey_free_action(act)
        return res
    }

    public func processBackspace() -> KeyActionResult {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle else { return .passThrough }
        let act = mskey_process_backspace(h)
        let res = KeyActionResult(from: act)
        mskey_free_action(act)
        return res
    }

    public func processEscape() -> KeyActionResult {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle else { return .passThrough }
        let act = mskey_process_escape(h)
        let res = KeyActionResult(from: act)
        mskey_free_action(act)
        return res
    }

    public func toggleLastCommittedWord() -> KeyActionResult {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle else { return .passThrough }
        let act = mskey_toggle_last_committed_word(h)
        let res = KeyActionResult(from: act)
        mskey_free_action(act)
        return res
    }

    public func setTemporaryEnglish(_ enabled: Bool) {
        lock.lock()
        defer { lock.unlock() }
        if let h = handle {
            mskey_set_temporary_english(h, enabled)
        }
    }

    public func hydrateWord(_ word: String) {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle else { return }
        word.withCString { mskey_hydrate_word(h, $0) }
    }

    public func needsClipboard(for scalar: UInt32) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle else { return false }
        return mskey_needs_clipboard(h, scalar)
    }

    public static func isWordDelimiter(_ scalar: UnicodeScalar) -> Bool {
        mskey_is_word_delimiter(scalar.value)
    }

    public func setClipboardText(_ text: String) {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle else { return }
        text.withCString { mskey_set_clipboard_text(h, $0) }
    }

    public func takePendingCursorLeft() -> Int {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle else { return 0 }
        return Int(mskey_take_pending_cursor_left(h))
    }

    public func currentWord() -> String {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle, let ptr = mskey_current_word(h) else { return "" }
        defer { mskey_free_string(ptr) }
        return String(cString: ptr)
    }

    public func lastWordForDict() -> String? {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle, let ptr = mskey_last_word_for_dict(h) else { return nil }
        defer { mskey_free_string(ptr) }
        let word = String(cString: ptr)
        return word.isEmpty ? nil : word
    }

    @discardableResult
    public func applyProfile(_ name: String) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard let h = handle else { return false }
        return name.withCString { mskey_apply_profile(h, $0) }
    }

    public static func convertText(_ input: String, from: CharsetKind, to: CharsetKind, caseMode: UInt8 = 0) -> String {
        input.withCString { ptr in
            guard let out = mskey_convert_text(ptr, from.ffiCode, to.ffiCode, caseMode) else {
                return input
            }
            defer { mskey_free_string(out) }
            return String(cString: out)
        }
    }

    public static func convertText(
        _ input: String,
        from: CharsetKind,
        to: CharsetKind,
        caseTransform: CaseTransformKind
    ) -> String {
        convertText(input, from: from, to: to, caseMode: caseTransform.rawValue)
    }

    public static func detectCharset(_ input: String) -> ConvertEncodingKind {
        let code = input.withCString { mskey_detect_charset($0) }
        return ConvertEncodingKind(rawValue: code) ?? .unicode
    }

    public static func convertWithEncoding(
        _ input: String,
        from: ConvertEncodingKind,
        to: ConvertEncodingKind,
        caseMode: UInt8 = 0
    ) -> String {
        let src = from == .auto ? detectCharset(input) : from
        let dst = to == .auto ? .unicode : to
        return input.withCString { ptr in
            guard let out = mskey_convert_with_encoding(ptr, src.rawValue, dst.rawValue, caseMode) else {
                return input
            }
            defer { mskey_free_string(out) }
            return String(cString: out)
        }
    }

    public static func convertWithEncoding(
        _ input: String,
        from: ConvertEncodingKind,
        to: ConvertEncodingKind,
        caseTransform: CaseTransformKind
    ) -> String {
        convertWithEncoding(input, from: from, to: to, caseMode: caseTransform.rawValue)
    }

    public static func normalizeToneStyle(_ input: String, modernTone: Bool) -> String {
        input.withCString { ptr in
            guard let out = mskey_normalize_tone_style(ptr, modernTone) else {
                return input
            }
            defer { mskey_free_string(out) }
            return String(cString: out)
        }
    }

    public static func isNewerVersion(current: String, candidate: String) -> Bool {
        current.withCString { curPtr in
            candidate.withCString { candPtr in
                mskey_is_newer_version(curPtr, candPtr)
            }
        }
    }

    public static func formatMacroText(config: MSKeyConfig) -> String {
        let enc = JSONEncoder()
        guard let data = try? enc.encode(config),
              let json = String(data: data, encoding: .utf8) else {
            return ""
        }
        return json.withCString { ptr in
            guard let out = mskey_format_macro_text(ptr) else { return "" }
            defer { mskey_free_string(out) }
            return String(cString: out)
        }
    }

    public static func parseMacroText(_ rawText: String) -> [MacroItem] {
        rawText.withCString { ptr in
            guard let out = mskey_parse_macro_text(ptr) else { return [] }
            defer { mskey_free_string(out) }
            let jsonStr = String(cString: out)
            guard let data = jsonStr.data(using: .utf8) else { return [] }
            return (try? JSONDecoder().decode([MacroItem].self, from: data)) ?? []
        }
    }

    private static func takeString(_ ptr: UnsafeMutablePointer<CChar>?) -> String? {
        guard let ptr else { return nil }
        defer { mskey_free_string(ptr) }
        return String(cString: ptr)
    }

    static func decodeConfig(_ json: String?) -> MSKeyConfig? {
        json.flatMap { try? JSONDecoder().decode(MSKeyConfig.self, from: Data($0.utf8)) }
    }

    static func encodeConfig(_ config: MSKeyConfig) -> String? {
        (try? JSONEncoder().encode(config)).map { String(decoding: $0, as: UTF8.self) }
    }

    static func loadConfig(_ rawText: String) -> MSKeyConfig? {
        decodeConfig(takeString(mskey_load_config_json(rawText)))
    }

    static func keepUserData(in config: MSKeyConfig, from previous: MSKeyConfig) -> MSKeyConfig {
        guard let current = encodeConfig(config), let old = encodeConfig(previous) else { return config }
        return decodeConfig(takeString(mskey_keep_user_data(current, old))) ?? config
    }

    static func syncFileUpdate(config: MSKeyConfig, previousLocal: String?, syncFile: String?) -> String? {
        guard let current = encodeConfig(config) else { return nil }
        return takeString(mskey_sync_file_update(current, previousLocal, syncFile))
    }

    static func withConfigLock<T>(at path: String, _ body: () -> T) -> T {
        let lock = mskey_config_lock_acquire(path)
        defer { mskey_config_lock_release(lock) }
        return body()
    }

    static func switchPresetRefusal(config: MSKeyConfig, preset: SwitchPresetKind, shown: String) -> String? {
        guard let json = encodeConfig(config) else { return nil }
        return takeString(mskey_switch_preset_refusal(json, preset.rawValue, shown))
    }

    static func loadSyncedConfig(at path: String, syncPath: String) -> MSKeyConfig? {
        decodeConfig(takeString(mskey_load_synced_config_json(path, syncPath)))
    }

    static func saveSyncedConfig(_ config: MSKeyConfig, at path: String, syncPath: String?) -> Bool {
        var clean = config
        clean.custom_keymap = config.custom_keymap.normalized()
        guard let json = encodeConfig(clean) else { return false }
        if mskey_save_synced_config_json(path, syncPath, json) { return true }
        guard let recovered = loadConfig(json).flatMap(encodeConfig), recovered != json else { return false }
        return mskey_save_synced_config_json(path, syncPath, recovered)
    }

    public static func importEVKeyTree(_ rawText: String) -> MSKeyConfig? {
        rawText.withCString { ptr in
            guard let jsonPtr = mskey_import_evkey_tree(ptr) else { return nil }
            defer { mskey_free_string(jsonPtr) }
            let jsonStr = String(cString: jsonPtr)
            guard let data = jsonStr.data(using: .utf8) else { return nil }
            return try? JSONDecoder().decode(MSKeyConfig.self, from: data)
        }
    }
}
