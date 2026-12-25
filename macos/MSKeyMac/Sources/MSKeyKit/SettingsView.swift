import AppKit
import SwiftUI

@MainActor
enum SettingsWindow {
    static let defaultSize = NSSize(width: 720, height: 640)
    static let minimumSize = NSSize(width: 640, height: 480)

    static func make(store: MSKeyStore) -> NSWindow {
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: defaultSize),
            styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: true
        )
        window.title = "MS Key"
        window.isReleasedWhenClosed = false
        window.titlebarAppearsTransparent = true
        window.backgroundColor = NSColor(Palette.navigation)
        window.contentViewController = NSHostingController(rootView: SettingsView(store: store))
        window.contentMinSize = minimumSize
        window.setContentSize(fittingSize(on: NSScreen.main))
        let accessory = NSTitlebarAccessoryViewController()
        accessory.layoutAttribute = .trailing
        let button = NSHostingView(rootView: ThemeButton(store: store))
        button.frame.size = button.fittingSize
        accessory.view = button
        window.addTitlebarAccessoryViewController(accessory)
        return window
    }

    private static func fittingSize(on screen: NSScreen?) -> NSSize {
        guard let available = screen?.visibleFrame.size else { return defaultSize }
        return NSSize(
            width: max(minimumSize.width, min(defaultSize.width, available.width)),
            height: max(minimumSize.height, min(defaultSize.height, available.height - 40))
        )
    }
}

struct ThemeButton: View {
    @ObservedObject var store: MSKeyStore
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let isDark = colorScheme == .dark
        let title = isDark ? "Chuyển sang giao diện sáng" : "Chuyển sang giao diện tối"
        Button { store.toggleTheme(isDark: isDark) } label: {
            Image(systemName: isDark ? "sun.max" : "moon").font(.system(size: 13))
                .frame(width: 24, height: 22)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(Palette.text)
        .padding(.trailing, 8)
        .help(title)
        .accessibilityLabel(title)
    }
}

public struct SettingsView: View {
    @ObservedObject var store: MSKeyStore
    @ObservedObject private var navigation: SettingsNavigation
    @ObservedObject private var updater = UpdateChecker.shared

    public init(store: MSKeyStore) {
        self.store = store
        self.navigation = store.navigation
    }

    public var body: some View {
        HStack(spacing: 0) {
            SettingsSidebar(store: store, navigation: navigation)
                .frame(width: 184)
                .frame(maxHeight: .infinity, alignment: .top)
                .background(Palette.navigation)
            page
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Palette.page)
        }
        .frame(minWidth: SettingsWindow.minimumSize.width, minHeight: SettingsWindow.minimumSize.height)
        .environment(\.modeAccent, Palette.accent(vietnamese: store.effectiveVE))
        .sheet(item: $store.activeSheet) { SettingsSheet(store: store, kind: $0) }
    }

    private var page: some View {
        let context = store.settingsContext(updater: updater)
        let groups = navigation.isSearching
            ? SettingsCatalog.search(navigation.query, in: context)
            : SettingsCatalog.groups(on: navigation.page, in: context)
        return ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    if let failure = store.saveFailure {
                        SaveFailureCard(failure: failure) { store.perform(.retrySave) }
                    }
                    ForEach(groups) { group in
                        SettingsGroupView(
                            store: store, group: group,
                            title: navigation.isSearching ? "\(group.page.label) · \(group.title)" : group.title,
                            reveal: { proxy.scrollTo($0) }
                        )
                    }
                    if groups.isEmpty {
                        Text("Không có cài đặt nào khớp")
                            .font(.system(size: 14))
                            .foregroundStyle(Palette.secondText)
                            .frame(maxWidth: .infinity)
                            .padding(.top, 48)
                    }
                }
                .padding(24)
            }
        }
        .id(navigation.isSearching ? "search" : navigation.page.rawValue)
    }
}

struct SaveFailureCard: View {
    let failure: ConfigSaveFailure
    let retry: () -> Void

    static let title = "Chưa lưu được thay đổi"

    var body: some View {
        SettingsRowLayout(
            label: Self.title,
            detail: "\((failure.path as NSString).abbreviatingWithTildeInPath)\n\(failure.reason)"
        ) {
            Button(SettingsAction.retrySave.label, action: retry).buttonStyle(FlatButtonStyle())
        }
        .outlined(Palette.card, radius: 12)
    }
}

