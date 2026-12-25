import Foundation
import ServiceManagement

public enum InputMethodKind: String, Codable, CaseIterable, Sendable, Identifiable {
    case telex = "Telex"
    case vni = "Vni"
    case viqr = "Viqr"
    case simpleTelex = "SimpleTelex"
    case custom = "Custom"

    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .telex: return "Telex"
        case .vni: return "VNI"
        case .viqr: return "VIQR"
        case .simpleTelex: return "Telex giản lược"
        case .custom: return "Tự đặt"
        }
    }
}

public enum CharsetKind: String, Codable, CaseIterable, Sendable, Identifiable {
    case unicode = "Unicode"
    case tcvn3 = "Tcvn3"
    case vniWindows = "VniWindows"
    case unicodeComposite = "UnicodeComposite"

    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .unicode: return "Unicode"
        case .tcvn3: return "TCVN3 (ABC)"
        case .vniWindows: return "VNI Windows"
        case .unicodeComposite: return "Unicode tổ hợp"
        }
    }

    public var ffiCode: UInt8 {
        switch self {
        case .unicode: return 0
        case .tcvn3: return 1
        case .vniWindows: return 2
        case .unicodeComposite: return 3
        }
    }
}

public enum ConvertEncodingKind: UInt8, CaseIterable, Sendable, Identifiable {
    case auto = 255
    case unicode = 0
    case tcvn3 = 1
    case vniWindows = 2
    case unicodeComposite = 3
    case viqr = 4

    public var id: UInt8 { rawValue }

    public var label: String {
        switch self {
        case .auto: return "Tự động (Auto)"
        case .unicode: return "Unicode"
        case .tcvn3: return "TCVN3 (ABC)"
        case .vniWindows: return "VNI Windows"
        case .unicodeComposite: return "Unicode tổ hợp"
        case .viqr: return "VIQR"
        }
    }

    public static var targetCases: [ConvertEncodingKind] {
        [.unicode, .tcvn3, .vniWindows, .unicodeComposite, .viqr]
    }
}

public enum CaseTransformKind: UInt8, CaseIterable, Sendable, Identifiable {
    case none = 0
    case upper = 1
    case lower = 2
    case sentence = 3
    case title = 4
    case stripDiacritics = 5
    case normalizeModernTone = 6
    case normalizeClassicTone = 7

    public var id: UInt8 { rawValue }

    public var label: String {
        switch self {
        case .none: return "Giữ nguyên"
        case .upper: return "CHỮ HOA"
        case .lower: return "chữ thường"
        case .sentence: return "Hoa đầu câu"
        case .title: return "Hoa Mỗi Từ"
        case .stripDiacritics: return "Bỏ dấu tiếng Việt"
        case .normalizeModernTone: return "Chuẩn hóa dấu mới (hoà)"
        case .normalizeClassicTone: return "Chuẩn hóa dấu cũ (hòa)"
        }
    }
}

public enum MechanismKind: String, Codable, CaseIterable, Sendable, Identifiable {
    case keyboardHook = "KeyboardHook"
    case compatibleHook = "CompatibleHook"

    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .keyboardHook: return "CGEvent Hook (Chuẩn)"
        case .compatibleHook: return "Tương thích Clipboard/An toàn"
        }
    }
}

public enum ThemeModeKind: String, Codable, CaseIterable, Sendable, Identifiable {
    case system = "System"
    case light = "Light"
    case dark = "Dark"

    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .system: return "Theo hệ thống"
        case .light: return "Sáng"
        case .dark: return "Tối"
        }
    }
}

public enum SwitchPresetKind: String, Codable, CaseIterable, Sendable, Identifiable {
    case ctrlShift = "CtrlShift"
    case altZ = "AltZ"
    case ctrlSpace = "CtrlSpace"
    case shiftShift = "ShiftShift"
    case custom = "Custom"

    public var id: String { rawValue }
}

public enum HoldEnglishKey: String, Codable, CaseIterable, Sendable, Identifiable {
    case none = "None"
    case rightShift = "RightShift"
    case leftShift = "LeftShift"
    case rightAlt = "RightAlt"
    case rightCtrl = "RightCtrl"
    case capsLock = "CapsLock"

    static let macChoices = allCases.filter { $0 != .capsLock }

    var macEffective: HoldEnglishKey { self == .capsLock ? .none : self }

    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .none: return "Không dùng"
        case .rightShift: return "Shift phải"
        case .leftShift: return "Shift trái"
        case .rightAlt: return "Option / Alt phải"
        case .rightCtrl: return "Ctrl phải"
        case .capsLock: return "Caps Lock"
        }
    }
}

public struct HotkeyComboModel: Codable, Equatable, Sendable {
    public var ctrl: Bool
    public var alt: Bool
    public var shift: Bool
    public var win_cmd: Bool
    public var key_code: UInt32

    public init(ctrl: Bool = true, alt: Bool = false, shift: Bool = true, win_cmd: Bool = false, key_code: UInt32 = 0x75) {
        self.ctrl = ctrl
        self.alt = alt
        self.shift = shift
        self.win_cmd = win_cmd
        self.key_code = key_code
    }

    public var displayText: String {
        key_code == 0 ? "Chưa đặt" : displayKeys.joined(separator: " + ")
    }

    var displayKeys: [String] {
        guard key_code != 0 else { return [] }
        var parts: [String] = []
        if ctrl { parts.append("Ctrl") }
        if alt { parts.append("Option") }
        if shift { parts.append("Shift") }
        if win_cmd { parts.append("Cmd") }
        parts.append(Self.keyName(for: key_code))
        return parts
    }

    private static func keyName(for vk: UInt32) -> String {
        switch vk {
        case 0x70...0x7B: return "F\(vk - 0x6F)"
        case 0x30...0x5A:
            if let scalar = UnicodeScalar(vk) { return String(scalar) }
            return String(format: "0x%X", vk)
        case 0x7C...0x87: return "F\(vk - 0x6F)"
        case 0x60...0x69: return "Num \(vk - 0x60)"
        case 0x6A: return "Num *"
        case 0x6B: return "Num +"
        case 0x6D: return "Num -"
        case 0x6E: return "Num ."
        case 0x6F: return "Num /"
        case 0x08: return "Delete"
        case 0x2D: return "Insert"
        case 0x2E: return "Forward Delete"
        case 0x5D: return "Menu"
        case 0x1B: return "Esc"
        case 0x21: return "Page Up"
        case 0x22: return "Page Down"
        case 0x23: return "End"
        case 0x24: return "Home"
        case 0x25: return "←"
        case 0x26: return "↑"
        case 0x27: return "→"
        case 0x28: return "↓"
        case 0x20: return "Space"
        case 0x0D: return "Return"
        case 0x09: return "Tab"
        case 0xBA: return ";"
        case 0xBB: return "="
        case 0xBC: return ","
        case 0xBD: return "-"
        case 0xBE: return "."
        case 0xBF: return "/"
        case 0xC0: return "`"
        case 0xDB: return "["
        case 0xDC: return "\\"
        case 0xDD: return "]"
        case 0xDE: return "'"
        default: return String(format: "0x%X", vk)
        }
    }
}

