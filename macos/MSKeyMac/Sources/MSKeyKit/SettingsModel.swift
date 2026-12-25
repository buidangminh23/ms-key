import Foundation

enum SettingsPage: String, CaseIterable, Identifiable, Sendable {
    case typing, tone, macros, hotkeys, compat, system

    var id: String { rawValue }

    var label: String {
        switch self {
        case .typing: return "Gõ phím"
        case .tone: return "Dấu và chính tả"
        case .macros: return "Gõ tắt"
        case .hotkeys: return "Phím tắt"
        case .compat: return "Tương thích"
        case .system: return "Hệ thống"
        }
    }

    var symbol: String {
        switch self {
        case .typing: return "keyboard"
        case .tone: return "textformat"
        case .macros: return "bolt"
        case .hotkeys: return "command"
        case .compat: return "square.grid.2x2"
        case .system: return "gearshape"
        }
    }
}

struct SettingsOption: Identifiable, Equatable, Sendable {
    let id: String
    let label: String
}

enum SettingsChoice: CaseIterable, Sendable {
    case method, charset, profile, switchPreset, holdKey, mechanism, delay, theme

    static let delays: [UInt8] = [0, 5, 10]

    func options(in config: MSKeyConfig) -> [SettingsOption] {
        switch self {
        case .method:
            return InputMethodKind.settingsOrder.map { SettingsOption(id: $0.rawValue, label: $0.label) }
        case .charset:
            return CharsetKind.settingsOrder.map { SettingsOption(id: $0.rawValue, label: $0.label) }
        case .profile:
            return config.allProfileNames().map { SettingsOption(id: $0, label: $0) }
        case .switchPreset:
            return SwitchPresetKind.allCases.map { SettingsOption(id: $0.rawValue, label: $0.label) }
        case .holdKey:
            return HoldEnglishKey.allCases.map { SettingsOption(id: $0.rawValue, label: $0.label) }
        case .mechanism:
            return MechanismKind.allCases.map { SettingsOption(id: $0.rawValue, label: $0.label) }
        case .delay:
            return Set(Self.delays + [config.send_delay_ms]).sorted().map {
                SettingsOption(id: String($0), label: "\($0) ms")
            }
        case .theme:
            return ThemeModeKind.allCases.map { SettingsOption(id: $0.rawValue, label: $0.label) }
        }
    }

    func selection(in config: MSKeyConfig) -> String {
        switch self {
        case .method: return config.input_method.rawValue
        case .charset: return config.charset.rawValue
        case .profile:
            let names = config.allProfileNames()
            return names.first { $0.caseInsensitiveCompare(config.activeProfile) == .orderedSame } ?? config.activeProfile
        case .switchPreset: return config.switch_preset.rawValue
        case .holdKey: return config.holdEnglishKey.rawValue
        case .mechanism: return config.mechanism.rawValue
        case .delay: return String(config.send_delay_ms)
        case .theme: return config.theme.rawValue
        }
    }
}

enum SettingsAction: Hashable, Sendable {
    case retrySave
    case saveProfile, deleteProfile, editKeymap
    case openDictionary
    case openMacros, addMacro, importMacros, exportMacros, undoMacro
    case openConverter
    case grantAccessibility
    case chooseSync, clearSync
    case importConfig, exportConfig, importEVKey, openConfigFolder, restoreDefaults
    case checkUpdate, installUpdate(String)
    case quit

    var label: String {
        switch self {
        case .retrySave: return "Thử lại"
        case .saveProfile: return "Lưu hồ sơ"
        case .deleteProfile: return "Xoá"
        case .editKeymap: return "Sửa phím"
        case .openDictionary, .openConverter, .openConfigFolder: return "Mở"
        case .openMacros: return "Mở bảng"
        case .addMacro: return "Thêm"
        case .importMacros, .importConfig, .importEVKey: return "Nhập"
        case .exportMacros, .exportConfig: return "Xuất"
        case .undoMacro: return "Hoàn tác"
        case .grantAccessibility: return "Cấp quyền"
        case .chooseSync: return "Chọn tệp"
        case .clearSync: return "Tắt"
        case .restoreDefaults: return "Khôi phục"
        case .checkUpdate: return "Kiểm tra bản mới"
        case .installUpdate(let version): return "Cài bản \(version)"
        case .quit: return "Thoát"
        }
    }

