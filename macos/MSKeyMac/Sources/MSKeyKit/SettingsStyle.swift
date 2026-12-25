import AppKit
import SwiftUI

enum Palette {
    static let page = color(0xF6F5F3, 0x1C1B1A, contrast: .windowBackgroundColor)
    static let navigation = color(0xECEAE6, 0x151413, contrast: .windowBackgroundColor)
    static let card = color(0xFFFFFF, 0x262523, contrast: .textBackgroundColor)
    static let line = color(0xDEDBD5, 0x3A3835, contrast: .labelColor)
    static let text = color(0x1F1D1A, 0xF2F0EC, contrast: .labelColor)
    static let secondText = color(0x66625B, 0xABA69D, contrast: .labelColor)
    static let hover = color(0xE3E0DA, 0x2B2927, contrast: .unemphasizedSelectedContentBackgroundColor)
    static let selected = color(0xFFFFFF, 0x33312E, contrast: .textBackgroundColor)
    static let keycap = color(0xFFFFFF, 0x33312E, contrast: .textBackgroundColor)
    static let keycapEdge = color(0xC9C5BD, 0x55514B, contrast: .labelColor)
    static let switchOff = color(0x8D887F, 0x77726A, contrast: .secondaryLabelColor)
    static let vietnamese = color(0xD13438, 0xD13438, contrast: .systemRed)
    static let vietnameseEdge = color(0xA5282C, 0x9C262A, contrast: .labelColor)
    static let vietnameseIcon = color(0xD13438, 0xF2777A, contrast: .systemRed)
    static let english = color(0x0067B8, 0x2B88D8, contrast: .systemBlue)
    static let englishEdge = color(0x004E8C, 0x1C629E, contrast: .labelColor)

    static func accent(vietnamese isVietnamese: Bool) -> Color { isVietnamese ? vietnamese : english }
    static func accentEdge(vietnamese isVietnamese: Bool) -> Color { isVietnamese ? vietnameseEdge : englishEdge }
    static func accentIcon(vietnamese isVietnamese: Bool) -> Color { isVietnamese ? vietnameseIcon : english }

    private static func color(_ light: UInt32, _ dark: UInt32, contrast: NSColor) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            switch appearance.bestMatch(from: [
                .aqua, .darkAqua, .accessibilityHighContrastAqua, .accessibilityHighContrastDarkAqua,
            ]) {
            case .accessibilityHighContrastAqua, .accessibilityHighContrastDarkAqua: return contrast
            case .darkAqua: return rgb(dark)
            default: return rgb(light)
            }
        })
    }

    private static func rgb(_ value: UInt32) -> NSColor {
        NSColor(
            srgbRed: CGFloat(value >> 16 & 0xFF) / 255, green: CGFloat(value >> 8 & 0xFF) / 255,
            blue: CGFloat(value & 0xFF) / 255, alpha: 1
        )
    }
}

extension ThemeModeKind {
    var appearance: NSAppearance? {
        switch self {
        case .system: return nil
        case .light: return NSAppearance(named: .aqua)
        case .dark: return NSAppearance(named: .darkAqua)
        }
    }
}

private struct FocusRowKey: EnvironmentKey {
    static var defaultValue: () -> Void { {} }
}

private struct AccentKey: EnvironmentKey {
    static var defaultValue: Color { Palette.vietnamese }
}

extension EnvironmentValues {
    var revealRow: () -> Void {
        get { self[FocusRowKey.self] }
        set { self[FocusRowKey.self] = newValue }
    }

    var modeAccent: Color {
        get { self[AccentKey.self] }
        set { self[AccentKey.self] = newValue }
    }
}

struct FocusOutline: ViewModifier {
    let radius: CGFloat
    let isFocused: Bool
    @Environment(\.revealRow) private var revealRow

    func body(content: Content) -> some View {
        content
            .overlay {
                if isFocused {
                    RoundedRectangle(cornerRadius: radius + 3)
                        .strokeBorder(Palette.english, lineWidth: 2)
                        .padding(-3)
                        .allowsHitTesting(false)
                }
            }
            .onChange(of: isFocused) { focused in
                if focused { revealRow() }
            }
    }
}