public struct ConfigProfile: Codable, Equatable, Sendable, Identifiable {
    public var name: String = "Mặc định"
    public var modernTone: Bool = true
    public var freeTone: Bool = true
    public var allowFjwz: Bool = true
    public var autoCapitalizeSentence: Bool = false
    public var spellingCheck: Bool = true
    public var autoRestoreWrongWord: Bool = true
    public var smartCodeBypass: Bool = true
    public var macroEnabled: Bool = true
    public var macroWhenEnglish: Bool = false
    public var macroTriggerTabOnly: Bool = false
    public var quickWToUHorn: Bool = true
    public var quickBrackets: Bool = true
    public var quickTelex: Bool = false
    public var quickStartConsonant: Bool = false
    public var quickEndConsonant: Bool = false

    public var id: String { name }

    enum CodingKeys: String, CodingKey {
        case name
        case modernTone = "modern_tone"
        case freeTone = "free_tone"
        case allowFjwz = "allow_fjwz"
        case autoCapitalizeSentence = "auto_capitalize_sentence"
        case spellingCheck = "spelling_check"
        case autoRestoreWrongWord = "auto_restore_wrong_word"
        case smartCodeBypass = "smart_code_bypass"
        case macroEnabled = "macro_enabled"
        case macroWhenEnglish = "macro_when_english"
        case macroTriggerTabOnly = "macro_trigger_tab_only"
        case quickWToUHorn = "quick_w_to_u_horn"
        case quickBrackets = "quick_brackets"
        case quickTelex = "quick_telex"
        case quickStartConsonant = "quick_start_consonant"
        case quickEndConsonant = "quick_end_consonant"
    }

    public init(
        name: String = "Mặc định",
        modernTone: Bool = true,
        freeTone: Bool = true,
        allowFjwz: Bool = true,
        autoCapitalizeSentence: Bool = false,
        spellingCheck: Bool = true,
        autoRestoreWrongWord: Bool = true,
        smartCodeBypass: Bool = true,
        macroEnabled: Bool = true,
        macroWhenEnglish: Bool = false,
        macroTriggerTabOnly: Bool = false,
        quickWToUHorn: Bool = true,
        quickBrackets: Bool = true,
        quickTelex: Bool = false,
        quickStartConsonant: Bool = false,
        quickEndConsonant: Bool = false
    ) {
        self.name = name
        self.modernTone = modernTone
        self.freeTone = freeTone
        self.allowFjwz = allowFjwz
        self.autoCapitalizeSentence = autoCapitalizeSentence
        self.spellingCheck = spellingCheck
        self.autoRestoreWrongWord = autoRestoreWrongWord
        self.smartCodeBypass = smartCodeBypass
        self.macroEnabled = macroEnabled
        self.macroWhenEnglish = macroWhenEnglish
        self.macroTriggerTabOnly = macroTriggerTabOnly
        self.quickWToUHorn = quickWToUHorn
        self.quickBrackets = quickBrackets
        self.quickTelex = quickTelex
        self.quickStartConsonant = quickStartConsonant
        self.quickEndConsonant = quickEndConsonant
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let d = ConfigProfile()
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? d.name
        modernTone = try c.decodeIfPresent(Bool.self, forKey: .modernTone) ?? d.modernTone
        freeTone = try c.decodeIfPresent(Bool.self, forKey: .freeTone) ?? d.freeTone
        allowFjwz = try c.decodeIfPresent(Bool.self, forKey: .allowFjwz) ?? d.allowFjwz
        autoCapitalizeSentence = try c.decodeIfPresent(Bool.self, forKey: .autoCapitalizeSentence) ?? d.autoCapitalizeSentence
        spellingCheck = try c.decodeIfPresent(Bool.self, forKey: .spellingCheck) ?? d.spellingCheck
        autoRestoreWrongWord = try c.decodeIfPresent(Bool.self, forKey: .autoRestoreWrongWord) ?? d.autoRestoreWrongWord
        smartCodeBypass = try c.decodeIfPresent(Bool.self, forKey: .smartCodeBypass) ?? d.smartCodeBypass
        macroEnabled = try c.decodeIfPresent(Bool.self, forKey: .macroEnabled) ?? d.macroEnabled
        macroWhenEnglish = try c.decodeIfPresent(Bool.self, forKey: .macroWhenEnglish) ?? d.macroWhenEnglish
        macroTriggerTabOnly = try c.decodeIfPresent(Bool.self, forKey: .macroTriggerTabOnly) ?? d.macroTriggerTabOnly
        quickWToUHorn = try c.decodeIfPresent(Bool.self, forKey: .quickWToUHorn) ?? d.quickWToUHorn
        quickBrackets = try c.decodeIfPresent(Bool.self, forKey: .quickBrackets) ?? d.quickBrackets
        quickTelex = try c.decodeIfPresent(Bool.self, forKey: .quickTelex) ?? d.quickTelex
        quickStartConsonant = try c.decodeIfPresent(Bool.self, forKey: .quickStartConsonant) ?? d.quickStartConsonant
        quickEndConsonant = try c.decodeIfPresent(Bool.self, forKey: .quickEndConsonant) ?? d.quickEndConsonant
    }
}

public struct MacroItem: Codable, Equatable, Sendable, Identifiable {
    public var shortcut: String
    public var expansion: String
    public var enabled: Bool

    public var id: String { shortcut }

    public init(shortcut: String, expansion: String, enabled: Bool = true) {
        self.shortcut = shortcut
        self.expansion = expansion
        self.enabled = enabled
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        shortcut = try c.decode(String.self, forKey: .shortcut)
        expansion = try c.decode(String.self, forKey: .expansion)
        enabled = try c.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
    }

    public static func escapeForEditing(_ expansion: String) -> String {
        var out = ""
        for scalar in expansion.unicodeScalars {
            switch scalar {
            case "\\": out += "\\\\"
            case "\n": out += "\\n"
            case "\r": out += "\\r"
            default: out.unicodeScalars.append(scalar)
            }
        }
        return out
    }

    public static func unescapeFromEditing(_ text: String) -> String {
        var out = String.UnicodeScalarView()
        var escaped = false
        for scalar in text.unicodeScalars {
            guard escaped else {
                if scalar == "\\" { escaped = true } else { out.append(scalar) }
                continue
            }
            escaped = false
            switch scalar {
            case "n": out.append("\n")
            case "r": out.append("\r")
            case "\\": out.append("\\")
            default:
                out.append("\\")
                out.append(scalar)
            }
        }
        if escaped { out.append("\\") }
        return String(out)
    }
}

public struct CustomKeyMapModel: Codable, Equatable, Sendable {
    public var acute: String = "s"
    public var grave: String = "f"
    public var hook: String = "r"
    public var tilde: String = "x"
    public var dot: String = "j"
    public var remove_tone: String = "z"
    public var circumflex_a: String = "a"
    public var circumflex_e: String = "e"
    public var circumflex_o: String = "o"
    public var horn_o: String = "w"
    public var horn_u: String = "w"
    public var breve_a: String = "w"
    public var d_stroke: String = "d"
    public var quick_u_horn: String = "w"
    public var quick_o_horn_key: String = "["
    public var quick_u_horn_key: String = "]"