    var sheet: ActiveSheetKind? {
        switch self {
        case .saveProfile: return .saveProfile
        case .editKeymap: return .customKeymap
        case .openDictionary: return .userDict
        case .openMacros: return .macros
        case .addMacro: return .addMacro
        case .openConverter: return .converter
        case .restoreDefaults: return .confirmReset
        default: return nil
        }
    }
}

enum SettingsControl {
    case tryout
    case segmented(SettingsChoice)
    case toggle(WritableKeyPath<MSKeyConfig, Bool>)
    case choice(SettingsChoice, [SettingsAction])
    case hotkey(HotkeyCaptureTarget)
    case macro(MacroItem)
    case actions([SettingsAction])
}

struct SettingsRow: Identifiable {
    let id: String
    let label: String
    var detail = ""
    var notice = ""
    var isEnabled = true
    var isSearchable = true
    let control: SettingsControl
}

struct SettingsGroup: Identifiable {
    let page: SettingsPage
    let title: String
    let rows: [SettingsRow]

    var id: String { "\(page.rawValue).\(title)" }
}

struct RemovedMacro: Equatable, Sendable {
    let item: MacroItem
    let index: Int
}

struct SettingsContext {
    var config: MSKeyConfig
    var accessibilityGranted = true
    var version = ""
    var updateStatus = ""
    var installableVersion: String?
    var autoStartNotice = ""
    var refusedPreset: SwitchPresetKind?
    var removedMacro: RemovedMacro?
    var notices: [String: String] = [:]
}

enum SettingsCatalog {
    static let shownMacros = 5
    static let macroSummaryID = "macro_summary"
    static let backupID = "backup"

    static func fold(_ text: String) -> String {
        text.lowercased()
            .folding(options: [.diacriticInsensitive, .widthInsensitive], locale: Locale(identifier: "vi_VN"))
            .replacingOccurrences(of: "đ", with: "d")
    }

    static func groups(on page: SettingsPage, in context: SettingsContext) -> [SettingsGroup] {
        let groups: [SettingsGroup]
        switch page {
        case .typing: groups = typing(context)
        case .tone: groups = tone(context)
        case .macros: groups = macros(context)
        case .hotkeys: groups = hotkeys(context)
        case .compat: groups = compat(context)
        case .system: groups = system(context)
        }
        return groups
    }

    static func allGroups(in context: SettingsContext) -> [SettingsGroup] {
        SettingsPage.allCases.flatMap { groups(on: $0, in: context) }
    }

    static func search(_ query: String, in context: SettingsContext) -> [SettingsGroup] {
        let words = fold(query).split(whereSeparator: \.isWhitespace).joined(separator: " ")
        guard !words.isEmpty else { return [] }
        return allGroups(in: context).compactMap { group in
            let heading = [group.page.label, group.title].map(fold)
            let rows = group.rows.filter { row in
                row.isSearchable && (heading + [fold(row.label), fold(row.detail)]).contains { $0.contains(words) }
            }
            guard !rows.isEmpty else { return nil }
            return SettingsGroup(page: group.page, title: group.title, rows: rows)
        }
    }

    private static func toggle(
        _ id: String, _ label: String, _ detail: String = "", _ keyPath: WritableKeyPath<MSKeyConfig, Bool>
    ) -> SettingsRow {
        SettingsRow(id: id, label: label, detail: detail, control: .toggle(keyPath))
    }