extension View {
    func focusOutline(_ isFocused: Bool, radius: CGFloat = 8) -> some View {
        modifier(FocusOutline(radius: radius, isFocused: isFocused))
    }

    @ViewBuilder
    func withoutSystemFocusEffect() -> some View {
        if #available(macOS 14.0, *) {
            focusEffectDisabled()
        } else {
            self
        }
    }

    func outlined(_ fill: Color, radius: CGFloat = 8, line: Color = Palette.line) -> some View {
        background(fill, in: RoundedRectangle(cornerRadius: radius))
            .overlay {
                RoundedRectangle(cornerRadius: radius).strokeBorder(line, lineWidth: 1).allowsHitTesting(false)
            }
    }

    func settingsCard() -> some View {
        frame(maxWidth: .infinity, alignment: .leading)
            .padding(16)
            .outlined(Palette.card, radius: 12)
    }
}

struct FlatButtonStyle: ButtonStyle {
    enum Kind { case plain, primary, icon }

    var kind: Kind = .plain
    var fill: Color = Palette.page

    func makeBody(configuration: Configuration) -> some View {
        FlatButtonBody(kind: kind, fill: fill, configuration: configuration)
    }
}

private struct FlatButtonBody: View {
    let kind: FlatButtonStyle.Kind
    let fill: Color
    let configuration: ButtonStyleConfiguration
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.isFocused) private var isFocused
    @State private var isHovered = false

    var body: some View {
        configuration.label
            .font(.system(size: 14, weight: kind == .primary ? .semibold : .regular))
            .foregroundStyle(isFilled ? Palette.page : kind == .primary ? Palette.secondText : Palette.text)
            .lineLimit(1)
            .fixedSize()
            .padding(.horizontal, kind == .icon ? 0 : 12)
            .frame(minWidth: 32, minHeight: 32)
            .outlined(background, line: kind == .icon ? .clear : isFilled ? Palette.text : Palette.line)
            .opacity(configuration.isPressed ? 0.72 : isEnabled || kind == .primary ? 1 : 0.45)
            .contentShape(RoundedRectangle(cornerRadius: 8))
            .focusOutline(isFocused)
            .withoutSystemFocusEffect()
            .onHover { isHovered = $0 }
    }

    private var isFilled: Bool { kind == .primary && isEnabled }

    private var background: Color {
        if kind == .primary { return isEnabled ? Palette.text : Palette.hover }
        if isHovered && isEnabled { return Palette.hover }
        return kind == .icon ? .clear : fill
    }
}

struct SettingsSwitchStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button { configuration.isOn.toggle() } label: { EmptyView() }
            .buttonStyle(SwitchButtonStyle(isOn: configuration.isOn))
            .accessibilityRepresentation {
                Toggle(isOn: configuration.$isOn) { configuration.label }.toggleStyle(.switch)
            }
    }
}

private struct SwitchButtonStyle: ButtonStyle {
    let isOn: Bool

    func makeBody(configuration: Configuration) -> some View {
        SwitchBody(isOn: isOn)
    }
}

private struct SwitchBody: View {
    let isOn: Bool
    @Environment(\.modeAccent) private var accent
    @Environment(\.isFocused) private var isFocused
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        Capsule()
            .fill(isOn ? accent : Palette.switchOff)
            .frame(width: 40, height: 22)
            .overlay(alignment: isOn ? .trailing : .leading) {
                Circle().fill(.white).frame(width: 16, height: 16).padding(3)
            }
            .animation(reduceMotion ? nil : .easeOut(duration: 0.12), value: isOn)
            .opacity(isEnabled ? 1 : 0.45)
            .contentShape(Capsule())
            .focusOutline(isFocused, radius: 11)
            .withoutSystemFocusEffect()
    }
}

struct SettingsDropdown: View {
    let title: String
    let options: [SettingsOption]
    let selection: String
    let pick: @MainActor @Sendable (String) -> Void
    @State private var popup = DropdownPopup()

    var body: some View {
        Button { popup.open(options, selection: selection, pick: pick) } label: { Text(selectedLabel) }
            .buttonStyle(DropdownButtonStyle())
            .background(DropdownAnchor(popup: popup))
            .fixedSize()
            .accessibilityRepresentation {
                Picker(title, selection: Binding(get: { selection }, set: { pick($0) })) {
                    ForEach(options) { Text($0.label).tag($0.id) }
                }
                .pickerStyle(.menu)
            }
    }