    public init() {}

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let d = CustomKeyMapModel()
        acute = try c.decodeIfPresent(String.self, forKey: .acute) ?? d.acute
        grave = try c.decodeIfPresent(String.self, forKey: .grave) ?? d.grave
        hook = try c.decodeIfPresent(String.self, forKey: .hook) ?? d.hook
        tilde = try c.decodeIfPresent(String.self, forKey: .tilde) ?? d.tilde
        dot = try c.decodeIfPresent(String.self, forKey: .dot) ?? d.dot
        remove_tone = try c.decodeIfPresent(String.self, forKey: .remove_tone) ?? d.remove_tone
        circumflex_a = try c.decodeIfPresent(String.self, forKey: .circumflex_a) ?? d.circumflex_a
        circumflex_e = try c.decodeIfPresent(String.self, forKey: .circumflex_e) ?? d.circumflex_e
        circumflex_o = try c.decodeIfPresent(String.self, forKey: .circumflex_o) ?? d.circumflex_o
        horn_o = try c.decodeIfPresent(String.self, forKey: .horn_o) ?? d.horn_o
        horn_u = try c.decodeIfPresent(String.self, forKey: .horn_u) ?? d.horn_u
        breve_a = try c.decodeIfPresent(String.self, forKey: .breve_a) ?? d.breve_a
        d_stroke = try c.decodeIfPresent(String.self, forKey: .d_stroke) ?? d.d_stroke
        quick_u_horn = try c.decodeIfPresent(String.self, forKey: .quick_u_horn) ?? d.quick_u_horn
        quick_o_horn_key = try c.decodeIfPresent(String.self, forKey: .quick_o_horn_key) ?? d.quick_o_horn_key
        quick_u_horn_key = try c.decodeIfPresent(String.self, forKey: .quick_u_horn_key) ?? d.quick_u_horn_key
        self = normalized()
    }

    public func normalized() -> CustomKeyMapModel {
        let d = CustomKeyMapModel()
        var copy = self
        copy.acute = Self.singleScalar(acute, default: d.acute)
        copy.grave = Self.singleScalar(grave, default: d.grave)
        copy.hook = Self.singleScalar(hook, default: d.hook)
        copy.tilde = Self.singleScalar(tilde, default: d.tilde)
        copy.dot = Self.singleScalar(dot, default: d.dot)
        copy.remove_tone = Self.singleScalar(remove_tone, default: d.remove_tone)
        copy.circumflex_a = Self.singleScalar(circumflex_a, default: d.circumflex_a)
        copy.circumflex_e = Self.singleScalar(circumflex_e, default: d.circumflex_e)
        copy.circumflex_o = Self.singleScalar(circumflex_o, default: d.circumflex_o)
        copy.horn_o = Self.singleScalar(horn_o, default: d.horn_o)
        copy.horn_u = Self.singleScalar(horn_u, default: d.horn_u)
        copy.breve_a = Self.singleScalar(breve_a, default: d.breve_a)
        copy.d_stroke = Self.singleScalar(d_stroke, default: d.d_stroke)
        copy.quick_u_horn = Self.singleScalar(quick_u_horn, default: d.quick_u_horn)
        copy.quick_o_horn_key = Self.singleScalar(quick_o_horn_key, default: d.quick_o_horn_key)
        copy.quick_u_horn_key = Self.singleScalar(quick_u_horn_key, default: d.quick_u_horn_key)
        return copy
    }

    static func singleScalar(_ value: String, default fallback: String) -> String {
        guard let first = value.first else { return fallback }
        let composed = String(first).precomposedStringWithCanonicalMapping
        return composed.unicodeScalars.count == 1 ? composed : fallback
    }
}

public struct MSKeyConfig: Codable, Equatable, Sendable {
    public var vietnamese_enabled: Bool = true
    public var charset: CharsetKind = .unicode
    public var input_method: InputMethodKind = .telex
    public var mechanism: MechanismKind = .keyboardHook
    public var modern_tone: Bool = true
    public var free_tone: Bool = true
    public var allow_fjwz: Bool = true
    public var auto_capitalize_sentence: Bool = false
    public var use_clipboard_send: Bool = false
    public var standard_key_send: Bool = false
    public var spelling_check: Bool = true
    public var auto_restore_wrong_word: Bool = true
    public var disable_on_non_us_layout: Bool = true
    public var fix_browser_suggest_1: Bool = true
    public var fix_browser_suggest_2: Bool = false
    public var macro_enabled: Bool = true
    public var macro_when_english: Bool = false
    public var quick_w_to_u_horn: Bool = true
    public var quick_brackets: Bool = true
    public var quick_telex: Bool = false
    public var quick_start_consonant: Bool = false
    public var quick_end_consonant: Bool = false
    public var esc_restore: Bool = true
    public var switch_preset: SwitchPresetKind = .ctrlShift
    public var custom_switch_hotkey: HotkeyComboModel = HotkeyComboModel(ctrl: true, alt: true, shift: false, win_cmd: false, key_code: 0x56)
    public var clipboard_convert_hotkey: HotkeyComboModel = HotkeyComboModel()
    public var beep_on_switch: Bool = false
    public var show_switch_osd: Bool = false
    public var paste_via_shift_insert: Bool = false
    public var send_delay_ms: UInt8 = 2
    public var auto_start: Bool = true
    public var run_as_admin: Bool = false
    public var show_on_startup: Bool = false
    public var theme: ThemeModeKind = .system
    public var macros: [MacroItem] = []
    public var user_dict_words: [String] = []
    public var custom_keymap: CustomKeyMapModel = CustomKeyMapModel()
    public var smartCodeBypass: Bool = true
    public var macroTriggerTabOnly: Bool = false
    public var holdEnglishKey: HoldEnglishKey = .none
    public var quickCapslockSwitch: Bool = false
    public var undoLastWordHotkey: HotkeyComboModel = HotkeyComboModel(ctrl: true, alt: false, shift: true, win_cmd: false, key_code: 0x5A)
    public var convertSelectionHotkey: HotkeyComboModel = HotkeyComboModel(ctrl: true, alt: false, shift: true, win_cmd: false, key_code: 0x76)
    public var showCaretOsd: Bool = false
    public var reeditSurroundingWord: Bool = true
    public var checkUpdatesOnStart: Bool = false
    public var activeProfile: String = "Mặc định"
    public var profiles: [ConfigProfile] = []
    public var syncConfigPath: String = ""
    public var configVersion: Int = MSKeyConfig.currentConfigVersion

    public static let currentConfigVersion = 1