    private static func typing(_ context: SettingsContext) -> [SettingsGroup] {
        let config = context.config
        var profileActions: [SettingsAction] = [.saveProfile]
        if config.hasCustomProfile(named: config.activeProfile) { profileActions.append(.deleteProfile) }
        return [
            SettingsGroup(page: .typing, title: "Gõ thử", rows: [
                SettingsRow(id: "tryout", label: "Gõ thử", control: .tryout),
            ]),
            SettingsGroup(page: .typing, title: "Kiểu gõ", rows: [
                SettingsRow(id: "input_method", label: "Kiểu gõ", control: .segmented(.method)),
            ]),
            SettingsGroup(page: .typing, title: "Đang dùng", rows: [
                SettingsRow(id: "charset", label: "Bảng mã", control: .choice(.charset, [])),
                SettingsRow(id: "active_profile", label: "Hồ sơ", control: .choice(.profile, profileActions)),
                SettingsRow(id: "custom_keymap", label: "Phím của kiểu tự đặt", control: .actions([.editKeymap])),
            ]),
        ]
    }

    private static func tone(_ context: SettingsContext) -> [SettingsGroup] {
        [
            SettingsGroup(page: .tone, title: "Bỏ dấu", rows: [
                toggle("modern_tone", "Đặt dấu kiểu mới", "oà, uý", \.modern_tone),
                toggle("free_tone", "Đặt dấu tự do", "gõ dấu ở cuối từ", \.free_tone),
                toggle("auto_capitalize_sentence", "Viết hoa đầu câu", "", \.auto_capitalize_sentence),
            ]),
            SettingsGroup(page: .tone, title: "Chính tả", rows: [
                toggle("spelling_check", "Kiểm tra chính tả", "", \.spelling_check),
                toggle("auto_restore_wrong_word", "Trả lại phím gốc khi từ sai", "", \.auto_restore_wrong_word),
                toggle("esc_restore", "Esc trả lại từ gốc", "", \.esc_restore),
                toggle("smart_code_bypass", "Bỏ qua từ kỹ thuật và code", "", \.smartCodeBypass),
                toggle("allow_fjwz", "Cho phép f, j, w, z", "", \.allow_fjwz),
                toggle("reedit_surrounding_word", "Sửa tiếp từ trước con trỏ", "", \.reeditSurroundingWord),
                SettingsRow(
                    id: "user_dict_words", label: "Từ điển cá nhân",
                    detail: "\(context.config.user_dict_words.count) từ", control: .actions([.openDictionary])
                ),
            ]),
            SettingsGroup(page: .tone, title: "Gõ nhanh", rows: [
                toggle("quick_w_to_u_horn", "w thành ư", "", \.quick_w_to_u_horn),
                toggle("quick_brackets", "[ thành ơ, ] thành ư", "", \.quick_brackets),
                toggle("quick_telex", "Phụ âm kép", "cc → ch, tt → th", \.quick_telex),
                toggle("quick_start_consonant", "Phụ âm đầu", "f → ph, j → gi, w → qu", \.quick_start_consonant),
                toggle("quick_end_consonant", "Phụ âm cuối", "g → ng, h → nh, k → ch", \.quick_end_consonant),
            ]),
        ]
    }

    private static func macros(_ context: SettingsContext) -> [SettingsGroup] {
        let items = context.config.macros
        var rows = items.prefix(shownMacros).map { item in
            SettingsRow(
                id: "macro.\(item.shortcut)", label: MacroItem.oneLine(item.expansion),
                detail: item.enabled ? "" : MacroItem.offLabel, isSearchable: false, control: .macro(item)
            )
        }
        if let removed = context.removedMacro {
            rows.append(SettingsRow(
                id: "macro_undo", label: "Đã xoá \(removed.item.shortcut)", isSearchable: false,
                control: .actions([.undoMacro])
            ))
        }
        rows.append(SettingsRow(
            id: macroSummaryID, label: items.isEmpty ? "Chưa có mục nào" : "\(items.count) mục",
            notice: context.notices[macroSummaryID] ?? "",
            control: .actions([.openMacros, .addMacro, .importMacros, .exportMacros])
        ))
        return [
            SettingsGroup(page: .macros, title: "Bảng gõ tắt", rows: rows),
            SettingsGroup(page: .macros, title: "Cách dùng", rows: [
                toggle("macro_enabled", "Bật gõ tắt", "", \.macro_enabled),
                toggle("macro_when_english", "Dùng cả khi gõ Tiếng Anh", "", \.macro_when_english),
                toggle("macro_trigger_tab_only", "Chỉ bung khi bấm Tab", "", \.macroTriggerTabOnly),
            ]),
        ]
    }

