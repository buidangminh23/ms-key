import AppKit
import Carbon
import Darwin
import Foundation
import SwiftUI

public enum ActiveSheetKind: String, Identifiable, Sendable {
    case macros
    case customKeymap
    case converter
    case userDict
    case addMacro
    case saveProfile
    case confirmReset
    case captureSwitchHotkey
    case captureConvertHotkey
    case captureUndoHotkey
    case captureConvertSelectionHotkey

    public var id: String { rawValue }

    var suspendsTyping: Bool {
        switch self {
        case .customKeymap, .captureSwitchHotkey, .captureConvertHotkey,
             .captureUndoHotkey, .captureConvertSelectionHotkey:
            return true
        case .macros, .converter, .userDict, .addMacro, .saveProfile, .confirmReset:
            return false
        }
    }
}

@MainActor
final class WarningNotice: NSObject {
    private(set) var alert: NSAlert?

    func present(_ title: String, _ detail: String, over window: NSWindow?) {
        let alert = prepare(title, detail)
        NSApplication.shared.activate(ignoringOtherApps: true)
        if let host = Self.sheetHost(window) {
            host.makeKeyAndOrderFront(nil)
            alert.beginSheetModal(for: host) { [weak self, weak alert] _ in
                if let self, self.alert === alert { self.alert = nil }
            }
            return
        }
        let button = alert.buttons[0]
        button.target = self
        button.action = #selector(dismiss)
        alert.window.hidesOnDeactivate = false
        alert.window.center()
        alert.window.makeKeyAndOrderFront(nil)
    }

    func prepare(_ title: String, _ detail: String) -> NSAlert {
        dismiss()
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = title
        alert.informativeText = detail
        alert.addButton(withTitle: "Đóng")
        alert.layout()
        self.alert = alert
        return alert
    }

    @objc func dismiss() {
        guard let alert else { return }
        self.alert = nil
        if let host = alert.window.sheetParent {
            host.endSheet(alert.window)
        } else {
            alert.window.orderOut(nil)
        }
    }

    static func sheetHost(_ window: NSWindow?) -> NSWindow? {
        guard let window, window.isVisible, !window.isMiniaturized, window.attachedSheet == nil else { return nil }
        return window
    }
}

@MainActor
public final class MSKeyStore: ObservableObject {
    @Published public var config: MSKeyConfig
    @Published public var effectiveVE: Bool
    @Published public var activeSheet: ActiveSheetKind? {
        didSet { refreshCaptureSuspension() }
    }
    @Published public private(set) var autoStartNotice: String?
    @Published public var accessibilityGranted: Bool
    @Published private(set) var saveFailure: ConfigSaveFailure?

    let navigation = SettingsNavigation()
    let version: String
    let readClipboard: () -> String
    public let rust: RustEngine
    public let tapManager: EventTapManager
    public var menuBar: MenuBarController?
    private var mainWindow: NSWindow?
    private lazy var focusMonitor = MacTypingFocusMonitor(tap: tapManager)
    private var workspaceObserver: NSObjectProtocol?
    private var inputSourceObserver: NSObjectProtocol?
    private var applicationObservers: [NSObjectProtocol] = []
    private var permTimer: Timer?
    private var saveFailureReported = false
    private var lastKnownConfig: MSKeyConfig
    private let saveFailureNotice = WarningNotice()
    private let writeConfig: (MSKeyConfig, MSKeyConfig) -> ConfigSaveFailure?
    private let registerAutoStart: (Bool) -> String?
    private let showsAlerts: Bool

    public convenience init() {
        self.init(
            config: MacConfigStore.load(),
            accessibilityGranted: EventTapManager.hasAccessibilityPermission(prompt: false),
            version: MSKeyBrand.version,
            writeConfig: { MacConfigStore.save($0, lastKnown: $1) },
            registerAutoStart: { MacConfigStore.syncAutoStart(enable: $0) },
            readClipboard: { NSPasteboard.general.string(forType: .string) ?? "" }
        )
    }