    enum CodingKeys: String, CodingKey {
        case vietnamese_enabled
        case charset
        case input_method
        case mechanism
        case modern_tone
        case free_tone
        case allow_fjwz
        case auto_capitalize_sentence
        case use_clipboard_send
        case standard_key_send
        case spelling_check
        case auto_restore_wrong_word
        case disable_on_non_us_layout
        case fix_browser_suggest_1
        case fix_browser_suggest_2
        case macro_enabled
        case macro_when_english
        case quick_w_to_u_horn
        case quick_brackets
        case quick_telex
        case quick_start_consonant
        case quick_end_consonant
        case esc_restore
        case switch_preset
        case custom_switch_hotkey
        case clipboard_convert_hotkey
        case beep_on_switch
        case show_switch_osd
        case paste_via_shift_insert
        case send_delay_ms
        case auto_start
        case run_as_admin
        case show_on_startup
        case theme
        case macros
        case user_dict_words
        case custom_keymap
        case smartCodeBypass = "smart_code_bypass"
        case macroTriggerTabOnly = "macro_trigger_tab_only"
        case holdEnglishKey = "hold_english_key"
        case quickCapslockSwitch = "quick_capslock_switch"
        case undoLastWordHotkey = "undo_last_word_hotkey"
        case convertSelectionHotkey = "convert_selection_hotkey"
        case showCaretOsd = "show_caret_osd"
        case reeditSurroundingWord = "reedit_surrounding_word"
        case checkUpdatesOnStart = "check_updates_on_start"
        case activeProfile = "active_profile"
        case profiles
        case syncConfigPath = "sync_config_path"
        case configVersion = "config_version"
    }

    public init() {}

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let d = MSKeyConfig()
        vietnamese_enabled = try c.decodeIfPresent(Bool.self, forKey: .vietnamese_enabled) ?? d.vietnamese_enabled
        charset = try c.decodeIfPresent(CharsetKind.self, forKey: .charset) ?? d.charset
        input_method = try c.decodeIfPresent(InputMethodKind.self, forKey: .input_method) ?? d.input_method
        mechanism = try c.decodeIfPresent(MechanismKind.self, forKey: .mechanism) ?? d.mechanism
        modern_tone = try c.decodeIfPresent(Bool.self, forKey: .modern_tone) ?? d.modern_tone
        free_tone = try c.decodeIfPresent(Bool.self, forKey: .free_tone) ?? d.free_tone
        allow_fjwz = try c.decodeIfPresent(Bool.self, forKey: .allow_fjwz) ?? d.allow_fjwz
        auto_capitalize_sentence = try c.decodeIfPresent(Bool.self, forKey: .auto_capitalize_sentence) ?? d.auto_capitalize_sentence
        use_clipboard_send = try c.decodeIfPresent(Bool.self, forKey: .use_clipboard_send) ?? d.use_clipboard_send
        standard_key_send = try c.decodeIfPresent(Bool.self, forKey: .standard_key_send) ?? d.standard_key_send
        spelling_check = try c.decodeIfPresent(Bool.self, forKey: .spelling_check) ?? d.spelling_check
        auto_restore_wrong_word = try c.decodeIfPresent(Bool.self, forKey: .auto_restore_wrong_word) ?? d.auto_restore_wrong_word
        disable_on_non_us_layout = try c.decodeIfPresent(Bool.self, forKey: .disable_on_non_us_layout) ?? d.disable_on_non_us_layout
        fix_browser_suggest_1 = try c.decodeIfPresent(Bool.self, forKey: .fix_browser_suggest_1) ?? d.fix_browser_suggest_1
        fix_browser_suggest_2 = try c.decodeIfPresent(Bool.self, forKey: .fix_browser_suggest_2) ?? d.fix_browser_suggest_2
        macro_enabled = try c.decodeIfPresent(Bool.self, forKey: .macro_enabled) ?? d.macro_enabled
        macro_when_english = try c.decodeIfPresent(Bool.self, forKey: .macro_when_english) ?? d.macro_when_english
        quick_w_to_u_horn = try c.decodeIfPresent(Bool.self, forKey: .quick_w_to_u_horn) ?? d.quick_w_to_u_horn
        quick_brackets = try c.decodeIfPresent(Bool.self, forKey: .quick_brackets) ?? d.quick_brackets
        quick_telex = try c.decodeIfPresent(Bool.self, forKey: .quick_telex) ?? d.quick_telex
        quick_start_consonant = try c.decodeIfPresent(Bool.self, forKey: .quick_start_consonant) ?? d.quick_start_consonant
        quick_end_consonant = try c.decodeIfPresent(Bool.self, forKey: .quick_end_consonant) ?? d.quick_end_consonant
        esc_restore = try c.decodeIfPresent(Bool.self, forKey: .esc_restore) ?? d.esc_restore
        switch_preset = try c.decodeIfPresent(SwitchPresetKind.self, forKey: .switch_preset) ?? d.switch_preset
        custom_switch_hotkey = try c.decodeIfPresent(HotkeyComboModel.self, forKey: .custom_switch_hotkey) ?? d.custom_switch_hotkey
        clipboard_convert_hotkey = try c.decodeIfPresent(HotkeyComboModel.self, forKey: .clipboard_convert_hotkey) ?? d.clipboard_convert_hotkey
        beep_on_switch = try c.decodeIfPresent(Bool.self, forKey: .beep_on_switch) ?? d.beep_on_switch
        show_switch_osd = try c.decodeIfPresent(Bool.self, forKey: .show_switch_osd) ?? d.show_switch_osd
        paste_via_shift_insert = try c.decodeIfPresent(Bool.self, forKey: .paste_via_shift_insert) ?? d.paste_via_shift_insert
        send_delay_ms = try c.decodeIfPresent(UInt8.self, forKey: .send_delay_ms) ?? d.send_delay_ms
        auto_start = try c.decodeIfPresent(Bool.self, forKey: .auto_start) ?? d.auto_start
        run_as_admin = try c.decodeIfPresent(Bool.self, forKey: .run_as_admin) ?? d.run_as_admin
        show_on_startup = try c.decodeIfPresent(Bool.self, forKey: .show_on_startup) ?? d.show_on_startup
        theme = try c.decodeIfPresent(ThemeModeKind.self, forKey: .theme) ?? d.theme
        macros = try c.decodeIfPresent([MacroItem].self, forKey: .macros) ?? d.macros
        user_dict_words = try c.decodeIfPresent([String].self, forKey: .user_dict_words) ?? d.user_dict_words
        custom_keymap = try c.decodeIfPresent(CustomKeyMapModel.self, forKey: .custom_keymap) ?? d.custom_keymap
        smartCodeBypass = try c.decodeIfPresent(Bool.self, forKey: .smartCodeBypass) ?? d.smartCodeBypass
        macroTriggerTabOnly = try c.decodeIfPresent(Bool.self, forKey: .macroTriggerTabOnly) ?? d.macroTriggerTabOnly
        holdEnglishKey = try c.decodeIfPresent(HoldEnglishKey.self, forKey: .holdEnglishKey) ?? d.holdEnglishKey
        quickCapslockSwitch = try c.decodeIfPresent(Bool.self, forKey: .quickCapslockSwitch) ?? d.quickCapslockSwitch
        undoLastWordHotkey = try c.decodeIfPresent(HotkeyComboModel.self, forKey: .undoLastWordHotkey) ?? d.undoLastWordHotkey
        convertSelectionHotkey = try c.decodeIfPresent(HotkeyComboModel.self, forKey: .convertSelectionHotkey) ?? d.convertSelectionHotkey
        showCaretOsd = try c.decodeIfPresent(Bool.self, forKey: .showCaretOsd) ?? d.showCaretOsd
        reeditSurroundingWord = try c.decodeIfPresent(Bool.self, forKey: .reeditSurroundingWord) ?? d.reeditSurroundingWord
        checkUpdatesOnStart = try c.decodeIfPresent(Bool.self, forKey: .checkUpdatesOnStart) ?? d.checkUpdatesOnStart
        activeProfile = try c.decodeIfPresent(String.self, forKey: .activeProfile) ?? d.activeProfile
        profiles = try c.decodeIfPresent([ConfigProfile].self, forKey: .profiles) ?? d.profiles
        syncConfigPath = try c.decodeIfPresent(String.self, forKey: .syncConfigPath) ?? d.syncConfigPath
        configVersion = try c.decodeIfPresent(Int.self, forKey: .configVersion) ?? 0
        if configVersion < 1 {
            show_switch_osd = false
            showCaretOsd = false
        }
        configVersion = max(configVersion, MSKeyConfig.currentConfigVersion)
    }

    public static let builtinProfileNames = ["Mặc định", "Lập trình", "Soạn thảo"]

    public static func isBuiltinProfileName(_ name: String) -> Bool {
        let clean = name.trimmingCharacters(in: .whitespacesAndNewlines)
        return builtinProfileNames.contains { $0.caseInsensitiveCompare(clean) == .orderedSame }
    }

    public func hasCustomProfile(named name: String) -> Bool {
        let clean = name.trimmingCharacters(in: .whitespacesAndNewlines)
        return profiles.contains { $0.name.equalsIgnoringASCIICase(clean) }
    }

    public func allProfileNames() -> [String] {
        var names = Self.builtinProfileNames
        for p in profiles {
            let trimmed = p.name.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty && !names.contains(where: { $0.equalsIgnoringASCIICase(trimmed) }) {
                names.append(trimmed)
            }
        }
        return names
    }

    public func snapshotProfile(named name: String) -> ConfigProfile {
        ConfigProfile(
            name: name.trimmingCharacters(in: .whitespacesAndNewlines),
            modernTone: modern_tone,
            freeTone: free_tone,
            allowFjwz: allow_fjwz,
            autoCapitalizeSentence: auto_capitalize_sentence,
            spellingCheck: spelling_check,
            autoRestoreWrongWord: auto_restore_wrong_word,
            smartCodeBypass: smartCodeBypass,
            macroEnabled: macro_enabled,
            macroWhenEnglish: macro_when_english,
            macroTriggerTabOnly: macroTriggerTabOnly,
            quickWToUHorn: quick_w_to_u_horn,
            quickBrackets: quick_brackets,
            quickTelex: quick_telex,
            quickStartConsonant: quick_start_consonant,
            quickEndConsonant: quick_end_consonant
        )
    }

    @discardableResult
    public mutating func saveCurrentAsProfile(_ name: String) -> Bool {
        let clean = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty, !Self.isBuiltinProfileName(clean) else { return false }
        let snap = snapshotProfile(named: clean)
        if let idx = profiles.firstIndex(where: { $0.name.equalsIgnoringASCIICase(clean) }) {
            profiles[idx] = snap
        } else {
            profiles.append(snap)
        }
        activeProfile = clean
        return true
    }
}

