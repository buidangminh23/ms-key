import AppKit
import SwiftUI

struct SettingsSheet: View {
    @ObservedObject var store: MSKeyStore
    let kind: ActiveSheetKind

    var body: some View {
        content
            .padding(16)
            .frame(width: width)
            .background(Palette.page)
            .environment(\.modeAccent, Palette.accent(vietnamese: store.effectiveVE))
    }

    private var width: CGFloat {
        switch kind {
        case .macros, .converter: return 560
        case .customKeymap, .userDict: return 520
        case .addMacro, .saveProfile, .confirmReset, .captureSwitchHotkey, .captureConvertHotkey,
             .captureUndoHotkey, .captureConvertSelectionHotkey:
            return 400
        }
    }

    private func close() { store.activeSheet = nil }

    @ViewBuilder private var content: some View {
        switch kind {
        case .macros: MacroTableSheet(store: store, close: close)
        case .addMacro: AddMacroSheet(store: store, close: close)
        case .userDict: DictionarySheet(store: store, close: close)
        case .customKeymap: KeymapSheet(store: store, close: close)
        case .converter: ConverterSheet(store: store, close: close)
        case .saveProfile: ProfileNameSheet(store: store, close: close)
        case .confirmReset: RestoreDefaultsSheet(store: store, close: close)
        case .captureSwitchHotkey: HotkeyCaptureSheet(store: store, target: .switchHotkey, close: close)
        case .captureConvertHotkey: HotkeyCaptureSheet(store: store, target: .convertHotkey, close: close)
        case .captureUndoHotkey: HotkeyCaptureSheet(store: store, target: .undoHotkey, close: close)
        case .captureConvertSelectionHotkey:
            HotkeyCaptureSheet(store: store, target: .convertSelectionHotkey, close: close)
        }
    }
}

private struct SheetTitle: View {
    let text: String

    var body: some View {
        Text(text)
            .font(.system(size: 14, weight: .semibold))
            .foregroundStyle(Palette.text)
            .accessibilityAddTraits(.isHeader)
    }
}

private struct SheetNotice: View {
    let text: String

    var body: some View {
        if !text.isEmpty {
            Text(text)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(Palette.text)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
        }
    }
}

private struct SheetFieldLabel: View {
    let text: String

    var body: some View {
        Text(text).font(.system(size: 14)).foregroundStyle(Palette.text).accessibilityHidden(true)
    }
}

private struct SheetList<Rows: View>: View {
    let emptyText: String?
    @ViewBuilder let rows: Rows

    var body: some View {
        ScrollView {
            LazyVStack(spacing: 0) { rows }
        }
        .frame(height: 224)
        .overlay {
            if let emptyText {
                Text(emptyText).font(.system(size: 14)).foregroundStyle(Palette.secondText)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: 12))
        .outlined(Palette.card, radius: 12)
    }
}

struct MacroDraft: Equatable {
    var shortcut = ""
    var expansion = ""

    init() {}

    init(editing item: MacroItem) {
        shortcut = item.shortcut
        expansion = MacroItem.escapeForEditing(item.expansion)
    }

    var typedShortcut: String { shortcut.trimmingCharacters(in: .whitespaces) }

    func replaced(in macros: [MacroItem]) -> MacroItem? {
        guard !typedShortcut.isEmpty, let index = MacroItem.findTyped(typedShortcut, in: macros) else { return nil }
        let content = MacroItem.unescapeFromEditing(expansion)
        return macros[index].expansion == content ? nil : macros[index]
    }

    static func replaceNotice(_ item: MacroItem) -> String {
        "“\(item.shortcut)” đang được thay bằng “\(MacroItem.oneLine(item.expansion))”."
    }

    @MainActor
    func save(to store: MSKeyStore) -> String? {
        var macros = store.config.macros
        let content = MacroItem.unescapeFromEditing(expansion)
        if let refusal = MacroItem.store(shortcut: typedShortcut, expansion: content, in: &macros) { return refusal }
        store.updateConfig { $0.macros = macros }
        return nil
    }
}