private struct SettingsSidebar: View {
    @ObservedObject var store: MSKeyStore
    @ObservedObject var navigation: SettingsNavigation
    @FocusState private var focusedPage: SettingsPage?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button { store.toggleVE() } label: { modeLabel }
                .buttonStyle(ModeButtonStyle())
                .help("Chuyển giữa Tiếng Việt và Tiếng Anh")
                .accessibilityLabel(modeName)
                .accessibilityHint("Chuyển giữa Tiếng Việt và Tiếng Anh")
            SettingsTextField(
                placeholder: "Tìm cài đặt", text: $navigation.query, focusRequest: navigation.searchFocusRequest
            )
            .onExitCommand { navigation.query = "" }
            .padding(.top, 8)
            .padding(.bottom, 12)
            VStack(spacing: 4) {
                ForEach(SettingsPage.allCases) { page in
                    let isSelected = navigation.highlightedPage == page
                    Button { navigation.open(page) } label: {
                        HStack(spacing: 12) {
                            Image(systemName: page.symbol)
                                .font(.system(size: 15))
                                .foregroundStyle(
                                    isSelected ? Palette.accentIcon(vietnamese: store.effectiveVE) : Palette.secondText
                                )
                                .frame(width: 20)
                            Text(page.label)
                        }
                    }
                    .buttonStyle(NavigationButtonStyle(isSelected: isSelected))
                    .focused($focusedPage, equals: page)
                    .accessibilityAddTraits(isSelected ? .isSelected : [])
                }
            }
            .onMoveCommand { direction in
                switch direction {
                case .up: navigation.step(-1)
                case .down: navigation.step(1)
                default: return
                }
                focusedPage = navigation.page
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Mục cài đặt")
        }
        .padding(8)
        .background {
            Button("Tìm cài đặt") { navigation.focusSearch() }
                .keyboardShortcut("f", modifiers: .command)
                .focusable(false)
                .allowsHitTesting(false)
                .opacity(0)
                .accessibilityHidden(true)
        }
    }

    private var modeName: String { store.effectiveVE ? "Tiếng Việt" : "Tiếng Anh" }

    private var modeLabel: some View {
        HStack(spacing: 12) {
            Text(store.effectiveVE ? "V" : "E")
                .font(.system(size: 22, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 44, height: 40)
                .background(Palette.accent(vietnamese: store.effectiveVE), in: RoundedRectangle(cornerRadius: 8))
                .frame(height: 44, alignment: .top)
                .background(Palette.accentEdge(vietnamese: store.effectiveVE), in: RoundedRectangle(cornerRadius: 8))
            VStack(alignment: .leading, spacing: 2) {
                Text(modeName)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(Palette.text)
                Text(store.config.switchShortcutText)
                    .font(.system(size: 12))
                    .foregroundStyle(Palette.secondText)
                    .truncationMode(.tail)
            }
            .lineLimit(1)
        }
    }
}

private struct ModeButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        SidebarButtonBody(configuration: configuration, height: 64, inset: 8, isSelected: false)
    }
}

private struct NavigationButtonStyle: ButtonStyle {
    let isSelected: Bool

    func makeBody(configuration: Configuration) -> some View {
        SidebarButtonBody(configuration: configuration, height: 36, inset: 12, isSelected: isSelected)
    }
}

private struct SidebarButtonBody: View {
    let configuration: ButtonStyleConfiguration
    let height: CGFloat
    let inset: CGFloat
    let isSelected: Bool
    @Environment(\.isFocused) private var isFocused
    @State private var isHovered = false

    var body: some View {
        configuration.label
            .font(.system(size: 14, weight: isSelected ? .semibold : .regular))
            .foregroundStyle(Palette.text)
            .lineLimit(1)
            .padding(.horizontal, inset)
            .frame(maxWidth: .infinity, minHeight: height, maxHeight: height, alignment: .leading)
            .outlined(
                isSelected ? Palette.selected : isHovered ? Palette.hover : .clear,
                line: isSelected ? Palette.line : .clear
            )
            .contentShape(RoundedRectangle(cornerRadius: 8))
            .focusOutline(isFocused)
            .withoutSystemFocusEffect()
            .onHover { isHovered = $0 }
    }
}