extension String {
    var asciiLowercased: String {
        String(String.UnicodeScalarView(unicodeScalars.map { scalar in
            ("A"..."Z").contains(scalar) ? UnicodeScalar(UInt8(scalar.value + 0x20)) : scalar
        }))
    }

    func equalsIgnoringASCIICase(_ other: String) -> Bool {
        asciiLowercased.unicodeScalars.elementsEqual(other.asciiLowercased.unicodeScalars)
    }
}

extension MSKeyConfig {
    var showsSwitchIndicator: Bool { show_switch_osd || showCaretOsd }
}

extension ConvertEncodingKind {
    static func quickTarget(detected: ConvertEncodingKind, configured: CharsetKind) -> ConvertEncodingKind {
        let target = ConvertEncodingKind(rawValue: configured.ffiCode) ?? .unicode
        return detected == target ? .unicode : target
    }
}

extension MacroItem {
    var key: String {
        shortcut.trimmingCharacters(in: .whitespacesAndNewlines).asciiLowercased
    }

    static func findTyped(_ typed: String, in macros: [MacroItem]) -> Int? {
        let folded = typed.lowercased()
        return macros.firstIndex { $0.shortcut == typed }
            ?? macros.firstIndex { $0.shortcut.lowercased() == folded }
    }

    static func wordBreak(in shortcut: String) -> UnicodeScalar? {
        shortcut.unicodeScalars.first(where: RustEngine.isWordDelimiter)
    }

    static func store(shortcut: String, expansion: String, in macros: inout [MacroItem]) -> String? {
        if let index = findTyped(shortcut, in: macros) {
            macros[index].expansion = expansion
            macros[index].enabled = true
            return nil
        }
        if let mark = wordBreak(in: shortcut) {
            let shown = mark.properties.isWhitespace ? "khoảng trắng" : "“\(mark)”"
            return "Từ viết tắt không được chứa \(shown), vì ký tự này kết thúc từ đang gõ nên mục gõ tắt sẽ không bao giờ chạy. Hãy chỉ dùng chữ và số, ví dụ brb hoặc dc1."
        }
        macros.append(MacroItem(shortcut: shortcut, expansion: expansion))
        return nil
    }

    static func merge(_ imported: [MacroItem], into macros: inout [MacroItem]) -> [String] {
        var refused: [String] = []
        for item in imported {
            if let index = macros.firstIndex(where: { $0.key == item.key }) {
                macros[index].expansion = item.expansion
                macros[index].enabled = macros[index].enabled && item.enabled
            } else if wordBreak(in: item.shortcut) != nil {
                refused.append(item.shortcut)
            } else {
                macros.append(item)
            }
        }
        return refused
    }

    static func refusedNotice(_ refused: [String]) -> String {
        guard !refused.isEmpty else { return "" }
        let limit = 10
        var names = refused.prefix(limit).joined(separator: ", ")
        if refused.count > limit {
            names += " … và \(refused.count - limit) mục khác"
        }
        return "Đã bỏ qua \(refused.count) mục có khoảng trắng hoặc dấu câu trong từ viết tắt, vì các mục này không bao giờ chạy: \(names)"
    }
}

public enum HotkeyAction: CaseIterable, Sendable {
    case switchLanguage
    case clipboardConvert
    case convertSelection
    case undoLastWord

    public var label: String {
        switch self {
        case .switchLanguage: return "Chuyển Việt/Anh"
        case .clipboardConvert: return "Chuyển mã"
        case .convertSelection: return "Chuyển đổi vùng chọn"
        case .undoLastWord: return "Hoàn tác từ vừa gõ"
        }
    }
}

extension MSKeyConfig {
    public func storedHotkey(for action: HotkeyAction) -> HotkeyComboModel {
        switch action {
        case .switchLanguage: return custom_switch_hotkey
        case .clipboardConvert: return clipboard_convert_hotkey
        case .convertSelection: return convertSelectionHotkey
        case .undoLastWord: return undoLastWordHotkey
        }
    }