    init(
        config loaded: MSKeyConfig,
        accessibilityGranted: Bool,
        version: String,
        writeConfig: @escaping (MSKeyConfig, MSKeyConfig) -> ConfigSaveFailure?,
        registerAutoStart: @escaping (Bool) -> String?,
        readClipboard: @escaping () -> String,
        showsAlerts: Bool = true
    ) {
        self.config = loaded
        self.lastKnownConfig = loaded
        self.effectiveVE = loaded.vietnamese_enabled
        self.accessibilityGranted = accessibilityGranted
        self.version = version
        self.writeConfig = writeConfig
        self.registerAutoStart = registerAutoStart
        self.readClipboard = readClipboard
        self.showsAlerts = showsAlerts
        let enc = JSONEncoder()
        let initialJSON = (try? enc.encode(loaded)).flatMap { String(data: $0, encoding: .utf8) }
        self.rust = RustEngine(configJSON: initialJSON)
        self.tapManager = EventTapManager(rust: self.rust, config: loaded)
        self.tapManager.onSyncUI = { [weak self] ve, _, userInitiated in
            DispatchQueue.main.async {
                guard let self else { return }
                self.effectiveVE = ve
                if userInitiated {
                    self.config.vietnamese_enabled = ve
                    self.persistConfig()
                    if self.config.showsSwitchIndicator {
                        MacOSDHud.shared.show(vietnamese: ve, nearCaret: self.config.showCaretOsd)
                    }
                }
                self.menuBar?.updateStatusIcon(vietnamese: ve)
            }
        }
        self.tapManager.onFocusRefresh = { [weak self] in
            DispatchQueue.main.async {
                self?.focusMonitor.synchronize(trusted: EventTapManager.hasAccessibilityPermission(prompt: false))
            }
        }
        self.tapManager.onConvertClipboard = { [weak self] in
            DispatchQueue.main.async {
                self?.quickConvertPasteboard()
            }
        }
    }

