import AppKit
import SwiftUI

@MainActor
public final class MenuBarController: NSObject {
    private var statusItem: NSStatusItem?
    private var menu = NSMenu()
    private weak var store: MSKeyStore?
    private var typingReady = true

    public init(store: MSKeyStore) {
        self.store = store
        super.init()
        Self.seedRightmostPosition()
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        item.autosaveName = Self.statusItemAutosaveName
        self.statusItem = item
        if let button = item.button {
            button.target = self
            button.action = #selector(onStatusClick)
            button.sendAction(on: [.leftMouseUp, .rightMouseUp])
        }
        updateStatusIcon(vietnamese: store.effectiveVE)
        rebuildMenu()
    }

    static let statusItemAutosaveName = "MSKeyStatusItem"
    static let rightmostPreferredPosition = 1.0

    static func seedRightmostPosition(defaults: UserDefaults = .standard) {
        let key = "NSStatusItem Preferred Position \(statusItemAutosaveName)"
        guard defaults.object(forKey: key) == nil else { return }
        defaults.set(rightmostPreferredPosition, forKey: key)
    }

    public func updateStatusIcon(vietnamese: Bool) {
        guard let button = statusItem?.button else { return }
        button.image = Self.letterImage(letter: vietnamese ? "V" : "E", vietnamese: vietnamese, ready: typingReady)
        if typingReady {
            button.toolTip = vietnamese ? "MS Key — Tiếng Việt (V)" : "MS Key — Tiếng Anh (E)"
        } else {
            button.toolTip = "MS Key — chưa gõ được tiếng Việt vì thiếu quyền Trợ năng. Bấm để xem cách cấp quyền."
        }
        rebuildMenu()
    }

    public func setTypingReady(_ ready: Bool) {
        guard ready != typingReady else { return }
        typingReady = ready
        updateStatusIcon(vietnamese: store?.effectiveVE ?? true)
    }

    public func refreshProfilesMenu() {
        rebuildMenu()
    }