    private static func hotkeys(_ context: SettingsContext) -> [SettingsGroup] {
        [
            SettingsGroup(page: .hotkeys, title: "Chuyển Việt / Anh", rows: [
                SettingsRow(
                    id: "switch_preset", label: "Phím chuyển",
                    notice: context.refusedPreset.flatMap(context.config.switchPresetRefusal) ?? "",
                    control: .choice(.switchPreset, [])
                ),
                SettingsRow(id: "custom_switch_hotkey", label: "Phím tự chọn", control: .hotkey(.switchHotkey)),
                SettingsRow(id: "hold_english_key", label: "Giữ để gõ Tiếng Anh", control: .choice(.holdKey, [])),
                toggle("quick_capslock_switch", "Bấm nhanh Caps Lock để chuyển", "", \.quickCapslockSwitch),
            ]),
            SettingsGroup(page: .hotkeys, title: "Công cụ", rows: [
                SettingsRow(id: "clipboard_convert_hotkey", label: "Chuyển mã clipboard", control: .hotkey(.convertHotkey)),
                SettingsRow(
                    id: "convert_selection_hotkey", label: "Chuyển đổi vùng chọn", control: .hotkey(.convertSelectionHotkey)
                ),
                SettingsRow(id: "undo_last_word_hotkey", label: "Hoàn tác từ vừa gõ", control: .hotkey(.undoHotkey)),
                SettingsRow(id: "converter", label: "Bảng chuyển mã", control: .actions([.openConverter])),
            ]),
        ]
    }

    private static func compat(_ context: SettingsContext) -> [SettingsGroup] {
        [
            SettingsGroup(page: .compat, title: "Cách gửi chữ", rows: [
                SettingsRow(id: "mechanism", label: "Cơ chế", control: .choice(.mechanism, [])),
                SettingsRow(id: "send_delay_ms", label: "Độ trễ", control: .choice(.delay, [])),
                toggle("use_clipboard_send", "Gửi qua clipboard", "", \.use_clipboard_send),
                toggle("standard_key_send", "Gửi phím chuẩn", "", \.standard_key_send),
            ]),
            SettingsGroup(page: .compat, title: "Trình duyệt và ứng dụng", rows: [
                toggle("fix_browser_suggest_1", "Sửa lỗi gợi ý, cách 1", "Chrome, Edge, Terminal", \.fix_browser_suggest_1),
                toggle("fix_browser_suggest_2", "Sửa lỗi gợi ý, cách 2", "", \.fix_browser_suggest_2),
                toggle("disable_on_non_us_layout", "Tắt khi bàn phím không phải US", "", \.disable_on_non_us_layout),
            ]),
        ]
    }