    public func activeHotkey(for action: HotkeyAction) -> HotkeyComboModel? {
        var combo = storedHotkey(for: action)
        if action == .switchLanguage {
            switch switch_preset {
            case .custom: break
            case .altZ: combo = HotkeyComboModel(ctrl: false, alt: true, shift: false, key_code: 0x5A)
            case .ctrlSpace: combo = HotkeyComboModel(ctrl: true, alt: false, shift: false, key_code: 0x20)
            case .ctrlShift, .shiftShift: return nil
            }
        }
        return combo.key_code == 0 ? nil : combo
    }

    public func hotkeyRefusal(for action: HotkeyAction, combo: HotkeyComboModel) -> String? {
        guard let owner = HotkeyAction.allCases.first(where: { $0 != action && activeHotkey(for: $0) == combo }) else {
            return nil
        }
        return "Tổ hợp \(combo.displayText) đang được dùng cho “\(owner.label)”. Hãy chọn tổ hợp khác."
    }

    public func switchPresetRefusal(_ preset: SwitchPresetKind) -> String? {
        var next = self
        next.switch_preset = preset
        let shown = next.activeHotkey(for: .switchLanguage)?.displayText ?? ""
        return RustEngine.switchPresetRefusal(config: self, preset: preset, shown: shown)
    }

    mutating func keepMachineSettings(from local: MSKeyConfig) {
        vietnamese_enabled = local.vietnamese_enabled
        run_as_admin = local.run_as_admin
        auto_start = local.auto_start
    }

    public mutating func setHotkey(_ combo: HotkeyComboModel, for action: HotkeyAction) {
        switch action {
        case .switchLanguage:
            custom_switch_hotkey = combo
            switch_preset = .custom
        case .clipboardConvert: clipboard_convert_hotkey = combo
        case .convertSelection: convertSelectionHotkey = combo
        case .undoLastWord: undoLastWordHotkey = combo
        }
    }
}

public struct ConfigSaveFailure: Error, Equatable, Sendable {
    public let path: String
    public let reason: String
    public let savedLocally: Bool

    init(path: String, reason: String, savedLocally: Bool = false) {
        self.path = path
        self.reason = reason
        self.savedLocally = savedLocally
    }

    var title: String { savedLocally ? "Chưa đồng bộ được thay đổi" : "Chưa lưu được thay đổi" }

    var alertTitle: String {
        savedLocally ? "Không đồng bộ được cấu hình MS Key" : "Không lưu được cấu hình MS Key"
    }

    var alertDetail: String {
        let outcome = savedLocally
            ? "Thay đổi đã được lưu trên máy này."
            : "Thay đổi chỉ có hiệu lực tới khi thoát MS Key."
        return "\(path)\n\(reason)\n\(outcome)"
    }
}

struct ConfigFileAccess: Sendable {
    var read: @Sendable (URL) throws -> Data = { try Data(contentsOf: $0) }
    var backUp: @Sendable (Data, URL) throws -> Void = { try $0.write(to: $1, options: .atomic) }
}

public enum ConfigImportFailure: Error, Equatable, Sendable {
    case unreadable
    case notConfig
    case backupFailed(String)

    public var message: String {
        switch self {
        case .unreadable: return "Không đọc được tệp đã chọn"
        case .notConfig: return "Tệp này không phải cấu hình MS Key"
        case .backupFailed(let reason): return "Chưa nhập vì không sao lưu được cấu hình hiện tại: \(reason)"
        }
    }
}