    public func rebuildMenu() {
        guard let store else { return }
        let menu = NSMenu()
        if !typingReady {
            let warning = NSMenuItem(title: "Chưa gõ được tiếng Việt: MS Key thiếu quyền Trợ năng", action: nil, keyEquivalent: "")
            warning.image = NSImage(systemSymbolName: "exclamationmark.triangle.fill", accessibilityDescription: nil)
            warning.isEnabled = false
            menu.addItem(warning)
            menu.addItem(makeItem("Cấp quyền Trợ năng...", action: #selector(onGrantAccessibility)))
            menu.addItem(makeItem("Mở cài đặt Trợ năng...", action: #selector(onOpenAccessibilitySettings)))
            let hint = NSMenuItem(title: "Đã bật mà vẫn lỗi: xoá MS Key khỏi danh sách (–) rồi cấp lại", action: nil, keyEquivalent: "")
            hint.isEnabled = false
            menu.addItem(hint)
            menu.addItem(.separator())
        }
        let toggleTitle = store.effectiveVE ? "Chuyển sang Tiếng Anh (E)" : "Chuyển sang Tiếng Việt (V)"
        menu.addItem(makeItem(toggleTitle, action: #selector(onToggleVE)))
        menu.addItem(makeItem("Mở Bảng điều khiển...", action: #selector(onOpenSettings)))
        menu.addItem(.separator())

        let methodMenu = NSMenu()
        for m in InputMethodKind.allCases {
            let it = makeItem(m.label, action: #selector(onPickMethod(_:)), rep: m.rawValue)
            it.state = store.config.input_method == m ? .on : .off
            methodMenu.addItem(it)
        }
        let methodRoot = NSMenuItem(title: "Kiểu gõ", action: nil, keyEquivalent: "")
        methodRoot.submenu = methodMenu
        menu.addItem(methodRoot)

        let charsetMenu = NSMenu()
        for cs in CharsetKind.allCases {
            let it = makeItem(cs.label, action: #selector(onPickCharset(_:)), rep: cs.rawValue)
            it.state = store.config.charset == cs ? .on : .off
            charsetMenu.addItem(it)
        }
        let charsetRoot = NSMenuItem(title: "Bảng mã", action: nil, keyEquivalent: "")
        charsetRoot.submenu = charsetMenu
        menu.addItem(charsetRoot)

        let profileMenu = NSMenu()
        for name in store.config.allProfileNames() {
            let it = makeItem(name, action: #selector(onPickProfile(_:)), rep: name)
            it.state = store.config.activeProfile.caseInsensitiveCompare(name) == .orderedSame ? .on : .off
            profileMenu.addItem(it)
        }
        let profileRoot = NSMenuItem(title: "Hồ sơ", action: nil, keyEquivalent: "")
        profileRoot.submenu = profileMenu
        menu.addItem(profileRoot)

        menu.addItem(.separator())
        menu.addItem(makeItem("Chuyển đổi vùng chọn", action: #selector(onConvertSelection)))
        menu.addItem(makeItem("Chuyển mã nhanh Clipboard", action: #selector(onQuickConvertClipboard)))
        menu.addItem(makeItem("Thêm từ Esc gần nhất", action: #selector(onAddLastEscWord)))
        menu.addItem(makeItem("Công cụ chuyển mã...", action: #selector(onOpenConverter)))
        menu.addItem(makeItem("Bảng gõ tắt...", action: #selector(onOpenMacros)))
        menu.addItem(makeItem("Bảng từ điển cá nhân...", action: #selector(onOpenUserDict)))
        menu.addItem(makeItem("Gõ thử…", action: #selector(onOpenSandbox)))
        menu.addItem(makeItem("Mở rộng & sao lưu…", action: #selector(onOpenExtras)))
        let osdItem = makeItem("Hiện OSD chuyển V/E", action: #selector(onToggleOsd))
        osdItem.state = store.config.show_switch_osd ? .on : .off
        menu.addItem(osdItem)
        menu.addItem(.separator())

        let traceEnabled = TypingTrace.isEnabled
        let traceMenu = NSMenu()
        traceMenu.autoenablesItems = false
        let traceToggle = makeItem("Ghi vết gõ", action: #selector(onToggleTypingTrace))
        traceToggle.state = traceEnabled ? .on : .off
        traceMenu.addItem(traceToggle)
        let traceSave = makeItem("Lưu vết gõ vừa rồi…", action: #selector(onSaveTypingTrace))
        traceSave.isEnabled = traceEnabled
        traceMenu.addItem(traceSave)
        let traceRoot = NSMenuItem(title: "Chẩn đoán lỗi gõ", action: nil, keyEquivalent: "")
        traceRoot.submenu = traceMenu
        menu.addItem(traceRoot)

        menu.addItem(makeItem("Kiểm tra cập nhật...", action: #selector(onCheckUpdates)))
        menu.addItem(makeItem("Thoát MS Key", action: #selector(onQuit), key: "q"))
        self.menu = menu
    }

    @objc private func onStatusClick() {
        let event = NSApp.currentEvent
        let wantsMenu = !typingReady
            || event?.type == .rightMouseUp
            || event?.modifierFlags.contains(.control) == true
        guard wantsMenu, let item = statusItem, let button = item.button else {
            store?.toggleVE()
            return
        }
        rebuildMenu()
        item.menu = menu
        button.performClick(nil)
        item.menu = nil
    }

    private func makeItem(_ title: String, action: Selector, key: String = "", rep: Any? = nil) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: action, keyEquivalent: key)
        item.target = self
        item.representedObject = rep
        return item
    }

    static let letterInkHeight: CGFloat = 16

    static func letterImage(letter: String, vietnamese: Bool, ready: Bool = true) -> NSImage {
        let color: NSColor
        if !ready {
            color = .secondaryLabelColor
        } else if vietnamese {
            color = NSColor(srgbRed: 0xD1 / 255, green: 0x34 / 255, blue: 0x38 / 255, alpha: 1)
        } else {
            color = NSColor(srgbRed: 0x00 / 255, green: 0x78 / 255, blue: 0xD4 / 255, alpha: 1)
        }
        let probe = NSFont.systemFont(ofSize: 100, weight: .bold)
        let font = NSFont.systemFont(ofSize: 100 * letterInkHeight / probe.capHeight, weight: .bold)
        let text = NSAttributedString(string: letter, attributes: [.font: font, .foregroundColor: color])
        let ink = text.boundingRect(with: NSSize(width: 100, height: 100), options: [.usesDeviceMetrics])
        let size = NSSize(width: max(18, ceil(ink.width) + 2), height: 22)
        let image = NSImage(size: size, flipped: false) { rect in
            let baseline = NSPoint(x: rect.midX - ink.midX, y: rect.midY - ink.midY)
            text.draw(with: NSRect(origin: baseline, size: NSSize(width: 100, height: 100)), options: [])
            return true
        }
        image.isTemplate = false
        return image
    }

    @objc private func onToggleVE() { store?.toggleVE() }
    @objc private func onGrantAccessibility() { store?.requestAccessibility() }
    @objc private func onOpenAccessibilitySettings() { MSKeyStore.openAccessibilitySettings() }
    @objc private func onOpenSettings() { store?.showMainWindow() }
    @objc private func onOpenConverter() { store?.openSheet(.converter) }
    @objc private func onOpenMacros() { store?.openSheet(.macros) }
    @objc private func onOpenUserDict() { store?.openSheet(.userDict) }
    @objc private func onOpenSandbox() { store?.openSheet(.sandbox) }
    @objc private func onOpenExtras() { store?.openSheet(.extras) }
    @objc private func onToggleOsd() { store?.updateConfig { $0.show_switch_osd.toggle() } }
    @objc private func onQuickConvertClipboard() { store?.quickConvertPasteboard() }
    @objc private func onConvertSelection() { store?.triggerConvertSelection() }
    @objc private func onAddLastEscWord() { _ = store?.addLastEscWordToUserDict() }
    @objc private func onCheckUpdates() { store?.checkForUpdates(manual: true) }

    @objc private func onToggleTypingTrace() {
        if TypingTrace.isEnabled {
            TypingTrace.setEnabled(false)
            rebuildMenu()
            return
        }
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = "Ghi vết gõ"
        alert.informativeText = "Khi bật, MS Key nhớ vài trăm thao tác phím gần nhất trong bộ nhớ, gồm cả chữ bạn gõ (trừ ô mật khẩu mà MS Key nhận ra).\n\nKhông có gì được ghi ra đĩa hay gửi đi đâu cho tới khi bạn chọn “Lưu vết gõ vừa rồi”. Tắt ghi vết sẽ xoá phần đang nhớ.\n\nBật ghi vết gõ?"
        alert.addButton(withTitle: "Bật")
        let cancel = alert.addButton(withTitle: "Huỷ")
        cancel.keyEquivalent = "\u{1B}"
        NSApp.activate(ignoringOtherApps: true)
        if alert.runModal() == .alertFirstButtonReturn {
            TypingTrace.setEnabled(true)
        }
        rebuildMenu()
    }

    @objc private func onSaveTypingTrace() {
        do {
            let file = try TypingTrace.save()
            NSWorkspace.shared.activateFileViewerSelecting([file])
        } catch {
            let alert = NSAlert()
            alert.alertStyle = .warning
            alert.messageText = "Không lưu được vết gõ: \(error.localizedDescription)"
            alert.addButton(withTitle: "Đóng")
            NSApp.activate(ignoringOtherApps: true)
            alert.runModal()
        }
    }
    @objc private func onQuit() { NSApp.terminate(nil) }

    @objc private func onPickMethod(_ sender: NSMenuItem) {
        guard let raw = sender.representedObject as? String,
              let method = InputMethodKind(rawValue: raw) else { return }
        store?.updateConfig { $0.input_method = method }
    }

    @objc private func onPickCharset(_ sender: NSMenuItem) {
        guard let raw = sender.representedObject as? String,
              let cs = CharsetKind(rawValue: raw) else { return }
        store?.updateConfig { $0.charset = cs }
    }

    @objc private func onPickProfile(_ sender: NSMenuItem) {
        guard let name = sender.representedObject as? String else { return }
        _ = store?.applyProfile(name)
    }
}