    public func startRuntime(allowAutomaticUpdateCheck: Bool = true) {
        UpdatePanelController.applyTheme(config.theme)
        menuBar = MenuBarController(store: self)
        workspaceObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification,
            object: nil,
            queue: .main
        ) { [weak self] note in
            let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
            MainActor.assumeIsolated {
                self?.focusMonitor.synchronize(trusted: EventTapManager.hasAccessibilityPermission(prompt: false), activatedApp: app)
            }
        }
        inputSourceObserver = DistributedNotificationCenter.default().addObserver(
            forName: Notification.Name(kTISNotifySelectedKeyboardInputSourceChanged as String),
            object: nil,
            queue: .main
        ) { [weak self] _ in
            DispatchQueue.main.async {
                self?.refreshKeyboardLayout()
            }
        }
        observeApplicationState()
        UpdateChecker.shared.dismissDialogs = { [weak self] in self?.activeSheet = nil }
        if let notice = MacConfigStore.restoreAutoStartAtLaunch(enable: config.auto_start) {
            autoStartNotice = notice
        }
        refreshTapHealth()
        if !accessibilityGranted {
            promptAccessibilityOncePerVersion()
        }
        startTapHealthWatch()
        if config.show_on_startup {
            showMainWindow()
        }
        if allowAutomaticUpdateCheck && config.checkUpdatesOnStart {
            DispatchQueue.main.asyncAfter(deadline: .now() + .seconds(1)) {
                UpdateChecker.shared.checkForUpdates(manual: false)
            }
        }
    }

    private func observeApplicationState() {
        let center = NotificationCenter.default
        for name in [NSApplication.didBecomeActiveNotification, NSApplication.didResignActiveNotification] {
            applicationObservers.append(center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.refreshCaptureSuspension() }
            })
        }
        applicationObservers.append(
            center.addObserver(forName: .NSSystemTimeZoneDidChange, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated {
                    NSTimeZone.resetSystemTimeZone()
                    self?.rust.syncClockOffset()
                }
            }
        )
    }

    private func refreshCaptureSuspension() {
        tapManager.setCaptureSuspended(activeSheet?.suspendsTyping == true && NSApplication.shared.isActive)
    }

    private func persistConfig() {
        let result = writeConfig(config, lastKnownConfig)
        if result?.savedLocally != false { lastKnownConfig = config }
        guard let failure = result else {
            saveFailureReported = false
            if saveFailure != nil { saveFailure = nil }
            return
        }
        if saveFailure != failure { saveFailure = failure }
        guard showsAlerts, !saveFailureReported, !showsSaveFailureInWindow else { return }
        saveFailureReported = true
        DispatchQueue.main.async { [weak self] in
            guard let self, !self.showsSaveFailureInWindow else { return }
            self.saveFailureNotice.present(
                failure.alertTitle, failure.alertDetail, over: self.mainWindow
            )
        }
    }

    private var showsSaveFailureInWindow: Bool {
        guard let mainWindow else { return false }
        return mainWindow.isVisible && !mainWindow.isMiniaturized
    }

    func quit() {
        AppTermination.quit(dismissDialogs: { [weak self] in self?.activeSheet = nil })
    }

    func retrySave() {
        persistConfig()
    }

    private static func showWarning(_ title: String, _ detail: String) {
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = detail
        alert.runModal()
    }

    private func startTapHealthWatch() {
        permTimer?.invalidate()
        let timer = Timer(timeInterval: 2.0, repeats: true) { [weak self] _ in
            DispatchQueue.main.async {
                self?.refreshTapHealth()
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        permTimer = timer
    }

    private func refreshKeyboardLayout() {
        tapManager.updateKeyboardLayout(isUS: MacAppDetector.isUSKeyboardLayout())
    }

    public func refreshTapHealth() {
        rust.syncClockOffset()
        refreshKeyboardLayout()
        let trusted = EventTapManager.hasAccessibilityPermission(prompt: false)
        focusMonitor.synchronize(trusted: trusted)
        switch EventTapManager.healthAction(trusted: trusted, state: tapManager.tapState) {
        case .start:
            tapManager.start()
        case .recover:
            tapManager.recover()
        case .stop:
            tapManager.stop()
        case .none:
            break
        }
        if accessibilityGranted != trusted {
            accessibilityGranted = trusted
        }
        menuBar?.setTypingReady(trusted && tapManager.tapState == .enabled)
    }

    private func promptAccessibilityOncePerVersion() {
        let key = "mskey.accessibilityPromptVersion"
        let version = MSKeyBrand.version
        guard UserDefaults.standard.string(forKey: key) != version else { return }
        UserDefaults.standard.set(version, forKey: key)
        _ = EventTapManager.hasAccessibilityPermission(prompt: true)
    }

    public func requestAccessibility() {
        _ = EventTapManager.hasAccessibilityPermission(prompt: true)
        refreshTapHealth()
    }

    public static func openAccessibilitySettings() {
        guard let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility") else {
            return
        }
        NSWorkspace.shared.open(url)
    }

    public func toggleVE() {
        let next = !effectiveVE
        effectiveVE = next
        updateConfig { $0.vietnamese_enabled = next }
        if config.beep_on_switch {
            NSSound.beep()
        }
        if config.showsSwitchIndicator {
            MacOSDHud.shared.show(vietnamese: next, nearCaret: config.showCaretOsd)
        }
    }

    public func updateConfig(_ mutate: (inout MSKeyConfig) -> Void) {
        let prevAuto = config.auto_start
        mutate(&config)
        effectiveVE = config.vietnamese_enabled
        tapManager.updateConfig(config)
        persistConfig()
        menuBar?.updateStatusIcon(vietnamese: effectiveVE)
        menuBar?.refreshProfilesMenu()
        applyTheme(config.theme)
        if config.auto_start != prevAuto {
            autoStartNotice = registerAutoStart(config.auto_start)
        }
    }

    public func resetDefaults() {
        updateConfig { $0 = RustEngine.keepUserData(in: MSKeyConfig(), from: $0) }
    }

    @discardableResult
    public func applyProfile(_ name: String) -> Bool {
        rust.setConfig(config)
        guard rust.applyProfile(name) else { return false }
        let json = rust.getConfigJSON()
        guard let data = json.data(using: .utf8),
              let decoded = try? JSONDecoder().decode(MSKeyConfig.self, from: data) else {
            return false
        }
        updateConfig { $0 = decoded }
        return true
    }

    @discardableResult
    public func saveCurrentAsProfile(named rawName: String) -> Bool {
        var next = config
        guard next.saveCurrentAsProfile(rawName) else { return false }
        updateConfig { $0 = next }
        return true
    }

    public func deleteCustomProfile(named name: String) {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let wasActive = config.activeProfile.equalsIgnoringASCIICase(trimmed)
        updateConfig { cfg in
            cfg.profiles.removeAll { $0.name.equalsIgnoringASCIICase(trimmed) }
            if wasActive { cfg.activeProfile = MSKeyConfig.builtinProfileNames[0] }
        }
        if wasActive { applyProfile(MSKeyConfig.builtinProfileNames[0]) }
    }

    @discardableResult
    public func addLastEscWordToUserDict() -> String? {
        guard let raw = rust.lastWordForDict()?.trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty else {
            return nil
        }
        updateConfig { cfg in
            if !cfg.user_dict_words.contains(where: { $0.caseInsensitiveCompare(raw) == .orderedSame }) {
                cfg.user_dict_words.append(raw)
            }
        }
        return raw
    }

    public func chooseSyncConfigPath() {
        let panel = NSOpenPanel()
        panel.title = "Chọn file JSON hoặc thư mục đồng bộ cấu hình"
        panel.canChooseFiles = true
        panel.canChooseDirectories = true
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        var isDir: ObjCBool = false
        let exists = FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir)
        let chosenURL = (exists && isDir.boolValue)
            ? url.appendingPathComponent("mskey-config.json")
            : url
        guard let adopted = MacConfigStore.adoptSyncFile(at: chosenURL, current: config) else {
            Self.showWarning(
                "Không dùng được tệp này để đồng bộ",
                "\(chosenURL.lastPathComponent) không phải cấu hình MS Key. Tệp được giữ nguyên."
            )
            return
        }
        updateConfig { $0 = adopted }
    }

    public func clearSyncConfigPath() {
        updateConfig { $0.syncConfigPath = "" }
    }

    public func triggerConvertSelection() {
        tapManager.triggerConvertSelection(fromMenuBar: true)
    }

    public func checkForUpdates(manual: Bool = true) {
        UpdateChecker.shared.checkForUpdates(manual: manual)
    }

    public func quickConvertPasteboard() {
        let pb = NSPasteboard.general
        guard let raw = pb.string(forType: .string), !raw.isEmpty else { return }
        pb.clearContents()
        pb.setString(Self.quickConverted(raw, charset: config.charset), forType: .string)
    }

    nonisolated static func quickConverted(_ text: String, charset: CharsetKind) -> String {
        let detected = RustEngine.detectCharset(text)
        let target = ConvertEncodingKind.quickTarget(detected: detected, configured: charset)
        return RustEngine.convertWithEncoding(text, from: detected, to: target, caseMode: 0)
    }

    public func importEVKeyTreePanel() {
        let panel = NSOpenPanel()
        panel.title = "Chọn file EVKey setting.tree"
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        guard let text = MacConfigStore.readText(from: url) else {
            Self.showWarning("Không đọc được tệp EVKey", "\(url.lastPathComponent) không mở được hoặc không phải tệp văn bản.")
            return
        }
        guard MacConfigStore.isEVKeyTree(text), let imported = RustEngine.importEVKeyTree(text) else {
            Self.showWarning(
                "Tệp này không phải setting.tree của EVKey",
                "\(url.lastPathComponent) không có mục cài đặt hoặc gõ tắt nào của EVKey. Cấu hình hiện tại được giữ nguyên."
            )
            return
        }
        updateConfig { current in
            var next = RustEngine.keepUserData(in: imported, from: current)
            next.syncConfigPath = current.syncConfigPath
            current = next
        }
    }

    public func openSheet(_ kind: ActiveSheetKind) {
        showMainWindow()
        activeSheet = kind
    }

    public func showMainWindow() {
        if let win = mainWindow {
            applyTheme(config.theme)
            win.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            return
        }
        let win = SettingsWindow.make(store: self)
        win.center()
        mainWindow = win
        applyTheme(config.theme)
        win.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func openPage(_ page: SettingsPage) {
        activeSheet = nil
        navigation.open(page)
        showMainWindow()
    }

    public func applyTheme(_ mode: ThemeModeKind) {
        mainWindow?.appearance = mode.appearance
        UpdatePanelController.applyTheme(mode)
    }
}

