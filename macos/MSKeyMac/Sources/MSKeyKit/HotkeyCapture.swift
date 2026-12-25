import AppKit
import Carbon

public enum HotkeyCaptureTarget: Sendable {
    case switchHotkey
    case convertHotkey
    case undoHotkey
    case convertSelectionHotkey

    var action: HotkeyAction {
        switch self {
        case .switchHotkey: return .switchLanguage
        case .convertHotkey: return .clipboardConvert
        case .undoHotkey: return .undoLastWord
        case .convertSelectionHotkey: return .convertSelection
        }
    }
}

enum HotkeyCaptureOutcome: Equatable {
    case dismiss, ignore, capture(HotkeyComboModel)

    static func resolve(keyCode: UInt16, flags: NSEvent.ModifierFlags) -> HotkeyCaptureOutcome {
        let modifiers = flags.intersection([.control, .option, .shift, .command])
        if Int(keyCode) == kVK_Escape && modifiers.isEmpty { return .dismiss }
        guard MacKeycode.isMappedKey(keyCode) else { return .ignore }
        return .capture(HotkeyComboModel(
            ctrl: modifiers.contains(.control),
            alt: modifiers.contains(.option),
            shift: modifiers.contains(.shift),
            win_cmd: modifiers.contains(.command),
            key_code: MacKeycode.toPortableVK(keyCode)
        ))
    }

    static func refusal(
        of combo: HotkeyComboModel, for target: HotkeyCaptureTarget, in config: MSKeyConfig
    ) -> String? {
        guard combo.key_code != 0 else { return "" }
        guard MacKeycode.isUsableGlobalHotkey(combo) else {
            return "Tổ hợp phải có Control, Option hoặc Command. Riêng F1–F24 dùng được một mình."
        }
        return config.hotkeyRefusal(for: target.action, combo: combo)
    }
}

extension HotkeyCaptureTarget {
    var sheet: ActiveSheetKind {
        switch self {
        case .switchHotkey: return .captureSwitchHotkey
        case .convertHotkey: return .captureConvertHotkey
        case .undoHotkey: return .captureUndoHotkey
        case .convertSelectionHotkey: return .captureConvertSelectionHotkey
        }
    }
}