private struct MacroTableSheet: View {
    @ObservedObject var store: MSKeyStore
    let close: () -> Void
    @State private var query = ""
    @State private var draft = MacroDraft()
    @State private var notice = ""

    private var matches: [MacroItem] {
        let words = SettingsCatalog.fold(query.trimmingCharacters(in: .whitespacesAndNewlines))
        guard !words.isEmpty else { return store.config.macros }
        return store.config.macros.filter {
            SettingsCatalog.fold($0.shortcut).contains(words) || SettingsCatalog.fold($0.expansion).contains(words)
        }
    }

    var body: some View {
        let items = matches
        VStack(alignment: .leading, spacing: 12) {
            SheetTitle(text: "Bảng gõ tắt")
            SettingsTextField(placeholder: "Tìm từ viết tắt hoặc nội dung", text: $query)
            SheetList(emptyText: items.isEmpty ? emptyText : nil) {
                ForEach(items) { item in
                    row(item)
                    RowSeparator()
                }
            }
            HStack(alignment: .bottom, spacing: 8) {
                VStack(alignment: .leading, spacing: 4) {
                    SheetFieldLabel(text: "Từ viết tắt")
                    SettingsTextField(placeholder: "Từ viết tắt", text: $draft.shortcut, showsPlaceholder: false)
                }
                .frame(width: 128)
                VStack(alignment: .leading, spacing: 4) {
                    SheetFieldLabel(text: "Nội dung thay thế")
                    SettingsTextField(placeholder: "Nội dung thay thế", text: $draft.expansion, showsPlaceholder: false)
                }
            }
            SheetNotice(text: notice)
            HStack(spacing: 8) {
                Button("Nhập") { store.importMacros().map { notice = $0 } }
                Button("Xuất") { store.exportMacros().map { notice = $0 } }
                Spacer()
                Button("Đóng", action: close).keyboardShortcut(.cancelAction)
                Button("Lưu mục", action: save)
                    .buttonStyle(FlatButtonStyle(kind: .primary))
                    .keyboardShortcut(.defaultAction)
                    .disabled(draft.typedShortcut.isEmpty)
            }
            .buttonStyle(FlatButtonStyle(fill: Palette.card))
        }
        .onChange(of: draft) { _ in notice = "" }
    }

    private var emptyText: String {
        store.config.macros.isEmpty ? "Chưa có mục nào" : "Không có mục nào khớp"
    }

    private func row(_ item: MacroItem) -> some View {
        HStack(spacing: 8) {
            Button { draft = MacroDraft(editing: item) } label: {
                HStack(spacing: 12) {
                    KeyChip(text: item.shortcut).frame(width: 96, alignment: .leading)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(MacroItem.oneLine(item.expansion)).font(.system(size: 14)).foregroundStyle(Palette.text)
                        if !item.enabled {
                            Text(MacroItem.offLabel).font(.system(size: 12)).foregroundStyle(Palette.secondText)
                        }
                    }
                    .lineLimit(1)
                    Spacer(minLength: 0)
                }
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Sửa \(item.shortcut), \(MacroItem.oneLine(item.expansion))")
            Toggle(isOn: enabled(item)) { Text("Bật \(item.shortcut)") }
                .toggleStyle(SettingsSwitchStyle())
            Button { store.updateConfig { $0.macros.removeAll { $0.shortcut == item.shortcut } } } label: {
                Image(systemName: "trash")
            }
            .buttonStyle(FlatButtonStyle(kind: .icon))
            .help("Xoá \(item.shortcut)")
            .accessibilityLabel("Xoá \(item.shortcut)")
        }
        .padding(.leading, 16)
        .padding(.trailing, 8)
    }