    private var selectedLabel: String {
        options.first { $0.id == selection }?.label ?? selection
    }
}

@MainActor
final class DropdownPopup: NSObject {
    weak var anchor: NSView?
    private var pick: ((String) -> Void)?

    static func menu(for options: [SettingsOption], selection: String, target: AnyObject?, action: Selector?) -> NSMenu {
        let menu = NSMenu()
        menu.autoenablesItems = false
        for option in options {
            let item = NSMenuItem(title: option.label, action: action, keyEquivalent: "")
            item.target = target
            item.representedObject = option.id
            item.state = option.id == selection ? .on : .off
            menu.addItem(item)
        }
        return menu
    }

    func open(_ options: [SettingsOption], selection: String, pick: @escaping (String) -> Void) {
        guard let anchor else { return }
        self.pick = pick
        let menu = Self.menu(for: options, selection: selection, target: self, action: #selector(choose))
        menu.minimumWidth = anchor.bounds.width
        menu.popUp(positioning: nil, at: NSPoint(x: 0, y: anchor.isFlipped ? anchor.bounds.maxY + 4 : -4), in: anchor)
    }

    @objc private func choose(_ item: NSMenuItem) {
        guard let id = item.representedObject as? String else { return }
        pick?(id)
    }
}

private struct DropdownAnchor: NSViewRepresentable {
    let popup: DropdownPopup

    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        popup.anchor = view
        return view
    }

    func updateNSView(_ view: NSView, context: Context) { popup.anchor = view }
}

private struct DropdownButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        DropdownBody(configuration: configuration)
    }
}

private struct DropdownBody: View {
    let configuration: ButtonStyleConfiguration
    @Environment(\.isFocused) private var isFocused
    @State private var isHovered = false

    var body: some View {
        HStack(spacing: 8) {
            configuration.label
                .font(.system(size: 14))
                .foregroundStyle(Palette.text)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(minWidth: 128, maxWidth: 208, alignment: .leading)
                .fixedSize(horizontal: true, vertical: false)
            Image(systemName: "chevron.down")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Palette.secondText)
                .frame(width: 16)
        }
        .padding(.horizontal, 12)
        .frame(height: 32)
        .outlined(isHovered ? Palette.hover : Palette.page)
        .contentShape(RoundedRectangle(cornerRadius: 8))
        .focusOutline(isFocused)
        .withoutSystemFocusEffect()
        .onHover { isHovered = $0 }
    }
}

struct SettingsSegments: View {
    let title: String
    let options: [SettingsOption]
    let selection: String
    let pick: @MainActor @Sendable (String) -> Void
    @FocusState private var focused: String?

    var body: some View {
        HStack(spacing: 4) {
            ForEach(options) { option in
                Button(option.label) { pick(option.id) }
                    .buttonStyle(SegmentButtonStyle(isSelected: option.id == selection))
                    .focused($focused, equals: option.id)
                    .accessibilityAddTraits(option.id == selection ? .isSelected : [])
            }
        }
        .padding(4)
        .background(Palette.page, in: RoundedRectangle(cornerRadius: 8))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
        .onMoveCommand { direction in
            switch direction {
            case .left: move(-1)
            case .right: move(1)
            default: break
            }
        }
    }

    private func move(_ offset: Int) {
        guard let index = options.firstIndex(where: { $0.id == selection }),
              options.indices.contains(index + offset) else { return }
        let next = options[index + offset].id
        pick(next)
        focused = next
    }
}

private struct SegmentButtonStyle: ButtonStyle {
    let isSelected: Bool

    func makeBody(configuration: Configuration) -> some View {
        SegmentBody(isSelected: isSelected, configuration: configuration)
    }
}

private struct SegmentBody: View {
    let isSelected: Bool
    let configuration: ButtonStyleConfiguration
    @Environment(\.isFocused) private var isFocused
    @State private var isHovered = false