    private static func system(_ context: SettingsContext) -> [SettingsGroup] {
        let config = context.config
        var groups: [SettingsGroup] = []
        if !context.accessibilityGranted {
            groups.append(SettingsGroup(page: .system, title: "Quyền", rows: [
                SettingsRow(
                    id: "accessibility", label: "Quyền Trợ năng",
                    detail: "Cần để gõ Tiếng Việt trong ứng dụng khác", control: .actions([.grantAccessibility])
                ),
            ]))
        }
        var caret = toggle("show_caret_osd", "Hiện V/E cạnh con trỏ", "", \.showCaretOsd)
        caret.isEnabled = config.show_switch_osd
        var autoStart = toggle("auto_start", "Khởi động cùng máy", "", \.auto_start)
        autoStart.notice = context.autoStartNotice
        let syncPath = config.syncConfigPath
        let update = context.installableVersion.map(SettingsAction.installUpdate) ?? .checkUpdate
        groups += [
            SettingsGroup(page: .system, title: "Giao diện", rows: [
                SettingsRow(id: "theme", label: "Màu", control: .choice(.theme, [])),
                toggle("show_switch_osd", "Hiện khung V/E khi chuyển", "", \.show_switch_osd),
                caret,
                toggle("beep_on_switch", "Âm báo khi chuyển", "", \.beep_on_switch),
            ]),
            SettingsGroup(page: .system, title: "Khởi động", rows: [
                autoStart,
                toggle("show_on_startup", "Mở cửa sổ này khi khởi động", "", \.show_on_startup),
            ]),
            SettingsGroup(page: .system, title: "Dữ liệu", rows: [
                SettingsRow(
                    id: "sync_config_path", label: "Đồng bộ giữa các máy",
                    detail: syncPath.isEmpty ? "Chưa chọn" : (syncPath as NSString).abbreviatingWithTildeInPath,
                    control: .actions(syncPath.isEmpty ? [.chooseSync] : [.chooseSync, .clearSync])
                ),
                SettingsRow(
                    id: backupID, label: "Sao lưu", notice: context.notices[backupID] ?? "",
                    control: .actions([.importConfig, .exportConfig])
                ),
                SettingsRow(id: "evkey", label: "Lấy cài đặt từ EVKey", control: .actions([.importEVKey])),
                SettingsRow(id: "config_folder", label: "Thư mục cấu hình", control: .actions([.openConfigFolder])),
                SettingsRow(id: "defaults", label: "Đưa về mặc định", control: .actions([.restoreDefaults])),
            ]),
            SettingsGroup(page: .system, title: "Phiên bản", rows: [
                SettingsRow(
                    id: "version", label: "MS Key \(context.version)", detail: context.updateStatus,
                    control: .actions([update])
                ),
                toggle("check_updates_on_start", "Tự kiểm tra bản mới", "", \.checkUpdatesOnStart),
                SettingsRow(id: "quit", label: "Thoát MS Key", control: .actions([.quit])),
            ]),
        ]
        return groups
    }
}

@MainActor
final class SettingsNavigation: ObservableObject {
    @Published private(set) var page: SettingsPage = .typing
    @Published var query = ""
    @Published private(set) var searchFocusRequest = 0
    @Published var removedMacro: RemovedMacro?
    @Published var refusedPreset: SwitchPresetKind?
    @Published var notices: [String: String] = [:]

    var isSearching: Bool { !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    var highlightedPage: SettingsPage? { isSearching ? nil : page }

    func open(_ target: SettingsPage) {
        query = ""
        guard target != page else { return }
        page = target
        removedMacro = nil
        refusedPreset = nil
        notices = [:]
    }

    func step(_ offset: Int) {
        let pages = SettingsPage.allCases
        guard let index = pages.firstIndex(of: page), pages.indices.contains(index + offset) else { return }
        open(pages[index + offset])
    }

    func focusSearch() { searchFocusRequest += 1 }
}

extension InputMethodKind {
    static let settingsOrder: [InputMethodKind] = [.telex, .vni, .viqr, .simpleTelex, .custom]
}

extension CharsetKind {
    static let settingsOrder: [CharsetKind] = [.unicode, .unicodeComposite, .tcvn3, .vniWindows]
}

extension SwitchPresetKind {
    var label: String {
        switch self {
        case .ctrlShift: return "Ctrl + Shift"
        case .altZ: return "Option + Z"
        case .ctrlSpace: return "Ctrl + Space"
        case .shiftShift: return "Shift + Shift"
        case .custom: return "Phím tự chọn"
        }
    }
}

extension MacroItem {
    static let offLabel = "Đang tắt"
    private static let previewLimit = 200

    static func oneLine(_ text: String) -> String {
        let flat = text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return flat.count > previewLimit ? "\(flat.prefix(previewLimit))…" : flat
    }
}

extension MSKeyConfig {
    var switchShortcutText: String {
        switch_preset == .custom ? custom_switch_hotkey.displayText : switch_preset.label
    }
}