    private func enabled(_ item: MacroItem) -> Binding<Bool> {
        Binding(
            get: { item.enabled },
            set: { value in
                store.updateConfig { config in
                    guard let index = config.macros.firstIndex(where: { $0.shortcut == item.shortcut }) else { return }
                    config.macros[index].enabled = value
                }
            }
        )
    }

    private func save() {
        if let refusal = draft.save(to: store) {
            notice = refusal
        } else {
            draft = MacroDraft()
        }
    }
}

private struct AddMacroSheet: View {
    @ObservedObject var store: MSKeyStore
    let close: () -> Void
    @State private var draft = MacroDraft()
    @State private var refusal = ""

    var body: some View {
        let replaced = draft.replaced(in: store.config.macros)
        VStack(alignment: .leading, spacing: 12) {
            SheetTitle(text: "Thêm mục gõ tắt")
            VStack(alignment: .leading, spacing: 4) {
                SheetFieldLabel(text: "Từ viết tắt")
                SettingsTextField(placeholder: "Từ viết tắt", text: $draft.shortcut, showsPlaceholder: false)
            }
            VStack(alignment: .leading, spacing: 4) {
                SheetFieldLabel(text: "Nội dung thay thế")
                SettingsTextField(placeholder: "Nội dung thay thế", text: $draft.expansion, showsPlaceholder: false)
            }
            SheetNotice(text: refusal.isEmpty ? replaced.map(MacroDraft.replaceNotice) ?? "" : refusal)
            HStack(spacing: 8) {
                Spacer()
                Button("Huỷ", action: close)
                    .buttonStyle(FlatButtonStyle(fill: Palette.card))
                    .keyboardShortcut(.cancelAction)
                Button(replaced == nil ? "Thêm" : "Thay thế") {
                    refusal = draft.save(to: store) ?? ""
                    if refusal.isEmpty { close() }
                }
                .buttonStyle(FlatButtonStyle(kind: .primary))
                .keyboardShortcut(.defaultAction)
                .disabled(draft.typedShortcut.isEmpty)
            }
        }
        .onChange(of: draft) { _ in refusal = "" }
    }
}

private struct DictionarySheet: View {
    @ObservedObject var store: MSKeyStore
    let close: () -> Void
    @State private var query = ""
    @State private var word = ""
    @State private var notice = ""
    @State private var asksToClear = false

    private var matches: [String] {
        let words = SettingsCatalog.fold(query.trimmingCharacters(in: .whitespacesAndNewlines))
        guard !words.isEmpty else { return store.config.user_dict_words }
        return store.config.user_dict_words.filter { SettingsCatalog.fold($0).contains(words) }
    }

    private var typedWord: String { word.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        let words = matches
        VStack(alignment: .leading, spacing: 12) {
            SheetTitle(text: "Từ điển cá nhân")
            HStack(spacing: 8) {
                SettingsTextField(placeholder: "Nhập từ cần giữ nguyên", text: $word)
                Button("Thêm từ", action: add)
                    .buttonStyle(FlatButtonStyle(kind: .primary))
                    .keyboardShortcut(.defaultAction)
                    .disabled(typedWord.isEmpty)
            }
            HStack(spacing: 8) {
                SettingsTextField(placeholder: "Tìm từ trong từ điển", text: $query)
                Button("Thêm từ Esc gần nhất") {
                    notice = store.addLastEscWordToUserDict().map { "Đã thêm \($0)" } ?? "Chưa có từ Esc gần nhất"
                }
            }
            SheetList(emptyText: words.isEmpty ? emptyText : nil) {
                ForEach(words, id: \.self) { item in
                    HStack(spacing: 8) {
                        Text(item).font(.system(size: 14)).foregroundStyle(Palette.text).lineLimit(1)
                        Spacer(minLength: 0)
                        Button { remove(item) } label: { Image(systemName: "trash") }
                            .buttonStyle(FlatButtonStyle(kind: .icon))
                            .help("Xoá \(item)")
                            .accessibilityLabel("Xoá \(item)")
                    }
                    .padding(.leading, 16)
                    .padding(.trailing, 8)
                    .frame(minHeight: 44)
                    RowSeparator()
                }
            }
            SheetNotice(text: notice)
            HStack(spacing: 8) {
                Button("Nhập") { store.importDictionary().map { notice = $0 } }
                Button("Xuất") { store.exportDictionary().map { notice = $0 } }
                Button("Xoá hết") { asksToClear = true }
                    .disabled(store.config.user_dict_words.isEmpty)
                Spacer()
                Button("Đóng", action: close).keyboardShortcut(.cancelAction)
            }
        }
        .buttonStyle(FlatButtonStyle(fill: Palette.card))
        .alert("Xoá hết \(store.config.user_dict_words.count) từ trong từ điển cá nhân?", isPresented: $asksToClear) {
            Button("Huỷ", role: .cancel) {}
            Button("Xoá hết", role: .destructive) { store.updateConfig { $0.user_dict_words.removeAll() } }
        }
    }