@MainActor
public final class MSKeyAppDelegate: NSObject, NSApplicationDelegate {
    private let store = MSKeyStore()
    private let openConverterOnLaunch: Bool

    public init(openConverterOnLaunch: Bool) {
        self.openConverterOnLaunch = openConverterOnLaunch
    }

    public func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.accessory)
        let args = CommandLine.arguments
        let failure = Self.updateMarker(in: args, argument: "--update-failure-file", name: "failure")
        store.startRuntime(allowAutomaticUpdateCheck: failure == nil)
        if args.contains("--show") { store.showMainWindow() }
        if openConverterOnLaunch {
            store.openSheet(.converter)
        }
        DispatchQueue.main.async {
            if let ready = Self.updateMarker(in: args, argument: "--update-ready-file", name: "ready") {
                let pid = String(ProcessInfo.processInfo.processIdentifier)
                try? Data(pid.utf8).write(to: ready, options: .atomic)
            }
            if let failure,
               let values = try? failure.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]),
               values.isRegularFile == true, values.isSymbolicLink != true,
               let handle = try? FileHandle(forReadingFrom: failure) {
                defer { try? handle.close() }
                if let data = try? handle.read(upToCount: 4_096),
                   let message = String(data: data, encoding: .utf8), !message.isEmpty {
                    UpdateChecker.shared.reportRestartFailure(message)
                    try? FileManager.default.removeItem(at: failure)
                }
            }
        }
    }

    static func updateMarker(in args: [String], argument: String, name: String) -> URL? {
        guard let index = args.firstIndex(of: argument), index + 1 < args.count,
              args[index + 1].hasPrefix("/") else { return nil }
        let marker = URL(fileURLWithPath: args[index + 1]).standardizedFileURL
        let parent = marker.deletingLastPathComponent().resolvingSymlinksInPath()
        let root = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().standardizedFileURL
        let prefix = "mskey-update-"
        guard marker.lastPathComponent == name,
              parent.deletingLastPathComponent().path == root.path,
              parent.lastPathComponent.hasPrefix(prefix),
              UUID(uuidString: String(parent.lastPathComponent.dropFirst(prefix.count))) != nil,
              let attributes = try? FileManager.default.attributesOfItem(atPath: parent.path),
              (attributes[.type] as? FileAttributeType) == .typeDirectory,
              (attributes[.ownerAccountID] as? NSNumber)?.uint32Value == geteuid(),
              let permissions = attributes[.posixPermissions] as? NSNumber,
              permissions.uint16Value & 0o077 == 0 else { return nil }
        return parent.appendingPathComponent(name, isDirectory: false)
    }

    public func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        store.showMainWindow()
        return false
    }

    public func applicationWillTerminate(_ notification: Notification) {
        store.tapManager.stop()
    }
}