struct SettingsGroupView: View {
    @ObservedObject var store: MSKeyStore
    let group: SettingsGroup
    let title: String
    let reveal: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            GroupHeading(title: title)
            VStack(spacing: 0) {
                ForEach(group.rows) { row in
                    if row.id != group.rows.first?.id { RowSeparator() }
                    SettingsRowView(store: store, row: row)
                        .id(row.id)
                        .environment(\.revealRow, { reveal(row.id) })
                }
            }
            .outlined(Palette.card, radius: 12)
        }
    }
}

struct SettingsRowLayout<Trailing: View>: View {
    let label: String
    var detail = ""
    var notice = ""
    var chip: String?
    @ViewBuilder let trailing: Trailing

    var body: some View {
        HStack(spacing: 12) {
            if let chip {
                KeyChip(text: chip)
                    .frame(width: 96, alignment: .leading)
                    .accessibilityLabel("Từ viết tắt \(chip)")
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(label)
                    .font(.system(size: 14))
                    .foregroundStyle(Palette.text)
                    .lineLimit(chip == nil ? 2 : 1)
                if !detail.isEmpty {
                    Text(detail)
                        .font(.system(size: 12))
                        .foregroundStyle(Palette.secondText)
                        .lineLimit(4)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if !notice.isEmpty {
                    Text(notice)
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(Palette.text)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 8) { trailing }
                .fixedSize()
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, minHeight: 44)
    }
}

struct SettingsRowView: View {
    @ObservedObject var store: MSKeyStore
    let row: SettingsRow

    var body: some View {
        content.disabled(!row.isEnabled).opacity(row.isEnabled ? 1 : 0.6)
    }

    @ViewBuilder private var content: some View {
        switch row.control {
        case .tryout:
            TypingPreviewCard(store: store).padding(16)
        case .segmented(let choice):
            SettingsSegments(
                title: row.label, options: choice.options(in: store.config),
                selection: choice.selection(in: store.config)
            ) { store.choose(choice, $0) }
                .padding(8)
        case .toggle(let keyPath):
            SettingsRowLayout(label: row.label, detail: row.detail, notice: row.notice) {
                Toggle(isOn: store.binding(keyPath)) { Text(row.label) }
                    .toggleStyle(SettingsSwitchStyle())
                    .accessibilityHint(row.detail)
            }
        case .choice(let choice, let actions):
            SettingsRowLayout(label: row.label, detail: row.detail, notice: row.notice) {
                SettingsDropdown(
                    title: row.label, options: choice.options(in: store.config),
                    selection: choice.selection(in: store.config)
                ) { store.choose(choice, $0) }
                buttons(actions)
            }
        case .hotkey(let target):
            let combo = store.config.storedHotkey(for: target.action)
            SettingsRowLayout(label: row.label, detail: row.detail, notice: row.notice) {
                Button { store.activeSheet = target.sheet } label: { KeyChips(combo: combo) }
                    .buttonStyle(ChipButtonStyle())
                    .accessibilityLabel("Đổi phím: \(row.label)")
                    .accessibilityValue(combo.displayText)
            }
        case .macro(let item):
            SettingsRowLayout(label: row.label, detail: row.detail, chip: item.shortcut) {
                Button { store.removeMacro(item) } label: { Image(systemName: "trash") }
                    .buttonStyle(FlatButtonStyle(kind: .icon))
                    .help("Xoá \(item.shortcut)")
                    .accessibilityLabel("Xoá \(item.shortcut)")
            }
        case .actions(let actions):
            SettingsRowLayout(label: row.label, detail: row.detail, notice: row.notice) { buttons(actions) }
        }
    }

    private func buttons(_ actions: [SettingsAction]) -> some View {
        ForEach(actions, id: \.self) { action in
            Button(action.label) { store.perform(action) }
                .buttonStyle(FlatButtonStyle())
                .accessibilityLabel("\(action.label): \(row.label)")
        }
    }
}

private struct TypingPreviewCard: View {
    @ObservedObject var store: MSKeyStore
    @State private var isFocused = false

    var body: some View {
        TypingPreviewField(
            config: store.config, accent: Palette.accent(vietnamese: store.effectiveVE)
        ) { focused in
            store.tapManager.setSandboxFocused(focused)
            DispatchQueue.main.async { isFocused = focused }
        }
        .frame(height: TypingPreviewTextView.height)
        .outlined(Palette.page)
        .focusOutline(isFocused)
    }
}