    private var emptyText: String {
        store.config.user_dict_words.isEmpty ? "Chưa có từ nào" : "Không có từ nào khớp"
    }

    private func add() {
        let added = typedWord
        store.updateConfig { config in
            guard !config.user_dict_words.contains(where: { $0.caseInsensitiveCompare(added) == .orderedSame }) else {
                return
            }
            config.user_dict_words.append(added)
        }
        word = ""
        notice = "Đã thêm \(added)"
    }

    private func remove(_ item: String) {
        store.updateConfig { config in
            config.user_dict_words.removeAll { $0.caseInsensitiveCompare(item) == .orderedSame }
        }
    }
}

private struct KeymapSheet: View {
    @ObservedObject var store: MSKeyStore
    let close: () -> Void
    @State private var map: CustomKeyMapModel

    private typealias Key = (label: String, path: WritableKeyPath<CustomKeyMapModel, String>)

    private static let columns: [[Key]] = [
        [
            ("Dấu sắc", \.acute), ("Dấu huyền", \.grave), ("Dấu hỏi", \.hook), ("Dấu ngã", \.tilde),
            ("Dấu nặng", \.dot), ("Xoá dấu", \.remove_tone), ("Chữ â", \.circumflex_a), ("Chữ ê", \.circumflex_e),
        ],
        [
            ("Chữ ô", \.circumflex_o), ("Chữ ơ", \.horn_o), ("Chữ ư", \.horn_u), ("Chữ ă", \.breve_a),
            ("Chữ đ", \.d_stroke), ("Gõ nhanh ư", \.quick_u_horn), ("Móc ơ nhanh", \.quick_o_horn_key),
            ("Móc ư nhanh", \.quick_u_horn_key),
        ],
    ]

    init(store: MSKeyStore, close: @escaping () -> Void) {
        self.store = store
        self.close = close
        _map = State(initialValue: store.config.custom_keymap)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            SheetTitle(text: "Phím của kiểu tự đặt")
            HStack(alignment: .top, spacing: 12) {
                ForEach(Self.columns.indices, id: \.self) { column in
                    VStack(spacing: 0) {
                        ForEach(Self.columns[column].indices, id: \.self) { index in
                            let key = Self.columns[column][index]
                            if index > 0 { RowSeparator() }
                            HStack(spacing: 8) {
                                Text(key.label).font(.system(size: 14)).foregroundStyle(Palette.text)
                                    .accessibilityHidden(true)
                                Spacer(minLength: 0)
                                SettingsTextField(
                                    placeholder: key.label, text: field(key.path), fill: Palette.page,
                                    alignment: .center, showsPlaceholder: false
                                )
                                .frame(width: 56)
                            }
                            .padding(.horizontal, 16)
                            .frame(height: 44)
                        }
                    }
                    .outlined(Palette.card, radius: 12)
                }
            }
            HStack(spacing: 8) {
                Button("Mặc định") { map = CustomKeyMapModel() }
                Spacer()
                Button("Đóng", action: close).keyboardShortcut(.cancelAction)
                Button("Lưu") {
                    store.updateConfig {
                        $0.custom_keymap = map.normalized()
                        $0.input_method = .custom
                    }
                    close()
                }
                .buttonStyle(FlatButtonStyle(kind: .primary))
                .keyboardShortcut(.defaultAction)
            }
            .buttonStyle(FlatButtonStyle(fill: Palette.card))
        }
    }

    private func field(_ path: WritableKeyPath<CustomKeyMapModel, String>) -> Binding<String> {
        Binding(get: { map[keyPath: path] }, set: { map[keyPath: path] = String($0.suffix(1)) })
    }
}