@MainActor
public enum MSKeyMainRunner {
    public static func run() {
        let args = CommandLine.arguments
        if let index = args.firstIndex(of: "--update-helper"), index + 1 < args.count {
            UpdateChecker.runUpdateHelper(manifestPath: args[index + 1])
            return
        }
        if args.contains("--print-default-config") {
            print(RustEngine.defaultConfigJSON())
            return
        }
        if let index = args.firstIndex(of: "--render-settings"), index + 1 < args.count {
            exit(SettingsSnapshot.run(into: URL(fileURLWithPath: args[index + 1], isDirectory: true)))
        }
        if let idx = args.firstIndex(of: "--verify-smoke") {
            let outPath = idx + 1 < args.count ? args[idx + 1] : "/tmp/mskey-mac-smoke.txt"
            let engine = RustEngine()
            var typed = ""
            for scalar in "tieengs Vieejt ".unicodeScalars {
                let res = engine.processKey(scalar: scalar.value)
                if res.replace {
                    for _ in 0..<res.backspaces {
                        if !typed.isEmpty { typed.removeLast() }
                    }
                    typed.append(res.text)
                } else {
                    typed.append(Character(scalar))
                }
            }
            let app = NSApplication.shared
            app.setActivationPolicy(.prohibited)
            guard let markURL = Bundle.main.url(forResource: "mskey-mark", withExtension: "png"),
                  NSImage(contentsOf: markURL) != nil,
                  Bundle.main.url(forResource: "mskey", withExtension: "icns") != nil else {
                fputs("MS Key branding resources are missing\n", stderr)
                exit(1)
            }
            let host = NSHostingView(rootView: SettingsView(store: MSKeyStore()))
            host.frame = NSRect(origin: .zero, size: SettingsWindow.defaultSize)
            host.layoutSubtreeIfNeeded()
            let report = "ffi_typed=\(typed)\npanel=\(Int(host.bounds.width))x\(Int(host.bounds.height))\nbranding=loaded\n"
            try? report.write(toFile: outPath, atomically: true, encoding: .utf8)
            return
        }
        TypingTrace.loadAtStartup()
        let app = NSApplication.shared
        let delegate = MSKeyAppDelegate(openConverterOnLaunch: args.contains("--convert"))
        app.delegate = delegate
        app.run()
    }
}
