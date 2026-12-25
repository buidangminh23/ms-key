import AppKit
import SwiftUI

@MainActor
enum SettingsSnapshot {
    static let compactSize = NSSize(width: 640, height: 480)
    private static let scale: CGFloat = 2
    private static let refusedCombo = HotkeyComboModel(ctrl: false, alt: false, shift: true, win_cmd: false, key_code: 0x41)

    static func fixtureConfig() -> MSKeyConfig {
        var config = MSKeyConfig()
        config.macros = [
            MacroItem(shortcut: "vn", expansion: "Việt Nam"),
            MacroItem(shortcut: "dc", expansion: "Địa chỉ"),
            MacroItem(shortcut: "nva", expansion: "Nguyễn Văn A", enabled: false),
        ]
        config.user_dict_words = ["server", "deadline", "feedback", "online"]
        return config
    }

    static func fixtureStore(
        config: MSKeyConfig? = nil, accessibilityGranted: Bool = true,
        writeConfig: @escaping (MSKeyConfig, MSKeyConfig) -> ConfigSaveFailure? = { _, _ in nil }
    ) -> MSKeyStore {
        MSKeyStore(
            config: config ?? fixtureConfig(), accessibilityGranted: accessibilityGranted, version: "0.0.0",
            writeConfig: writeConfig, registerAutoStart: { _ in nil },
            readClipboard: { "Nguyễn Văn A\nCộng hoà xã hội chủ nghĩa Việt Nam" }, showsAlerts: false
        )
    }

    static func run(into folder: URL) -> Int32 {
        NSApplication.shared.setActivationPolicy(.prohibited)
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            for theme in [ThemeModeKind.light, .dark] {
                try renderPages(theme, into: folder)
                try renderStates(theme, into: folder)
                try renderSheets(theme, into: folder)
            }
            return 0
        } catch {
            fputs("Settings render failed: \(error)\n", stderr)
            return 1
        }
    }

    private static func renderPages(_ theme: ThemeModeKind, into folder: URL) throws {
        for size in [SettingsWindow.defaultSize, compactSize] {
            for page in SettingsPage.allCases {
                let store = fixtureStore()
                store.navigation.open(page)
                try renderWindow(store, theme, size: size, name: page.rawValue, into: folder)
            }
        }
    }

    private static func renderStates(_ theme: ThemeModeKind, into folder: URL) throws {
        let size = SettingsWindow.defaultSize
        let english = fixtureStore()
        english.updateConfig {
            $0.vietnamese_enabled = false
            $0.profiles = []
            _ = $0.saveCurrentAsProfile("Công việc")
        }
        try renderWindow(english, theme, size: size, name: "extra-english", into: folder)

        let failing = fixtureStore { _, _ in
            ConfigSaveFailure(path: "/Users/nguyenvana/.config/mskey/config.json", reason: "Ổ đĩa đã đầy.")
        }
        failing.navigation.open(.tone)
        failing.updateConfig { $0.free_tone.toggle() }
        try renderWindow(failing, theme, size: size, name: "extra-save-failure", into: folder)

        let unsynced = fixtureStore { _, _ in
            ConfigSaveFailure(
                path: "/Users/nguyenvana/Documents/mskey-config.json", reason: "Không đọc hoặc ghi được tệp đồng bộ.",
                savedLocally: true
            )
        }
        unsynced.navigation.open(.tone)
        unsynced.updateConfig { $0.free_tone.toggle() }
        try renderWindow(unsynced, theme, size: size, name: "extra-sync-failure", into: folder)

        for (name, query) in [("extra-search", "chinh ta"), ("extra-no-match", "xyz")] {
            let store = fixtureStore()
            store.navigation.query = query
            try renderWindow(store, theme, size: size, name: name, into: folder)
        }

        let removed = fixtureStore()
        removed.navigation.open(.macros)
        removed.removeMacro(removed.config.macros[1])
        try renderWindow(removed, theme, size: size, name: "extra-macro-undo", into: folder)

        var empty = MSKeyConfig()
        empty.show_switch_osd = false
        let emptyStore = fixtureStore(config: empty)
        emptyStore.navigation.open(.macros)
        try renderWindow(emptyStore, theme, size: size, name: "extra-macros-empty", into: folder)

        let blocked = fixtureStore(accessibilityGranted: false)
        blocked.navigation.open(.system)
        try renderWindow(blocked, theme, size: size, name: "extra-permission", into: folder)

        let tall = fixtureStore()
        tall.updateConfig { $0.syncConfigPath = "/Users/nguyenvana/Documents/mskey-config.json" }
        tall.navigation.open(.system)
        try renderWindow(tall, theme, size: NSSize(width: 720, height: 1100), name: "extra-system-full", into: folder)
        tall.navigation.open(.tone)
        try renderWindow(tall, theme, size: NSSize(width: 720, height: 1000), name: "extra-tone-full", into: folder)
    }

    private static func renderSheets(_ theme: ThemeModeKind, into folder: URL) throws {
        let sheets: [ActiveSheetKind] = [
            .macros, .addMacro, .userDict, .customKeymap, .converter, .saveProfile, .confirmReset, .captureSwitchHotkey,
        ]
        for kind in sheets {
            try renderSheet(
                SettingsSheet(store: fixtureStore(), kind: kind), theme, name: "sheet-\(kind.rawValue)", into: folder
            )
        }
        let refused = HotkeyCaptureSheet(
            store: fixtureStore(), target: .switchHotkey, refused: refusedCombo, close: {}
        )
        try renderSheet(
            refused.padding(16).frame(width: 400).background(Palette.page), theme, name: "sheet-capture-refused", into: folder
        )
    }

    private static func renderWindow(
        _ store: MSKeyStore, _ theme: ThemeModeKind, size: NSSize, name: String, into folder: URL
    ) throws {
        let window = SettingsWindow.make(store: store)
        window.appearance = theme.appearance
        window.setContentSize(size)
        let label = "\(name)-\(theme.rawValue.lowercased())-\(Int(size.width))x\(Int(size.height)).png"
        try write(window, to: folder.appendingPathComponent(label))
    }

    private static func renderSheet(_ view: some View, _ theme: ThemeModeKind, name: String, into folder: URL) throws {
        let host = NSHostingView(rootView: view)
        let window = NSWindow(contentRect: .zero, styleMask: .borderless, backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.appearance = theme.appearance
        window.contentView = host
        window.setContentSize(host.fittingSize)
        try write(window, to: folder.appendingPathComponent("\(name)-\(theme.rawValue.lowercased()).png"))
    }

    private static func write(_ window: NSWindow, to url: URL) throws {
        guard let content = window.contentView else { throw CocoaError(.fileWriteUnknown) }
        let view = window.styleMask.contains(.titled) ? content.superview ?? content : content
        window.layoutIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.15))
        view.layoutSubtreeIfNeeded()
        let size = view.bounds.size
        guard let bitmap = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width * scale), pixelsHigh: Int(size.height * scale),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0
        ) else { throw CocoaError(.fileWriteUnknown) }
        bitmap.size = size
        view.cacheDisplay(in: view.bounds, to: bitmap)
        guard let data = bitmap.representation(using: .png, properties: [:]) else {
            throw CocoaError(.fileWriteUnknown)
        }
        try data.write(to: url)
    }
}