private struct ConverterSheet: View {
    @ObservedObject var store: MSKeyStore
    let close: () -> Void
    @State private var source: ConvertEncodingKind = .auto
    @State private var target: ConvertEncodingKind = .unicode
    @State private var caseTransform: CaseTransformKind = .none
    @State private var text: String
    @State private var notice = ""

    init(store: MSKeyStore, close: @escaping () -> Void) {
        self.store = store
        self.close = close
        _text = State(initialValue: store.readClipboard())
    }

    private var detected: String {
        source == .auto && !text.isEmpty ? "Nhận diện: \(RustEngine.detectCharset(text).label)" : ""
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            SheetTitle(text: "Bảng chuyển mã")
            VStack(spacing: 0) {
                row("Bảng mã nguồn", detail: detected, ConvertEncodingKind.allCases, $source, \.label)
                RowSeparator()
                row("Bảng mã đích", detail: "", ConvertEncodingKind.targetCases, $target, \.label)
                RowSeparator()
                row("Định dạng chữ", detail: "", Array(CaseTransformKind.allCases), $caseTransform, \.label)
            }
            .outlined(Palette.card, radius: 12)
            TextEditor(text: $text)
                .font(.system(size: 14))
                .foregroundStyle(Palette.text)
                .scrollContentBackground(.hidden)
                .padding(.horizontal, 8)
                .padding(.vertical, 12)
                .frame(height: 184)
                .outlined(Palette.card, radius: 12)
                .accessibilityLabel("Văn bản cần chuyển mã")
            SheetNotice(text: notice)
            HStack(spacing: 8) {
                Button("Đọc clipboard") {
                    text = store.readClipboard()
                    notice = ""
                }
                Spacer()
                Button("Đóng", action: close).keyboardShortcut(.cancelAction)
                Button("Chuyển mã và sao chép", action: convert)
                    .buttonStyle(FlatButtonStyle(kind: .primary))
                    .keyboardShortcut(.defaultAction)
                    .disabled(text.isEmpty)
            }
            .buttonStyle(FlatButtonStyle(fill: Palette.card))
        }
    }

    private func row<Kind: Identifiable & Equatable>(
        _ label: String, detail: String, _ kinds: [Kind], _ selection: Binding<Kind>, _ name: KeyPath<Kind, String>
    ) -> some View {
        SettingsRowLayout(label: label, detail: detail) {
            SettingsDropdown(
                title: label,
                options: kinds.map { SettingsOption(id: "\($0.id)", label: $0[keyPath: name]) },
                selection: "\(selection.wrappedValue.id)"
            ) { id in
                kinds.first { "\($0.id)" == id }.map { selection.wrappedValue = $0 }
            }
        }
    }

    private func convert() {
        text = RustEngine.convertWithEncoding(text, from: source, to: target, caseTransform: caseTransform)
        NSPasteboard.general.clearContents()
        let copied = NSPasteboard.general.setString(text, forType: .string)
        notice = copied ? "Đã chuyển mã và sao chép" : "Không sao chép được vào clipboard"
    }
}

private struct ProfileNameSheet: View {
    @ObservedObject var store: MSKeyStore
    let close: () -> Void
    @State private var name = ""