public enum MacConfigStore {
    public static var configDirectory: URL {
        let base = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".config", isDirectory: true)
        return base.appendingPathComponent("mskey", isDirectory: true)
    }

    public static var configFile: URL {
        configDirectory.appendingPathComponent("config.json")
    }

    public static func resolveSyncURL(from rawPath: String) -> URL? {
        let trimmed = rawPath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let expanded = NSString(string: trimmed).expandingTildeInPath
        var isDir: ObjCBool = false
        if FileManager.default.fileExists(atPath: expanded, isDirectory: &isDir), isDir.boolValue {
            return URL(fileURLWithPath: expanded, isDirectory: true).appendingPathComponent("config.json")
        }
        if expanded.hasSuffix("/") {
            return URL(fileURLWithPath: expanded, isDirectory: true).appendingPathComponent("config.json")
        }
        return URL(fileURLWithPath: expanded, isDirectory: false)
    }

    public static func load() -> MSKeyConfig {
        load(from: configFile)
    }

    public static func load(from primaryFile: URL) -> MSKeyConfig {
        load(from: primaryFile, files: ConfigFileAccess())
    }

    static func load(from primaryFile: URL, files: ConfigFileAccess) -> MSKeyConfig {
        RustEngine.withConfigLock(at: primaryFile.path) { loadLocked(from: primaryFile, files: files) }
    }

    private static func loadLocked(from primaryFile: URL, files: ConfigFileAccess) -> MSKeyConfig {
        guard let data = try? files.read(primaryFile), !data.isEmpty else { return MSKeyConfig() }
        let text = storedText(data)
        let hasBackup = RustEngine.decodeConfig(text) != nil || setAside(data, of: primaryFile, files: files) == nil
        guard let local = RustEngine.loadConfig(text) else { return MSKeyConfig() }
        guard hasBackup else { return local }
        migrateSyncBase(of: primaryFile, syncPath: local.syncConfigPath)
        guard let syncURL = usableSyncURL(for: local, storedAt: primaryFile) else { return local }
        return RustEngine.loadSyncedConfig(at: primaryFile.path, syncPath: syncURL.path) ?? local
    }

    @discardableResult
    public static func save(_ config: MSKeyConfig, lastKnown: MSKeyConfig? = nil) -> ConfigSaveFailure? {
        save(config, to: configFile, lastKnown: lastKnown)
    }

    @discardableResult
    public static func save(
        _ config: MSKeyConfig, to primaryFile: URL, lastKnown: MSKeyConfig? = nil
    ) -> ConfigSaveFailure? {
        save(config, to: primaryFile, lastKnown: lastKnown, files: ConfigFileAccess())
    }

    static func save(
        _ config: MSKeyConfig, to primaryFile: URL, lastKnown: MSKeyConfig?, files: ConfigFileAccess
    ) -> ConfigSaveFailure? {
        RustEngine.withConfigLock(at: primaryFile.path) {
            saveLocked(config, to: primaryFile, lastKnown: lastKnown, files: files)
        }
    }

    private static func saveLocked(
        _ config: MSKeyConfig, to primaryFile: URL, lastKnown: MSKeyConfig?, files: ConfigFileAccess
    ) -> ConfigSaveFailure? {
        let data: Data
        do {
            try FileManager.default.createDirectory(
                at: primaryFile.deletingLastPathComponent(), withIntermediateDirectories: true
            )
            data = try storedData(at: primaryFile, files: files)
        } catch {
            return ConfigSaveFailure(path: primaryFile.path, reason: error.localizedDescription)
        }
        var next = config
        if !data.isEmpty {
            let text = storedText(data)
            if RustEngine.decodeConfig(text) == nil,
               let failure = setAside(data, of: primaryFile, files: files) {
                return failure
            }
            if let lastKnown, let stored = RustEngine.loadConfig(text) {
                next = keepOutsideEdits(in: config, lastKnown: lastKnown, stored: stored, storedText: text)
            }
        }
        migrateSyncBase(of: primaryFile, syncPath: next.syncConfigPath)
        let sharedURL = sharedSyncURL(for: next, storedAt: primaryFile)
        let syncURL = usableSyncURL(for: next, storedAt: primaryFile)
        if !RustEngine.saveSyncedConfig(next, at: primaryFile.path, syncPath: syncURL?.path),
           let failure = writeConfigData(next, to: primaryFile) {
            return failure
        }
        guard let sharedURL else { return nil }
        guard syncURL != nil else {
            return ConfigSaveFailure(
                path: sharedURL.path, reason: "Tệp đồng bộ không phải cấu hình MS Key.", savedLocally: true
            )
        }
        return isPushed(next, from: primaryFile) ? nil : ConfigSaveFailure(
            path: sharedURL.path, reason: "Không đọc hoặc ghi được tệp đồng bộ.", savedLocally: true
        )
    }

    private static func isPushed(_ config: MSKeyConfig, from primaryFile: URL) -> Bool {
        var clean = config
        clean.custom_keymap = config.custom_keymap.normalized()
        guard let text = readText(from: syncBaseFile(of: primaryFile)),
              jsonObject(text)?["unconfirmed_base"] as? Bool != true,
              let pushed = RustEngine.loadConfig(text),
              let wanted = RustEngine.encodeConfig(clean).flatMap(RustEngine.loadConfig) else { return false }
        return pushed == wanted
    }

    private static func keepOutsideEdits(
        in config: MSKeyConfig, lastKnown: MSKeyConfig, stored: MSKeyConfig, storedText: String
    ) -> MSKeyConfig {
        guard stored != lastKnown else { return config }
        var ours = config
        ours.custom_keymap = config.custom_keymap.normalized()
        var base = lastKnown
        base.syncConfigPath = config.syncConfigPath
        guard let previous = RustEngine.encodeConfig(base),
              let update = RustEngine.syncFileUpdate(config: ours, previousLocal: previous, syncFile: storedText),
              var merged = RustEngine.loadConfig(update) else { return config }
        if lastKnown.syncConfigPath == config.syncConfigPath {
            merged.syncConfigPath = stored.syncConfigPath
        }
        return merged
    }

    private static func storedData(at file: URL, files: ConfigFileAccess) throws -> Data {
        do {
            return try files.read(file)
        } catch CocoaError.fileReadNoSuchFile {
            return Data()
        }
    }

    private static func storedText(_ data: Data) -> String {
        decodeText(data) ?? String(decoding: data, as: UTF8.self)
    }

    private static func sharedSyncURL(for config: MSKeyConfig, storedAt primaryFile: URL) -> URL? {
        guard let syncURL = resolveSyncURL(from: config.syncConfigPath)?.absoluteURL,
              syncURL.resolvingSymlinksInPath().standardizedFileURL
                  != primaryFile.resolvingSymlinksInPath().standardizedFileURL else { return nil }
        return syncURL
    }

    private static func usableSyncURL(for config: MSKeyConfig, storedAt primaryFile: URL) -> URL? {
        guard let syncURL = sharedSyncURL(for: config, storedAt: primaryFile) else { return nil }
        guard let data = try? Data(contentsOf: syncURL), let text = decodeText(data) else { return syncURL }
        if jsonObject(text) != nil, !hasConfigKeys(text) { return nil }
        if String(data: data, encoding: .utf8) == nil {
            rewriteAsUTF8(text, at: syncURL)
        }
        return syncURL
    }

    private static func rewriteAsUTF8(_ text: String, at url: URL) {
        let modified = try? FileManager.default.attributesOfItem(atPath: url.path)[.modificationDate]
        guard (try? Data(text.utf8).write(to: url, options: .atomic)) != nil, let modified else { return }
        try? FileManager.default.setAttributes([.modificationDate: modified], ofItemAtPath: url.path)
    }

    static func syncBaseFile(of primaryFile: URL) -> URL {
        primaryFile.deletingPathExtension().appendingPathExtension("synced.json")
    }

    static func legacySyncBaseFile(of primaryFile: URL) -> URL {
        primaryFile.deletingLastPathComponent().appendingPathComponent("\(primaryFile.lastPathComponent).sync-base")
    }

    private static func migrateSyncBase(of primaryFile: URL, syncPath: String) {
        let legacy = legacySyncBaseFile(of: primaryFile)
        guard let data = try? Data(contentsOf: legacy) else { return }
        let target = syncBaseFile(of: primaryFile)
        if !FileManager.default.fileExists(atPath: target.path),
           let base = RustEngine.loadConfig(storedText(data)),
           base.syncConfigPath.trimmingCharacters(in: .whitespacesAndNewlines)
               == syncPath.trimmingCharacters(in: .whitespacesAndNewlines),
           var object = RustEngine.encodeConfig(base).flatMap(jsonObject) {
            object["unconfirmed_base"] = true
            guard let body = try? JSONSerialization.data(withJSONObject: object, options: [.prettyPrinted, .sortedKeys]),
                  (try? body.write(to: target, options: .atomic)) != nil else { return }
        }
        try? FileManager.default.removeItem(at: legacy)
    }

    private static func jsonObject(_ text: String) -> [String: Any]? {
        let body = strippingByteOrderMark(text)
        return try? JSONSerialization.jsonObject(with: Data(body.utf8)) as? [String: Any]
    }

    private static func strippingByteOrderMark(_ text: String) -> String {
        text.unicodeScalars.first == "\u{FEFF}" ? String(String.UnicodeScalarView(text.unicodeScalars.dropFirst())) : text
    }

    static func hasConfigKeys(_ text: String) -> Bool {
        guard let object = jsonObject(text) else { return false }
        return identifyingKeys.contains { object[$0] != nil }
    }

    private static let identifyingKeys = [
        "input_method", "vietnamese_enabled", "switch_preset", "modern_tone", "free_tone", "allow_fjwz",
        "spelling_check", "macro_enabled", "user_dict_words", "custom_keymap",
    ]

    static func decodeText(_ data: Data) -> String? {
        if data.starts(with: [0xFF, 0xFE]) {
            return String(data: data.dropFirst(2), encoding: .utf16LittleEndian)
        }
        if data.starts(with: [0xFE, 0xFF]) {
            return String(data: data.dropFirst(2), encoding: .utf16BigEndian)
        }
        return String(data: data.starts(with: [0xEF, 0xBB, 0xBF]) ? data.dropFirst(3) : data, encoding: .utf8)
    }

    static func readText(from url: URL) -> String? {
        (try? Data(contentsOf: url)).flatMap(decodeText)
    }

    static func isEVKeyTree(_ text: String) -> Bool {
        var section = ""
        for rawLine in text.components(separatedBy: .newlines) {
            let line = rawLine.trimmingCharacters(in: .whitespacesAndNewlines)
            if line.isEmpty || line.hasPrefix("#") { continue }
            if line.hasSuffix("{") {
                let name = line.dropLast().trimmingCharacters(in: .whitespaces)
                if !name.contains(where: { $0 == ":" || $0 == "=" }) {
                    section = name
                    continue
                }
            }
            if line == "}" {
                section = ""
            } else if line.hasPrefix("["), line.hasSuffix("]") {
                section = line.dropFirst().dropLast().trimmingCharacters(in: .whitespaces)
            } else if section == "setting", line.contains("=") {
                return true
            } else if section == "macro", line.contains(where: { $0 == ":" || $0 == "=" }) {
                return true
            }
        }
        return false
    }

    static func adoptSyncFile(at url: URL, current: MSKeyConfig) -> MSKeyConfig? {
        var next = current
        if FileManager.default.fileExists(atPath: url.path) {
            guard let raw = readText(from: url) else { return nil }
            if !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                guard hasConfigKeys(raw), let shared = RustEngine.loadConfig(raw) else { return nil }
                next = RustEngine.keepUserData(in: shared, from: current)
                next.keepMachineSettings(from: current)
            }
        }
        next.syncConfigPath = url.path
        return next
    }

    private static func setAside(_ data: Data, of file: URL, files: ConfigFileAccess) -> ConfigSaveFailure? {
        let directory = file.deletingLastPathComponent()
        let prefix = "\(file.lastPathComponent).unreadable-"
        let copies = (try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)) ?? []
        guard !copies.contains(where: {
            $0.lastPathComponent.hasPrefix(prefix) && (try? Data(contentsOf: $0)) == data
        }) else { return nil }
        let names = Set(copies.map(\.lastPathComponent))
        var stamp = Int(Date().timeIntervalSince1970)
        while names.contains("\(prefix)\(stamp).bak") { stamp += 1 }
        let copy = directory.appendingPathComponent("\(prefix)\(stamp).bak")
        do {
            try files.backUp(data, copy)
            return nil
        } catch {
            return ConfigSaveFailure(
                path: file.path,
                reason: "Không sao lưu được tệp cấu hình bị hỏng nên chưa ghi đè: \(error.localizedDescription)"
            )
        }
    }

    @discardableResult
    private static func writeConfigData(_ config: MSKeyConfig, to fileURL: URL) -> ConfigSaveFailure? {
        let enc = JSONEncoder()
        enc.outputFormatting = [.prettyPrinted, .sortedKeys]
        do {
            try FileManager.default.createDirectory(
                at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true
            )
            try enc.encode(config).write(to: fileURL, options: .atomic)
            return nil
        } catch {
            return ConfigSaveFailure(path: fileURL.path, reason: error.localizedDescription)
        }
    }

    public static func formatUserDictText(_ words: [String]) -> String {
        var out = "# MS Key User Dictionary\n"
        for word in words {
            let t = word.trimmingCharacters(in: .whitespacesAndNewlines)
            if !t.isEmpty {
                out += t + "\n"
            }
        }
        return out
    }

    public static func parseUserDictText(_ content: String) -> [String] {
        var seen = Set<String>()
        var words: [String] = []
        for rawLine in strippingByteOrderMark(content).components(separatedBy: .newlines) {
            let line = rawLine.trimmingCharacters(in: .whitespacesAndNewlines)
            if line.isEmpty || line.hasPrefix("#") || line.hasPrefix(";") {
                continue
            }
            if seen.insert(line.lowercased()).inserted {
                words.append(line)
            }
        }
        return words
    }

    public static func exportJSON(to url: URL, config: MSKeyConfig) -> Bool {
        let enc = JSONEncoder()
        enc.outputFormatting = [.prettyPrinted, .sortedKeys]
        guard let data = try? enc.encode(config) else { return false }
        return (try? data.write(to: url, options: .atomic)) != nil
    }

    public static func importJSON(from url: URL) -> MSKeyConfig? {
        try? readImport(from: url).get()
    }

    static func importJSON(
        from url: URL, replacing current: MSKeyConfig, storedAt primaryFile: URL = configFile
    ) -> Result<MSKeyConfig, ConfigImportFailure> {
        readImport(from: url).flatMap { imported in
            let stamp = Int(Date().timeIntervalSince1970)
            let backup = primaryFile.deletingLastPathComponent()
                .appendingPathComponent("\(primaryFile.lastPathComponent).before-import-\(stamp).bak")
            if let failure = writeConfigData(current, to: backup) {
                return .failure(.backupFailed(failure.reason))
            }
            var next = imported
            next.syncConfigPath = current.syncConfigPath
            return .success(next)
        }
    }

    private static func readImport(from url: URL) -> Result<MSKeyConfig, ConfigImportFailure> {
        guard let text = readText(from: url) else { return .failure(.unreadable) }
        guard hasConfigKeys(text),
              let config = RustEngine.loadConfig(text) else {
            return .failure(.notConfig)
        }
        return .success(config)
    }

    public static func syncAutoStart(enable: Bool) -> String? {
        guard Bundle.main.bundleURL.pathExtension == "app" else { return nil }
        if #available(macOS 13.0, *) {
            let service = SMAppService.mainApp
            do {
                switch autoStartAction(enable: enable, status: service.status) {
                case .register: try service.register()
                case .unregister: try service.unregister()
                case .none: break
                }
            } catch {
                return autoStartNotice(enable: enable, status: service.status)
                    ?? "Không đổi được mục đăng nhập: \(error.localizedDescription)"
            }
            return autoStartNotice(enable: enable, status: service.status)
        }
        return nil
    }

    static func restoreAutoStartAtLaunch(enable: Bool) -> String? {
        guard #available(macOS 13.0, *),
              shouldRegisterAtLaunch(
                  autoStart: enable,
                  isAppBundle: Bundle.main.bundleURL.pathExtension == "app",
                  status: SMAppService.mainApp.status
              ) else { return nil }
        return syncAutoStart(enable: true)
    }

    enum AutoStartAction {
        case register, unregister, none
    }

    @available(macOS 13.0, *)
    static func autoStartAction(enable: Bool, status: SMAppService.Status) -> AutoStartAction {
        let present = status == .enabled || status == .requiresApproval
        if enable { return present ? .none : .register }
        return present ? .unregister : .none
    }

    @available(macOS 13.0, *)
    static func shouldRegisterAtLaunch(autoStart: Bool, isAppBundle: Bool, status: SMAppService.Status) -> Bool {
        autoStart && isAppBundle && (status == .notRegistered || status == .notFound)
    }

    @available(macOS 13.0, *)
    static func autoStartNotice(enable: Bool, status: SMAppService.Status) -> String? {
        guard enable != (status == .enabled) else { return nil }
        if enable {
            return status == .requiresApproval
                ? "macOS đang chặn MS Key khởi động cùng máy. Hãy bật MS Key trong Cài đặt hệ thống › Cài đặt chung › Mục đăng nhập."
                : "macOS chưa đăng ký được MS Key khởi động cùng máy. Hãy đặt MS Key trong thư mục Ứng dụng rồi thử lại."
        }
        return "macOS chưa gỡ được MS Key khỏi mục đăng nhập."
    }
}