    var body: some View {
        configuration.label
            .font(.system(size: 14, weight: isSelected ? .semibold : .regular))
            .foregroundStyle(Palette.text)
            .lineLimit(1)
            .fixedSize()
            .padding(.horizontal, 8)
            .frame(maxWidth: .infinity, minHeight: 32)
            .outlined(
                isSelected ? Palette.selected : isHovered ? Palette.hover : .clear,
                radius: 6, line: isSelected ? Palette.line : .clear
            )
            .contentShape(RoundedRectangle(cornerRadius: 6))
            .focusOutline(isFocused, radius: 6)
            .withoutSystemFocusEffect()
            .onHover { isHovered = $0 }
    }
}

struct KeyChip: View {
    let text: String

    var body: some View {
        Text(text)
            .font(.system(size: 12))
            .foregroundStyle(Palette.text)
            .lineLimit(1)
            .truncationMode(.tail)
            .padding(.horizontal, 8)
            .frame(minWidth: 26, minHeight: 24)
            .background(Palette.keycap, in: RoundedRectangle(cornerRadius: 6))
            .overlay { RoundedRectangle(cornerRadius: 6).strokeBorder(Palette.keycapEdge, lineWidth: 1) }
            .padding(.bottom, 2)
            .background(Palette.keycapEdge, in: RoundedRectangle(cornerRadius: 6))
    }
}

struct KeyChips: View {
    let combo: HotkeyComboModel

    var body: some View {
        if combo.displayKeys.isEmpty {
            Text(combo.displayText).font(.system(size: 14)).foregroundStyle(Palette.text)
        } else {
            HStack(spacing: 6) {
                ForEach(Array(combo.displayKeys.enumerated()), id: \.offset) { KeyChip(text: $0.element) }
            }
        }
    }
}

struct ChipButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        ChipButtonBody(configuration: configuration)
    }
}

private struct ChipButtonBody: View {
    let configuration: ButtonStyleConfiguration
    @Environment(\.isFocused) private var isFocused
    @State private var isHovered = false

    var body: some View {
        configuration.label
            .padding(.horizontal, 6)
            .frame(minHeight: 32)
            .background(isHovered ? Palette.hover : .clear, in: RoundedRectangle(cornerRadius: 8))
            .contentShape(RoundedRectangle(cornerRadius: 8))
            .focusOutline(isFocused)
            .withoutSystemFocusEffect()
            .onHover { isHovered = $0 }
            .padding(.trailing, -6)
    }
}

struct SettingsTextField: View {
    let placeholder: String
    @Binding var text: String
    var fill: Color = Palette.card
    var focusRequest = 0
    var alignment: TextAlignment = .leading
    var showsPlaceholder = true
    @FocusState private var isFocused: Bool

    var body: some View {
        TextField(placeholder, text: $text, prompt: Text(verbatim: ""))
            .textFieldStyle(.plain)
            .font(.system(size: 14))
            .foregroundStyle(Palette.text)
            .multilineTextAlignment(alignment)
            .focused($isFocused)
            .background(alignment: .leading) {
                if showsPlaceholder && text.isEmpty {
                    Text(placeholder)
                        .font(.system(size: 14))
                        .foregroundStyle(Palette.secondText)
                        .lineLimit(1)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 10)
            .frame(height: 32)
            .outlined(fill)
            .contentShape(RoundedRectangle(cornerRadius: 8))
            .onTapGesture { isFocused = true }
            .focusOutline(isFocused)
            .withoutSystemFocusEffect()
            .labelsHidden()
            .accessibilityLabel(placeholder)
            .onChange(of: focusRequest) { _ in isFocused = true }
    }
}

struct SettingsSection<Content: View>: View {
    let title: String
    let content: Content

    init(_ title: String, @ViewBuilder content: () -> Content) {
        self.title = title
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            GroupHeading(title: title)
            VStack(alignment: .leading, spacing: 8) { content }
                .settingsCard()
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct GroupHeading: View {
    let title: String

    var body: some View {
        Text(title)
            .font(.system(size: 13, weight: .semibold))
            .foregroundStyle(Palette.secondText)
            .accessibilityAddTraits(.isHeader)
    }
}

struct RowSeparator: View {
    var body: some View {
        Rectangle().fill(Palette.line).frame(height: 1)
    }
}