    private var typedName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        let isBuiltin = MSKeyConfig.isBuiltinProfileName(typedName)
        VStack(alignment: .leading, spacing: 12) {
            SheetTitle(text: "Lưu hồ sơ")
            VStack(alignment: .leading, spacing: 4) {
                SheetFieldLabel(text: "Tên hồ sơ")
                SettingsTextField(placeholder: "Tên hồ sơ", text: $name, showsPlaceholder: false)
            }
            SheetNotice(text: isBuiltin ? "\(typedName) là tên hồ sơ có sẵn. Hãy chọn tên khác." : "")
            HStack(spacing: 8) {
                Spacer()
                Button("Huỷ", action: close)
                    .buttonStyle(FlatButtonStyle(fill: Palette.card))
                    .keyboardShortcut(.cancelAction)
                Button("Lưu") {
                    if store.saveCurrentAsProfile(named: typedName) { close() }
                }
                .buttonStyle(FlatButtonStyle(kind: .primary))
                .keyboardShortcut(.defaultAction)
                .disabled(typedName.isEmpty || isBuiltin)
            }
        }
    }
}

private struct RestoreDefaultsSheet: View {
    @ObservedObject var store: MSKeyStore
    let close: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Đưa mọi cài đặt về mặc định? Bảng gõ tắt, từ điển cá nhân, hồ sơ và tệp đồng bộ được giữ nguyên.")
                .font(.system(size: 14))
                .foregroundStyle(Palette.text)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                Spacer()
                Button("Huỷ", action: close)
                    .buttonStyle(FlatButtonStyle(fill: Palette.card))
                    .keyboardShortcut(.cancelAction)
                Button("Khôi phục") {
                    store.resetDefaults()
                    close()
                }
                .buttonStyle(FlatButtonStyle(kind: .primary))
            }
        }
    }
}

struct HotkeyCaptureSheet: View {
    @ObservedObject var store: MSKeyStore
    let target: HotkeyCaptureTarget
    let close: () -> Void
    @State private var refused: HotkeyComboModel?
    @State private var monitor: Any?

    init(store: MSKeyStore, target: HotkeyCaptureTarget, refused: HotkeyComboModel? = nil, close: @escaping () -> Void) {
        self.store = store
        self.target = target
        self.close = close
        _refused = State(initialValue: refused)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 12) {
                Text(refused == nil ? "Đang dùng" : "Vừa nhấn").font(.system(size: 14)).foregroundStyle(Palette.text)
                Spacer(minLength: 0)
                KeyChips(combo: refused ?? store.config.storedHotkey(for: target.action))
            }
            .padding(.horizontal, 16)
            .frame(minHeight: 44)
            .outlined(Palette.card, radius: 12)
            Text("Nhấn tổ hợp phím mới, ví dụ Ctrl + Shift + F6.")
                .font(.system(size: 14))
                .foregroundStyle(Palette.text)
                .fixedSize(horizontal: false, vertical: true)
            SheetNotice(text: refused.flatMap {
                HotkeyCaptureOutcome.refusal(of: $0, for: target, in: store.config)
            } ?? "")
            HStack {
                Spacer()
                Button("Huỷ", action: close).buttonStyle(FlatButtonStyle(fill: Palette.card))
            }
        }
        .onAppear {
            guard monitor == nil else { return }
            monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
                handle(HotkeyCaptureOutcome.resolve(keyCode: event.keyCode, flags: event.modifierFlags))
                return nil
            }
        }
        .onDisappear {
            monitor.map(NSEvent.removeMonitor)
            monitor = nil
        }
    }

    private func handle(_ outcome: HotkeyCaptureOutcome) {
        switch outcome {
        case .dismiss: close()
        case .ignore: break
        case .capture(let combo):
            guard HotkeyCaptureOutcome.refusal(of: combo, for: target, in: store.config) == nil else {
                refused = combo
                return
            }
            store.updateConfig { $0.setHotkey(combo, for: target.action) }
            close()
        }
    }
}
