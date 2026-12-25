import AppKit
import SwiftUI

extension MSKeyStore {
    func binding<Value>(_ keyPath: WritableKeyPath<MSKeyConfig, Value>) -> Binding<Value> {
        Binding(
            get: { self.config[keyPath: keyPath] },
            set: { value in self.updateConfig { $0[keyPath: keyPath] = value } }
        )
    }

    func settingsContext(updater: UpdateChecker) -> SettingsContext {
        let isInstallable = updater.phase == .available && updater.canInstall
        return SettingsContext(
            config: config,
            accessibilityGranted: accessibilityGranted,
            version: version,
            updateStatus: updater.statusText,
            installableVersion: isInstallable ? updater.release?.version : nil,
            autoStartNotice: autoStartNotice ?? "",
            refusedPreset: navigation.refusedPreset,
            removedMacro: navigation.removedMacro,
            notices: navigation.notices
        )
    }

    func choose(_ choice: SettingsChoice, _ id: String) {
        switch choice {
        case .method: InputMethodKind(rawValue: id).map { value in updateConfig { $0.input_method = value } }
        case .charset: CharsetKind(rawValue: id).map { value in updateConfig { $0.charset = value } }
        case .profile: applyProfile(id)
        case .switchPreset: SwitchPresetKind(rawValue: id).map(chooseSwitchPreset)
        case .holdKey: HoldEnglishKey(rawValue: id).map { value in updateConfig { $0.holdEnglishKey = value } }
        case .mechanism: MechanismKind(rawValue: id).map { value in updateConfig { $0.mechanism = value } }
        case .delay: UInt8(id).map { value in updateConfig { $0.send_delay_ms = value } }
        case .theme: ThemeModeKind(rawValue: id).map { value in updateConfig { $0.theme = value } }
        }
    }

    private func chooseSwitchPreset(_ preset: SwitchPresetKind) {
        guard config.switchPresetRefusal(preset) == nil else {
            navigation.refusedPreset = preset
            return
        }
        navigation.refusedPreset = nil
        updateConfig { $0.switch_preset = preset }
    }

    func perform(_ action: SettingsAction) {
        if let sheet = action.sheet {
            activeSheet = sheet
            return
        }
        switch action {
        case .retrySave: retrySave()
        case .deleteProfile: deleteCustomProfile(named: config.activeProfile)
        case .importMacros: note(importMacros(), on: SettingsCatalog.macroSummaryID)
        case .exportMacros: note(exportMacros(), on: SettingsCatalog.macroSummaryID)
        case .undoMacro: undoMacroRemoval()
        case .grantAccessibility: requestAccessibility()
        case .chooseSync: chooseSyncConfigPath()
        case .clearSync: clearSyncConfigPath()
        case .importConfig: note(importConfig(), on: SettingsCatalog.backupID)
        case .exportConfig: note(exportConfig(), on: SettingsCatalog.backupID)
        case .importEVKey: importEVKeyTreePanel()
        case .openConfigFolder: NSWorkspace.shared.open(MacConfigStore.configDirectory)
        case .checkUpdate: checkForUpdates(manual: true)
        case .installUpdate:
            UpdatePanelController.show()
            UpdateChecker.shared.installUpdate()
        case .quit: NSApp.terminate(nil)
        case .saveProfile, .editKeymap, .openDictionary, .openMacros, .addMacro, .openConverter, .restoreDefaults: break
        }
    }

    private func note(_ message: String?, on row: String) {
        guard let message else { return }
        navigation.notices[row] = message
    }

    func removeMacro(_ item: MacroItem) {
        guard let index = config.macros.firstIndex(where: { $0.shortcut == item.shortcut }) else { return }
        navigation.removedMacro = RemovedMacro(item: config.macros[index], index: index)
        updateConfig { $0.macros.remove(at: index) }
    }

    func undoMacroRemoval() {
        guard let removed = navigation.removedMacro else { return }
        navigation.removedMacro = nil
        guard !config.macros.contains(where: { $0.key == removed.item.key }) else { return }
        updateConfig { $0.macros.insert(removed.item, at: min(removed.index, $0.macros.count)) }
    }

    func toggleTheme(isDark: Bool) {
        updateConfig { $0.theme = isDark ? .light : .dark }
    }

    private func pickFile(_ title: String) -> URL? {
        let panel = NSOpenPanel()
        panel.title = title
        panel.message = title
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        return panel.runModal() == .OK ? panel.url : nil
    }

    private func pickDestination(_ title: String, name: String) -> URL? {
        let panel = NSSavePanel()
        panel.title = title
        panel.message = title
        panel.nameFieldStringValue = name
        return panel.runModal() == .OK ? panel.url : nil
    }

    private func write(_ text: String, to url: URL) -> String {
        do {
            try text.write(to: url, atomically: true, encoding: .utf8)
            return "Đã xuất \(url.lastPathComponent)"
        } catch {
            return "Không xuất được \(url.lastPathComponent): \(error.localizedDescription)"
        }
    }

    func importMacros() -> String? {
        guard let url = pickFile("Nhập bảng gõ tắt (.txt)") else { return nil }
        guard let raw = MacConfigStore.readText(from: url) else { return "Không đọc được \(url.lastPathComponent)" }
        let parsed = RustEngine.parseMacroText(raw)
        guard !parsed.isEmpty else { return "Không tìm thấy mục gõ tắt hợp lệ" }
        var macros = config.macros
        let refused = MacroItem.merge(parsed, into: &macros)
        updateConfig { $0.macros = macros }
        let summary = "Đã nhập \(parsed.count - refused.count) mục"
        return refused.isEmpty ? summary : "\(summary). \(MacroItem.refusedNotice(refused))"
    }

    func exportMacros() -> String? {
        pickDestination("Xuất bảng gõ tắt (.txt)", name: "mskey-macros.txt").map {
            write(RustEngine.formatMacroText(config: config), to: $0)
        }
    }

    func importDictionary() -> String? {
        guard let url = pickFile("Nhập từ điển cá nhân (.txt)") else { return nil }
        guard let raw = MacConfigStore.readText(from: url) else { return "Không đọc được \(url.lastPathComponent)" }
        let parsed = MacConfigStore.parseUserDictText(raw)
        guard !parsed.isEmpty else { return "Không tìm thấy từ hợp lệ" }
        updateConfig { config in
            var seen = Set(config.user_dict_words.map { $0.lowercased() })
            config.user_dict_words += parsed.filter { seen.insert($0.lowercased()).inserted }
        }
        return "Đã nhập \(parsed.count) từ"
    }

    func exportDictionary() -> String? {
        pickDestination("Xuất từ điển cá nhân (.txt)", name: "mskey-user-dict.txt").map {
            write(MacConfigStore.formatUserDictText(config.user_dict_words), to: $0)
        }
    }

    func importConfig() -> String? {
        guard let url = pickFile("Nhập cấu hình MS Key (JSON)") else { return nil }
        switch MacConfigStore.importJSON(from: url, replacing: config) {
        case .success(let loaded):
            updateConfig { $0 = loaded }
            return "Đã nhập \(url.lastPathComponent)"
        case .failure(let failure):
            return failure.message
        }
    }

    func exportConfig() -> String? {
        pickDestination("Xuất cấu hình MS Key (JSON)", name: "mskey-config.json").map {
            MacConfigStore.exportJSON(to: $0, config: config)
                ? "Đã xuất \($0.lastPathComponent)" : "Không xuất được \($0.lastPathComponent)"
        }
    }
}
