import AppKit
import ApplicationServices
import Carbon
import Foundation

private func cgEventTapCallback(
    proxy: CGEventTapProxy,
    type: CGEventType,
    event: CGEvent,
    userInfo: UnsafeMutableRawPointer?
) -> Unmanaged<CGEvent>? {
    guard let userInfo else { return Unmanaged.passUnretained(event) }
    let manager = Unmanaged<EventTapManager>.fromOpaque(userInfo).takeUnretainedValue()
    return manager.handleEvent(proxy: proxy, type: type, event: event)
}

public final class EventTapManager: @unchecked Sendable {
    private let lock = NSLock()
    private let rust: RustEngine
    private var config: MSKeyConfig
    private var effectiveVE: Bool
    private var hotkeys = MacHotkeyTracker()
    private var heldKeys = MacHeldKeys()
    private var hotkeyRepeat = HotkeyRepeatGuard()
    private var activeApp = ""
    private var eventTap: CFMachPort?
    private var runLoopSource: CFRunLoopSource?
    private var tapRunLoop: CFRunLoop?
    private var tapThread: Thread?
    private var tapGeneration: UInt64 = 0
    private var typingFocus: MacTypingFocus?
    private var focusGeneration: UInt64 = 0
    private var requestedFocusPID: pid_t?
    var onFocusRefresh: (@Sendable () -> Void)?
    private var sandboxFocused = false
    private var bufferActive = false
    private var previousWordFromEngine = false
    private var lastKeyUptime: TimeInterval = 0
    private var usesUSKeyboardLayout = true
    private var isSelectionPopupOpen = false
    private var pasteGeneration: UInt64 = 0
    private var pendingClipboard: PendingClipboard?
    private var clipboardCache: PendingClipboard?
    private var selectionGeneration: UInt64 = 0
    private var lastUserCommandUptime: TimeInterval = 0
    private var lastUserCopyUptime: TimeInterval = 0
    private var captureSuspended = false
    private var keyboardLayout: CFData?
    private var holdStrippedKeys: Set<UInt16> = []
    var setSystemCapsLock: @Sendable (Bool) -> Bool = MacCapsLock.setSystemState
    var frontmostPID: @Sendable () -> pid_t? = { NSWorkspace.shared.frontmostApplication?.processIdentifier }
    var isSecureInputEnabled: @Sendable () -> Bool = { IsSecureEventInputEnabled() }
    var selectionForReplacement: @Sendable (pid_t) -> CFRange? = MacAppDetector.selectionForReplacement
    var emitUnicode: @Sendable (String, CGKeyCode, Bool, Int, (CGEvent) -> Void) -> Int = CGEventEmitter.postUnicodeText
    var emitBackspaces: @Sendable (Int, Int, Bool, (CGEvent) -> Void) -> Int = CGEventEmitter.postBackspaces
    private let selectionQueue = DispatchQueue(label: "mskey.selection-convert")
    public var onSyncUI: (@Sendable (Bool, String, Bool) -> Void)?
    public var onConvertClipboard: (@Sendable () -> Void)?

    public init(rust: RustEngine, config: MSKeyConfig) {
        self.rust = rust
        self.config = config
        self.effectiveVE = config.vietnamese_enabled
    }

    public static func hasAccessibilityPermission(prompt: Bool) -> Bool {
        if prompt {
            let key = "AXTrustedCheckOptionPrompt" as CFString
            let opts = [key: kCFBooleanTrue!] as CFDictionary
            return AXIsProcessTrustedWithOptions(opts)
        }
        return AXIsProcessTrusted()
    }

    public enum TapState: Equatable, Sendable {
        case stopped
        case starting
        case enabled
        case disabled
    }

    public enum HealthAction: Equatable, Sendable {
        case none
        case start
        case recover
        case stop
    }

    public static func healthAction(trusted: Bool, state: TapState) -> HealthAction {
        switch (trusted, state) {
        case (true, .stopped): return .start
        case (true, .disabled): return .recover
        case (false, .starting), (false, .enabled), (false, .disabled): return .stop
        default: return .none
        }
    }

    public var tapState: TapState {
        lock.lock()
        defer { lock.unlock() }
        guard let tap = eventTap else {
            return tapThread == nil ? .stopped : .starting
        }
        return CGEvent.tapIsEnabled(tap: tap) ? .enabled : .disabled
    }

    public func recover() {
        lock.lock()
        let tap = eventTap
        lock.unlock()
        if let tap {
            CGEvent.tapEnable(tap: tap, enable: true)
            if CGEvent.tapIsEnabled(tap: tap) { return }
        }
        stop()
        start()
    }

    @discardableResult
    public func start() -> Bool {
        lock.lock()
        let alreadyRunning = eventTap != nil || tapThread != nil
        lock.unlock()
        if alreadyRunning { return true }
        guard Self.hasAccessibilityPermission(prompt: false) else { return false }

        let ready = DispatchSemaphore(value: 0)
        lock.lock()
        tapGeneration &+= 1
        let generation = tapGeneration
        let thread = Thread { [weak self] in
            self?.runTapLoop(generation: generation, ready: ready)
        }
        thread.name = "mskey.event-tap"
        thread.qualityOfService = .userInteractive
        tapThread = thread
        lock.unlock()
        thread.start()
        _ = ready.wait(timeout: .now() + 2.0)

        lock.lock()
        let started = eventTap != nil
        lock.unlock()
        return started
    }

    private func runTapLoop(generation: UInt64, ready: DispatchSemaphore) {
        let mask = (1 << CGEventType.keyDown.rawValue)
            | (1 << CGEventType.keyUp.rawValue)
            | (1 << CGEventType.flagsChanged.rawValue)
            | (1 << CGEventType.leftMouseDown.rawValue)
            | (1 << CGEventType.rightMouseDown.rawValue)
        let refcon = Unmanaged.passUnretained(self).toOpaque()
        guard let tap = CGEvent.tapCreate(
            tap: .cgSessionEventTap,
            place: .headInsertEventTap,
            options: .defaultTap,
            eventsOfInterest: CGEventMask(mask),
            callback: cgEventTapCallback,
            userInfo: refcon
        ) else {
            lock.lock()
            if tapGeneration == generation {
                tapThread = nil
            }
            lock.unlock()
            ready.signal()
            return
        }
        let source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0)
        let rl = CFRunLoopGetCurrent()
        lock.lock()
        guard tapGeneration == generation else {
            lock.unlock()
            CGEvent.tapEnable(tap: tap, enable: false)
            CFMachPortInvalidate(tap)
            ready.signal()
            return
        }
        heldKeys = MacHeldKeys()
        holdStrippedKeys.removeAll()
        hotkeys.forgetCapsLock()
        eventTap = tap
        runLoopSource = source
        tapRunLoop = rl
        lock.unlock()

        CFRunLoopAddSource(rl, source, .commonModes)
        CGEvent.tapEnable(tap: tap, enable: true)
        ready.signal()
        CFRunLoopRun()

        CFRunLoopRemoveSource(rl, source, .commonModes)
        CGEvent.tapEnable(tap: tap, enable: false)
        CFMachPortInvalidate(tap)
        lock.lock()
        if let cur = eventTap, CFEqual(cur, tap) {
            eventTap = nil
            runLoopSource = nil
            tapRunLoop = nil
            tapThread = nil
        }
        lock.unlock()
    }

    public func stop() {
        lock.lock()
        tapGeneration &+= 1
        let tap = eventTap
        let src = runLoopSource
        let rl = tapRunLoop
        eventTap = nil
        runLoopSource = nil
        tapRunLoop = nil
        tapThread = nil
        lock.unlock()
        if let tap {
            CGEvent.tapEnable(tap: tap, enable: false)
        }
        if let rl {
            if let src {
                CFRunLoopRemoveSource(rl, src, .commonModes)
            }
            CFRunLoopStop(rl)
        }
    }

    public func updateConfig(_ cfg: MSKeyConfig) {
        lock.lock()
        config = cfg
        effectiveVE = cfg.vietnamese_enabled
        rust.setConfig(cfg)
        rust.setTemporaryEnglish(false)
        markBufferInactive("config")
        hotkeys.reset()
        activeApp = ""
        clipboardCache = nil
        lock.unlock()
    }

    public func setCaptureSuspended(_ suspended: Bool) {
        lock.lock()
        defer { lock.unlock() }
        guard captureSuspended != suspended else { return }
        captureSuspended = suspended
        rust.resetAll()
        rust.setTemporaryEnglish(false)
        hotkeys.reset()
        hotkeys.forgetCapsLock()
        markBufferInactive("suspend")
    }

    @MainActor
    func updateKeyboardLayout(isUS: Bool, layout: CFData? = MacAppDetector.currentLayoutData()) {
        lock.lock()
        defer { lock.unlock() }
        keyboardLayout = layout
        guard usesUSKeyboardLayout != isUS else { return }
        usesUSKeyboardLayout = isUS
        if config.disable_on_non_us_layout {
            rust.resetAll()
            markBufferInactive("layout")
        }
    }

    public func setSandboxFocused(_ focused: Bool) {
        lock.lock()
        sandboxFocused = focused
        if focused {
            rust.resetAll()
            markBufferInactive("sandbox")
        }
        lock.unlock()
    }

    var isComposingWord: Bool {
        lock.lock()
        defer { lock.unlock() }
        return bufferActive
    }

    static func continuesWord(_ composing: String, wordBeforeCaret: String?) -> Bool {
        guard let wordBeforeCaret, !wordBeforeCaret.isEmpty else { return false }
        return composing == wordBeforeCaret || (wordBeforeCaret.count > 1 && composing.hasPrefix(wordBeforeCaret))
    }

    func updateTypingFocus(_ focus: MacTypingFocus?, targetChanged reportedChange: Bool, wordBeforeCaret: String? = nil) {
        lock.lock()
        let keepsWord = reportedChange && bufferActive && focus?.secureField == false
            && focus?.pid == typingFocus?.pid
            && Self.continuesWord(rust.currentWord(), wordBeforeCaret: wordBeforeCaret)
        let targetChanged = reportedChange && !keepsWord
        if TypingTrace.isEnabled, targetChanged || typingFocus != focus {
            let changed = targetChanged ? 1 : 0
            if let focus {
                let app = TypingTrace.quoted(focus.appName, tail: 32)
                let secure = focus.secureField ? 1 : 0
                TypingTrace.record("focus", "app=\(app) pid=\(focus.pid) sec=\(secure) target=\(changed)")
            } else {
                TypingTrace.record("focus", "app=none target=\(changed)")
            }
        }
        if targetChanged || typingFocus != focus { focusGeneration &+= 1 }
        typingFocus = focus
        if focus != nil { requestedFocusPID = nil }
        if targetChanged {
            rust.resetAll()
            rust.setTemporaryEnglish(false)
            hotkeys.reset()
            markBufferInactive("focus-target")
        }
        let sync = focus.flatMap { applyActiveAppInsideLock(appName: $0.appName) }
        lock.unlock()
        if let sync { onSyncUI?(sync.0, sync.1, false) }
    }

    private func applyActiveAppInsideLock(appName: String) -> (Bool, String)? {
        let normApp = appName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !normApp.isEmpty, normApp != activeApp else { return nil }
        activeApp = normApp
        rust.resetAll()
        rust.setTemporaryEnglish(false)
        markBufferInactive("app")
        hotkeys.reset()
        return (effectiveVE, activeApp)
    }

    private func makeSendOptionsInsideLock(activeApp: String) -> SendOptions {
        let delayMs = config.send_delay_ms > 0
            ? min(Int(config.send_delay_ms), 25)
            : (config.mechanism == .compatibleHook ? 1 : 0)
        let isBrowser = MacAppDetector.isBrowserOrSpotlight(activeApp)
        return SendOptions(
            heldKeys: heldKeys,
            useClipboard: config.use_clipboard_send || config.mechanism == .compatibleHook,
            standardMode: config.standard_key_send || MacAppDetector.isTerminalApp(activeApp),
            delayMs: delayMs,
            browserFix1: config.fix_browser_suggest_1 && isBrowser,
            browserFix2: config.fix_browser_suggest_2 && isBrowser
        )
    }

    private func consumePopupKey(_ keyCode: UInt16) {
        lock.lock()
        isSelectionPopupOpen = false
        hotkeyRepeat.hold(keyCode)
        lock.unlock()
    }

    private func clearSelectionPopupFlag() {
        lock.lock()
        isSelectionPopupOpen = false
        lock.unlock()
    }

    public func triggerConvertSelection(fromMenuBar: Bool = false) {
        lock.lock()
        selectionGeneration &+= 1
        let generation = selectionGeneration
        rust.resetAll()
        markBufferInactive("convert-selection")
        lock.unlock()

        selectionQueue.async { [weak self] in
            guard let self else { return }
            if fromMenuBar {
                usleep(140_000)
            }
            for _ in 0..<20 where self.hasPendingClipboard {
                usleep(10_000)
            }
            let prep = self.runOnMainSync { () -> (pid_t, CGPoint, [[(String, Data)]], Int) in
                let pid = NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0
                let anchor = MacAppDetector.anchorPointNearCaretOrCursor()
                let pb = NSPasteboard.general
                self.restorePendingClipboard(on: pb)
                let saved = PasteboardSnapshot.capture(pb)
                let countBefore = pb.changeCount
                return (pid, anchor, saved, countBefore)
            }

            let copyPostedAt = ProcessInfo.processInfo.systemUptime
            CGEventEmitter.postVirtualKey(CGKeyCode(kVK_ANSI_C), flags: .maskCommand, delayMs: 0)

            var copied: String?
            var countAfterCopy = prep.3
            var abandoned = false
            for _ in 0..<100 where self.isCurrentSelection(generation) {
                usleep(10_000)
                let poll = self.runOnMainSync { () -> (Int, String?) in
                    let pb = NSPasteboard.general
                    let count = pb.changeCount
                    return (count, count == prep.3 ? nil : pb.string(forType: .string))
                }
                let outcome = self.copyPollOutcome(countBefore: prep.3, countNow: poll.0, copyPostedAt: copyPostedAt)
                if outcome == .abandoned { abandoned = true }
                if poll.0 != prep.3 {
                    countAfterCopy = poll.0
                    copied = poll.1
                    break
                }
            }

            if abandoned || countAfterCopy == prep.3 {
                let observed = countAfterCopy == prep.3 ? nil : countAfterCopy
                DispatchQueue.main.asyncAfter(deadline: .now() + .seconds(observed == nil ? 1 : 0)) {
                    self.restoreAfterLateCopy(
                        prep.2, countBefore: prep.3, countObserved: observed,
                        copyPostedAt: copyPostedAt, generation: generation
                    )
                }
                return
            }

            guard let text = copied, !text.isEmpty else {
                self.runOnMainSync {
                    let pb = NSPasteboard.general
                    if pb.changeCount != prep.3 {
                        PasteboardSnapshot.restore(prep.2, to: pb)
                    }
                }
                return
            }

            self.lock.lock()
            self.isSelectionPopupOpen = true
            self.lock.unlock()

            let targetPid = prep.0
            let anchor = prep.1
            let saved = prep.2

            Task { @MainActor [weak self] in
                guard let self else { return }
                SelectionActionPanel.shared.show(
                    previewText: text,
                    anchor: anchor,
                    onSelect: { [weak self] item in
                        guard let self else { return }
                        self.clearSelectionPopupFlag()
                        let transformed = RustEngine.convertWithEncoding(
                            text,
                            from: .auto,
                            to: .unicode,
                            caseTransform: item.caseTransform
                        )
                        let pb = NSPasteboard.general
                        pb.clearContents()
                        pb.setString(transformed, forType: .string)
                        let expectedPasteCount = pb.changeCount
                        if targetPid > 0,
                           NSWorkspace.shared.frontmostApplication?.processIdentifier != targetPid,
                           let app = NSRunningApplication(processIdentifier: targetPid) {
                            app.activate()
                        }
                        self.selectionQueue.async {
                            usleep(35_000)
                            CGEventEmitter.postVirtualKey(CGKeyCode(kVK_ANSI_V), flags: .maskCommand, delayMs: 0)
                            usleep(145_000)
                            Task { @MainActor in
                                let pbNow = NSPasteboard.general
                                if pbNow.changeCount == expectedPasteCount {
                                    PasteboardSnapshot.restore(saved, to: pbNow)
                                }
                            }
                        }
                    },
                    onCancel: { [weak self] in
                        guard let self else { return }
                        self.clearSelectionPopupFlag()
                        let pb = NSPasteboard.general
                        if pb.changeCount == countAfterCopy {
                            PasteboardSnapshot.restore(saved, to: pb)
                        }
                    }
                )
            }
        }
    }

    private func isCurrentSelection(_ generation: UInt64) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return selectionGeneration == generation
    }

    static func lateCopyNeedsRestore(
        countBefore: Int, countNow: Int, countObserved: Int? = nil,
        copyPostedAt: TimeInterval, lastUserCopy: TimeInterval
    ) -> Bool {
        lastUserCopy < copyPostedAt && countNow != countBefore && countNow == countObserved ?? countNow
    }

    enum CopyPollOutcome: Equatable {
        case waiting
        case captured
        case abandoned
    }

    static func copyPollOutcome(
        countBefore: Int, countNow: Int, copyPostedAt: TimeInterval, lastUserCommand: TimeInterval
    ) -> CopyPollOutcome {
        guard lastUserCommand < copyPostedAt else { return .abandoned }
        return countNow == countBefore ? .waiting : .captured
    }

    private func copyPollOutcome(countBefore: Int, countNow: Int, copyPostedAt: TimeInterval) -> CopyPollOutcome {
        lock.lock()
        defer { lock.unlock() }
        return Self.copyPollOutcome(
            countBefore: countBefore, countNow: countNow, copyPostedAt: copyPostedAt, lastUserCommand: lastUserCommandUptime
        )
    }

    private func restoreAfterLateCopy(
        _ saved: [[(String, Data)]], countBefore: Int, countObserved: Int?,
        copyPostedAt: TimeInterval, generation: UInt64
    ) {
        let pb = NSPasteboard.general
        lock.lock()
        let needed = selectionGeneration == generation
            && pendingClipboard == nil
            && Self.lateCopyNeedsRestore(
                countBefore: countBefore, countNow: pb.changeCount, countObserved: countObserved,
                copyPostedAt: copyPostedAt, lastUserCopy: lastUserCopyUptime
            )
        lock.unlock()
        if needed { PasteboardSnapshot.restore(saved, to: pb) }
    }

    static func isCopyOrCut(keyCode: UInt16, flags: UInt64, scalar: UInt32?) -> Bool {
        guard flags & CGEventFlags.maskCommand.rawValue != 0 else { return false }
        if let letter = scalar.flatMap(UnicodeScalar.init), letter.isASCII, letter.properties.isAlphabetic {
            return ["c", "x"].contains(letter.properties.lowercaseMapping)
        }
        return Int(keyCode) == kVK_ANSI_C || Int(keyCode) == kVK_ANSI_X
    }

    private func noteUserCommandInsideLock(_ event: CGEvent, keyCode: UInt16) {
        lastUserCommandUptime = ProcessInfo.processInfo.systemUptime
        let scalar = Self.extractScalar(from: event, keyCode: keyCode)
        if Self.isCopyOrCut(keyCode: keyCode, flags: event.flags.rawValue, scalar: scalar) {
            lastUserCopyUptime = lastUserCommandUptime
        }
    }

    private var hasPendingClipboard: Bool {
        lock.lock()
        defer { lock.unlock() }
        return pendingClipboard != nil
    }

    func handleEvent(
        proxy: CGEventTapProxy,
        type: CGEventType,
        event: CGEvent
    ) -> Unmanaged<CGEvent>? {
        if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
            lock.lock()
            heldKeys = MacHeldKeys()
            rust.resetAll()
            rust.setTemporaryEnglish(false)
            hotkeys.reset()
            hotkeys.forgetCapsLock()
            holdStrippedKeys.removeAll()
            markBufferInactive(type == .tapDisabledByTimeout ? "tap-timeout" : "tap-user-input", always: true)
            let tap = eventTap
            lock.unlock()
            if let tap { CGEvent.tapEnable(tap: tap, enable: true) }
            return Unmanaged.passUnretained(event)
        }
        if event.getIntegerValueField(.eventSourceUserData) == mskeyEventTag {
            if TypingTrace.isEnabled {
                traceEcho(type: type, event: event)
            }
            return Unmanaged.passUnretained(event)
        }
        if type == .leftMouseDown || type == .rightMouseDown {
            lock.lock()
            rust.resetWord()
            rust.setTemporaryEnglish(false)
            markBufferInactive("mouse")
            lastUserCommandUptime = ProcessInfo.processInfo.systemUptime
            hotkeys.taintHeldChord()
            hotkeys.reset()
            lock.unlock()
            return Unmanaged.passUnretained(event)
        }
        lock.lock()
        let suspended = captureSuspended
        lock.unlock()
        if type == .flagsChanged {
            return suspended ? Unmanaged.passUnretained(event) : handleFlagsChanged(event)
        }
        if type == .keyDown || type == .keyUp {
            let code = CGKeyCode(truncatingIfNeeded: event.getIntegerValueField(.keyboardEventKeycode))
            if type == .keyDown && !suspended && handleKeyDown(event, proxy: proxy) == nil { return nil }
            lock.lock()
            if type == .keyUp {
                hotkeyRepeat.release(UInt16(code))
                if holdStrippedKeys.remove(UInt16(code)) != nil {
                    stripHoldModifierInsideLock(event, keyCode: UInt16(code))
                }
            }
            heldKeys.set(code, down: type == .keyDown)
            lock.unlock()
        }
        return Unmanaged.passUnretained(event)
    }

    private func handleFlagsChanged(_ event: CGEvent) -> Unmanaged<CGEvent>? {
        let keyCode = UInt16(event.getIntegerValueField(.keyboardEventKeycode))
        let flags = event.flags.rawValue
        lock.lock()
        let sig = hotkeys.handleFlagsChanged(
            preset: config.switch_preset,
            flags: flags,
            quickCapslockSwitch: config.quickCapslockSwitch,
            keyCode: keyCode
        )
        let releasesCapsLock = sig == .toggleVE && Int(keyCode) == kVK_CapsLock && event.flags.contains(.maskAlphaShift)
        if releasesCapsLock { hotkeys.noteCapsLock(on: false) }
        let holdChange = hotkeys.updateHoldEnglish(holdKey: config.holdEnglishKey, flags: flags, keyCode: keyCode)
        if let holdState = holdChange {
            rust.setTemporaryEnglish(holdState)
        }
        let hidden = typingFocus?.secureField == true
        let uiSync = sig == .toggleVE ? toggleVEInsideLock() : nil
        lock.unlock()
        if TypingTrace.isEnabled {
            traceFlagsChanged(event, keyCode: keyCode, hidden: hidden, hold: holdChange)
        }
        if releasesCapsLock { releaseCapsLock() }
        if let uiSync {
            dispatchSyncUI(ve: uiSync.0, app: uiSync.1, beep: uiSync.2, userInitiated: true)
        }
        return Unmanaged.passUnretained(event)
    }

    private func releaseCapsLock() {
        let setState = setSystemCapsLock
        DispatchQueue.global(qos: .userInteractive).async {
            guard !setState(false) else { return }
            self.lock.lock()
            self.hotkeys.noteCapsLock(on: true)
            self.lock.unlock()
        }
    }

    @discardableResult
    private func stripHoldModifierInsideLock(_ event: CGEvent, keyCode: UInt16) -> Bool {
        guard let layout = keyboardLayout,
              let stripped = MacKeycode.holdStrippedKey(
                holdKey: config.holdEnglishKey, keyCode: keyCode, flags: event.flags.rawValue, layout: layout,
                keyboardType: UInt32(truncatingIfNeeded: event.getIntegerValueField(.keyboardEventKeyboardType))
              ) else { return false }
        event.flags = CGEventFlags(rawValue: stripped.flags)
        var units = Array(stripped.text.utf16)
        event.keyboardSetUnicodeString(stringLength: units.count, unicodeString: &units)
        return true
    }

    private struct KeyTrace {
        var route = "engine"
        var hidden = false
        var hold: Bool?
    }

    private func handleKeyDown(_ event: CGEvent, proxy: CGEventTapProxy) -> Unmanaged<CGEvent>? {
        var trace = KeyTrace()
        let result = routeKeyDown(event, proxy: proxy, trace: &trace)
        if TypingTrace.isEnabled {
            traceKeyDown(event, trace: trace, consumed: result == nil)
        }
        return result
    }

    private func routeKeyDown(_ event: CGEvent, proxy: CGEventTapProxy, trace: inout KeyTrace) -> Unmanaged<CGEvent>? {
        let keyCode = UInt16(event.getIntegerValueField(.keyboardEventKeycode))
        let vk = MacKeycode.toPortableVK(keyCode)
        let flags = event.flags.rawValue

        lock.lock()
        if hotkeyRepeat.isRepeat(keyCode) {
            trace.route = "hotkey-repeat"
            lock.unlock()
            return nil
        }
        let popupOpen = isSelectionPopupOpen
        lock.unlock()
        if popupOpen {
            if Int(keyCode) == kVK_Escape {
                trace.route = "popup"
                consumePopupKey(keyCode)
                Task { @MainActor in SelectionActionPanel.shared.cancel() }
                return nil
            }
            if (flags & Self.commandModifierMask) == 0, let choice = MacKeycode.selectionDigit(for: keyCode) {
                trace.route = "popup"
                consumePopupKey(keyCode)
                Task { @MainActor in SelectionActionPanel.shared.triggerShortcutKey(choice) }
                return nil
            }
            clearSelectionPopupFlag()
            Task { @MainActor in SelectionActionPanel.shared.cancel() }
        }

        let targetPID = pid_t(truncatingIfNeeded: event.getIntegerValueField(.eventTargetUnixProcessID))
        let frontPID = frontmostPID()
        let secureInput = isSecureInputEnabled()

        lock.lock()
        if let holdState = hotkeys.updateHoldEnglish(holdKey: config.holdEnglishKey, flags: flags, keyCode: nil) {
            rust.setTemporaryEnglish(holdState)
            trace.hold = holdState
        }
        var pendingAppSync: (Bool, String)?
        let focus = typingFocus
        trace.hidden = secureInput || focus?.secureField == true
        if let frontPID, focus?.pid != frontPID, requestedFocusPID != frontPID {
            requestedFocusPID = frontPID
            onFocusRefresh?()
        }
        if let focus {
            pendingAppSync = applyActiveAppInsideLock(appName: focus.appName)
        }
        let sig = hotkeys.handleKeyDown(
            preset: config.switch_preset,
            customSwitch: config.custom_switch_hotkey,
            convertHotkey: config.clipboard_convert_hotkey,
            vk: vk,
            flags: flags,
            undoHotkey: config.undoLastWordHotkey,
            convertSelectionHotkey: config.convertSelectionHotkey
        )
        if sig == .toggleVE || sig == .convertClipboard { hotkeyRepeat.hold(keyCode) }
        if sig == .toggleVE {
            trace.route = "toggle-ve"
            let uiSync = toggleVEInsideLock()
            lock.unlock()
            dispatchSyncUI(ve: uiSync.0, app: uiSync.1, beep: uiSync.2, userInitiated: true)
            return nil
        }
        if sig == .convertClipboard {
            trace.route = "convert-clipboard"
            rust.resetAll()
            markBufferInactive("convert-clipboard")
            lock.unlock()
            if let s = pendingAppSync {
                DispatchQueue.main.async { self.onSyncUI?(s.0, s.1, false) }
            }
            DispatchQueue.main.async { self.onConvertClipboard?() }
            return nil
        }
        let skipFocus = focus?.allowsTyping(targetPID: targetPID, frontPID: frontPID, secureInput: secureInput) != true
        if skipFocus {
            let gate = Self.traceGate(focus, targetPID: targetPID, frontPID: frontPID, secureInput: secureInput)
            trace.route = gate
            rust.resetAll()
            markBufferInactive(gate)
            if flags & Self.commandModifierMask != 0 {
                noteUserCommandInsideLock(event, keyCode: keyCode)
            }
            lock.unlock()
            if let s = pendingAppSync {
                DispatchQueue.main.async { self.onSyncUI?(s.0, s.1, false) }
            }
            return Unmanaged.passUnretained(event)
        }
        if sig == .convertSelection {
            hotkeyRepeat.hold(keyCode)
            trace.route = "convert-selection"
            rust.resetAll()
            markBufferInactive("convert-selection")
            lock.unlock()
            if let s = pendingAppSync {
                DispatchQueue.main.async { self.onSyncUI?(s.0, s.1, false) }
            }
            triggerConvertSelection(fromMenuBar: false)
            return nil
        }
        if sig == .undoLastWord {
            trace.route = "undo"
            let undoTracing = TypingTrace.isEnabled
            let undoBefore = undoTracing ? rust.currentWord() : ""
            let undoAct = rust.toggleLastCommittedWord()
            if undoTracing {
                traceEngine("undo", before: undoBefore, act: undoAct)
            }
            if undoAct.replace {
                hotkeyRepeat.hold(keyCode)
                markBufferInactive("undo")
                let undoOpts = makeSendOptionsInsideLock(activeApp: activeApp)
                lock.unlock()
                if let s = pendingAppSync {
                    DispatchQueue.main.async { self.onSyncUI?(s.0, s.1, false) }
                }
                return applyAction(undoAct, original: event, triggerKeyCode: keyCode, opts: undoOpts, cursorLeft: 0, proxy: proxy)
            }
            lock.unlock()
            if let s = pendingAppSync {
                DispatchQueue.main.async { self.onSyncUI?(s.0, s.1, false) }
            }
            return Unmanaged.passUnretained(event)
        }

        if hotkeys.holdEnglishActive && effectiveVE && stripHoldModifierInsideLock(event, keyCode: keyCode) {
            holdStrippedKeys.insert(keyCode)
        }
        let hasAccelMod = (event.flags.rawValue & Self.commandModifierMask) != 0
        let inSandbox = sandboxFocused && focus?.pid == ProcessInfo.processInfo.processIdentifier
        if inSandbox || hasAccelMod {
            trace.route = hasAccelMod ? "accel" : "sandbox"
            if hasAccelMod {
                rust.resetWord()
                markBufferInactive("accel")
                noteUserCommandInsideLock(event, keyCode: keyCode)
            }
            lock.unlock()
            if let s = pendingAppSync {
                DispatchQueue.main.async { self.onSyncUI?(s.0, s.1, false) }
            }
            return Unmanaged.passUnretained(event)
        }

        let bypassLayout = config.disable_on_non_us_layout && !usesUSKeyboardLayout
        let opts = makeSendOptionsInsideLock(activeApp: activeApp)
        lock.unlock()

        if let s = pendingAppSync {
            DispatchQueue.main.async { self.onSyncUI?(s.0, s.1, false) }
        }
        if bypassLayout {
            trace.route = "layout"
            return Unmanaged.passUnretained(event)
        }
        return processKeyAction(event: event, keyCode: keyCode, opts: opts, proxy: proxy, trace: &trace)
    }

    private static let commandModifierMask = CGEventFlags.maskCommand.rawValue
        | CGEventFlags.maskControl.rawValue | CGEventFlags.maskAlternate.rawValue
    static let accessibilitySettleSeconds: TimeInterval = 0.6

    private func processKeyAction(
        event: CGEvent,
        keyCode: UInt16,
        opts: SendOptions,
        proxy: CGEventTapProxy,
        trace: inout KeyTrace
    ) -> Unmanaged<CGEvent>? {
        lock.lock()
        defer { lastKeyUptime = ProcessInfo.processInfo.systemUptime }
        let tracing = TypingTrace.isEnabled
        var cursorLeft = 0
        var selectionTarget: (pid: pid_t, generation: UInt64)?
        let act: KeyActionResult
        if Int(keyCode) == kVK_Escape {
            let before = tracing ? rust.currentWord() : ""
            act = rust.processEscape()
            if tracing {
                traceEngine("esc", before: before, act: act)
            }
            markBufferInactive("escape")
        } else if Int(keyCode) == kVK_Delete {
            let restoresEngineWord = previousWordFromEngine
            let axSettled = ProcessInfo.processInfo.systemUptime - lastKeyUptime > Self.accessibilitySettleSeconds
            let tryReedit = config.reeditSurroundingWord && effectiveVE && !bufferActive && !restoresEngineWord && axSettled
            if tryReedit {
                lock.unlock()
                let surrounding = MacAppDetector.surroundingWordBeforeCaret()
                lock.lock()
                if let word = surrounding, word.count > 1 {
                    let remaining = String(word.dropLast())
                    rust.hydrateWord(remaining)
                    bufferActive = true
                    if tracing {
                        let read = TypingTrace.quoted(word, tail: 16)
                        let hydrated = TypingTrace.quoted(remaining, tail: 16)
                        TypingTrace.record("sur", "src=ax read=\(read) use=1 word=\(hydrated)")
                    }
                    trace.route = "reedit"
                    lock.unlock()
                    return Unmanaged.passUnretained(event)
                }
                if tracing {
                    let read = surrounding.map { TypingTrace.quoted($0, tail: 16) } ?? "none"
                    TypingTrace.record("sur", "src=ax read=\(read) use=0")
                }
            } else if tracing && config.reeditSurroundingWord && effectiveVE && !bufferActive {
                let previous = restoresEngineWord ? 1 : 0
                let settled = axSettled ? 1 : 0
                TypingTrace.record("sur", "src=ax skip prev=\(previous) settled=\(settled)")
            }
            let before = tracing ? rust.currentWord() : ""
            act = rust.processBackspace()
            if tracing {
                traceEngine("bksp", before: before, act: act)
            }
            if restoresEngineWord { previousWordFromEngine = false }
            bufferActive = !rust.currentWord().isEmpty
            if act.replace {
                cursorLeft = rust.takePendingCursorLeft()
            }
        } else if MacKeycode.isNavigationKey(keyCode) {
            trace.route = "nav"
            rust.resetWord()
            markBufferInactive("nav")
            lock.unlock()
            return Unmanaged.passUnretained(event)
        } else if let scalar = Self.extractScalar(from: event, keyCode: keyCode) {
            if rust.needsClipboard(for: scalar) {
                lock.unlock()
                let clip = Self.clipboardTextForMacro()
                lock.lock()
                rust.setClipboardText(clip)
            }
            let isDelim = rust.isActiveDelimiter(scalar: scalar) || scalar == 10 || scalar == 9
            let before = tracing ? rust.currentWord() : ""
            act = rust.processKey(scalar: scalar)
            if tracing {
                traceEngine("key", before: before, act: act)
            }
            bufferActive = !isDelim
            previousWordFromEngine = isDelim && rust.isActiveDelimiter(scalar: scalar)
            if act.replace {
                cursorLeft = rust.takePendingCursorLeft()
                if !isDelim, cursorLeft == 0, config.fix_browser_suggest_1, !opts.browserFix1,
                   config.charset == .unicode, act.replacesOneVietnameseLetter,
                   let focus = typingFocus, !focus.secureField, !MacAppDetector.isTerminalApp(focus.appName) {
                    selectionTarget = (focus.pid, focusGeneration)
                }
            }
        } else {
            trace.route = "no-scalar"
            rust.resetWord()
            markBufferInactive("no-scalar")
            lock.unlock()
            return Unmanaged.passUnretained(event)
        }
        lock.unlock()
        var output = opts
        if let target = selectionTarget {
            let selection = selectionForReplacement(target.pid)
            let stillActive = frontmostPID() == target.pid && !isSecureInputEnabled()
            lock.lock()
            defer { lock.unlock() }
            guard stillActive, focusGeneration == target.generation else {
                rust.resetAll()
                markBufferInactive("selection-focus")
                return Unmanaged.passUnretained(event)
            }
            if let selection, selection.location > 0, selection.length > 0 {
                output.browserFix1 = true
            }
        }
        return applyAction(act, original: event, triggerKeyCode: keyCode, opts: output, cursorLeft: cursorLeft, proxy: proxy)
    }

    private func markBufferInactive(_ reason: @autoclosure () -> String, always: Bool = false) {
        if TypingTrace.isEnabled, always || bufferActive || previousWordFromEngine {
            let why = reason()
            let buffer = bufferActive ? 1 : 0
            let previous = previousWordFromEngine ? 1 : 0
            TypingTrace.record("reset", "why=\(why) buf=\(buffer) prev=\(previous)")
        }
        bufferActive = false
        previousWordFromEngine = false
    }

    private func toggleVEInsideLock() -> (Bool, String, Bool) {
        let next = !effectiveVE
        effectiveVE = next
        config.vietnamese_enabled = next
        rust.setEnabled(next)
        rust.resetAll()
        rust.setTemporaryEnglish(hotkeys.holdEnglishActive)
        markBufferInactive(next ? "toggle-vi" : "toggle-en", always: true)
        return (next, activeApp, config.beep_on_switch)
    }

    private func traceEngine(_ operation: String, before: String, act: KeyActionResult) {
        let after = rust.currentWord()
        let action = act.replace ? "repl" : "pass"
        let vietnamese = effectiveVE ? 1 : 0
        let from = TypingTrace.quoted(before, tail: 16)
        let to = TypingTrace.quoted(after, tail: 16)
        TypingTrace.record("eng", "op=\(operation) act=\(action) vi=\(vietnamese) word=\(from)->\(to)")
    }

    private func traceKeyDown(_ event: CGEvent, trace: KeyTrace, consumed: Bool) {
        let decision = consumed ? "eat" : "pass"
        let repeated = event.getIntegerValueField(.keyboardEventAutorepeat) != 0 ? 1 : 0
        let sourcePID = event.getIntegerValueField(.eventSourceUnixProcessID)
        let injected = sourcePID != 0 ? 1 : 0
        if trace.hidden {
            TypingTrace.record(
                "key",
                "\(TypingTrace.hiddenKey) dn rep=\(repeated) inj=\(injected) via=\(trace.route) -> \(decision)"
            )
            return
        }
        let keyCode = UInt16(truncatingIfNeeded: event.getIntegerValueField(.keyboardEventKeycode))
        let code = Self.traceHex(keyCode)
        let portable = Self.traceHex(MacKeycode.toPortableVK(keyCode))
        let characters = Self.traceCharacters(event)
        let modifiers = Self.traceModifiers(event.flags.rawValue)
        var detail = "kc=\(code) vk=\(portable) ch=\(characters) dn mods=\(modifiers) rep=\(repeated) inj=\(injected)"
        if sourcePID != 0 {
            detail += " spid=\(sourcePID)"
        }
        if let hold = trace.hold {
            detail += " hold=\(hold ? 1 : 0)"
        }
        detail += " age=\(Self.traceAge(event)) via=\(trace.route) -> \(decision)"
        TypingTrace.record("key", detail)
    }

    private func traceFlagsChanged(_ event: CGEvent, keyCode: UInt16, hidden: Bool, hold: Bool?) {
        let sourcePID = event.getIntegerValueField(.eventSourceUnixProcessID)
        let injected = sourcePID != 0 ? 1 : 0
        if hidden || isSecureInputEnabled() {
            TypingTrace.record("key", "\(TypingTrace.hiddenKey) fl inj=\(injected) -> pass")
            return
        }
        let code = Self.traceHex(keyCode)
        let modifiers = Self.traceModifiers(event.flags.rawValue)
        var detail = "kc=\(code) fl mods=\(modifiers) inj=\(injected)"
        if sourcePID != 0 {
            detail += " spid=\(sourcePID)"
        }
        if let hold {
            detail += " hold=\(hold ? 1 : 0)"
        }
        detail += " age=\(Self.traceAge(event)) -> pass"
        TypingTrace.record("key", detail)
    }

    private func traceEcho(type: CGEventType, event: CGEvent) {
        let keyCode = UInt16(truncatingIfNeeded: event.getIntegerValueField(.keyboardEventKeycode))
        let code = Self.traceHex(keyCode)
        let modifiers = Self.traceModifiers(event.flags.rawValue)
        if type == .keyDown {
            let characters = Self.traceCharacters(event)
            TypingTrace.record("echo", "kc=\(code) ch=\(characters) dn mods=\(modifiers)")
        } else if type == .flagsChanged {
            TypingTrace.record("echo", "kc=\(code) fl mods=\(modifiers)")
        }
    }

    private static func traceGate(_ focus: MacTypingFocus?, targetPID: pid_t, frontPID: pid_t?, secureInput: Bool) -> String {
        guard let focus else { return "no-focus" }
        if secureInput { return "secure-input" }
        if focus.secureField { return "secure-field" }
        if frontPID != focus.pid { return "front-mismatch" }
        return "target-mismatch"
    }

    private static func traceHex<T: BinaryInteger>(_ value: T) -> String {
        let text = String(value, radix: 16, uppercase: true)
        return text.count < 2 ? "0" + text : text
    }

    private static func traceModifiers(_ flags: UInt64) -> String {
        var out = ""
        if (flags & CGEventFlags.maskShift.rawValue) != 0 { out += "S" }
        if (flags & CGEventFlags.maskControl.rawValue) != 0 { out += "C" }
        if (flags & CGEventFlags.maskAlternate.rawValue) != 0 { out += "A" }
        if (flags & CGEventFlags.maskCommand.rawValue) != 0 { out += "M" }
        if (flags & CGEventFlags.maskAlphaShift.rawValue) != 0 { out += "L" }
        if (flags & CGEventFlags.maskSecondaryFn.rawValue) != 0 { out += "F" }
        return out.isEmpty ? "-" : out
    }

    private static func traceCharacters(_ event: CGEvent) -> String {
        var length = 0
        var chars = [UniChar](repeating: 0, count: 4)
        event.keyboardGetUnicodeString(maxStringLength: 4, actualStringLength: &length, unicodeString: &chars)
        let text = String(decoding: chars.prefix(min(max(length, 0), 4)), as: UTF16.self)
        return TypingTrace.quoted(text, tail: 4)
    }

    private static func traceAge(_ event: CGEvent) -> Int {
        let seconds = ProcessInfo.processInfo.systemUptime - Double(event.timestamp) / 1_000_000_000
        return Int(min(max(seconds * 1000, 0), 999_999))
    }

    private func dispatchSyncUI(ve: Bool, app: String, beep: Bool, userInitiated: Bool) {
        DispatchQueue.main.async {
            if beep { NSSound.beep() }
            self.onSyncUI?(ve, app, userInitiated)
        }
    }

    static func extractScalar(from event: CGEvent, keyCode: UInt16) -> UInt32? {
        if Int(keyCode) == kVK_Return || Int(keyCode) == kVK_ANSI_KeypadEnter { return 10 }
        if Int(keyCode) == kVK_Tab { return 9 }
        var length = 0
        var chars = [UniChar](repeating: 0, count: 4)
        event.keyboardGetUnicodeString(maxStringLength: 4, actualStringLength: &length, unicodeString: &chars)
        guard (1...2).contains(length) else { return nil }
        let scalars = String(decoding: chars.prefix(length), as: UTF16.self).unicodeScalars
        guard scalars.count == 1, let scalar = scalars.first?.value, MacKeycode.isTypedScalar(scalar) else { return nil }
        return scalar
    }

    private func applyAction(
        _ act: KeyActionResult,
        original: CGEvent,
        triggerKeyCode: UInt16,
        opts: SendOptions,
        cursorLeft: Int,
        proxy: CGEventTapProxy
    ) -> Unmanaged<CGEvent>? {
        guard act.replace else {
            return Unmanaged.passUnretained(original)
        }
        var body = act.text
        var trailingVK: CGKeyCode?
        if (Int(triggerKeyCode) == kVK_Return || Int(triggerKeyCode) == kVK_ANSI_KeypadEnter), body.hasSuffix("\n") {
            body.removeLast()
            trailingVK = CGKeyCode(triggerKeyCode)
        } else if Int(triggerKeyCode) == kVK_Tab, body.hasSuffix("\t") {
            body.removeLast()
            trailingVK = CGKeyCode(triggerKeyCode)
        }
        let paste = opts.useClipboard && body.count > 1
        let textSteps = opts.standardMode && !paste ? body.unicodeScalars.count : 1
        let steps = act.backspaces + textSteps + cursorLeft + 4
        let delayMs = CGEventEmitter.stepDelay(opts.delayMs, steps: steps)

        let tracing = TypingTrace.isEnabled
        let startedAt = tracing ? ProcessInfo.processInfo.systemUptime : 0
        if tracing {
            let text = TypingTrace.quoted(body, tail: 24)
            let trail = trailingVK.map { Self.traceHex($0) } ?? "-"
            let method: String
            if body.isEmpty {
                method = "none"
            } else if paste {
                method = "paste-cmd-v"
            } else {
                method = opts.standardMode ? "unicode-paced" : "unicode"
            }
            let fix = (opts.browserFix1 ? 1 : 0) + (opts.browserFix2 ? 2 : 0)
            TypingTrace.record(
                "out",
                "bs=\(act.backspaces) text=\(text) trail=\(trail) via=\(method) left=\(cursorLeft) delay=\(delayMs) fix=\(fix)"
            )
        }
        var sentBackspaces = 0
        var sentScalars = 0
        var pasted = false
        let unicodeKey = opts.heldKeys.unicodeKey(avoiding: triggerKeyCode)
        var deleteHeld = opts.heldKeys.contains(CGKeyCode(kVK_Delete))

        if act.backspaces > 0 {
            func cancelReplacement() -> Unmanaged<CGEvent>? {
                lock.lock()
                rust.resetAll()
                markBufferInactive("delete-failed", always: true)
                lock.unlock()
                return nil
            }
            func clearSuggestion(_ marker: String) -> Bool {
                let added = emitUnicode(marker, unicodeKey, true, delayMs) { $0.tapPostEvent(proxy) }
                guard added == 1 else { return false }
                let removed = emitBackspaces(1, delayMs, deleteHeld) { $0.tapPostEvent(proxy) }
                deleteHeld = false
                return removed == 1
            }
            if opts.browserFix1 && !clearSuggestion("\u{200B}") { return cancelReplacement() }
            if opts.browserFix2 && !clearSuggestion("\u{202F}") { return cancelReplacement() }
            sentBackspaces = emitBackspaces(act.backspaces, delayMs, deleteHeld) { $0.tapPostEvent(proxy) }
            guard sentBackspaces == act.backspaces else { return cancelReplacement() }
        }
        if !body.isEmpty {
            pasted = paste && emitViaPasteboard(body, delayMs: delayMs, proxy: proxy)
            if !pasted {
                sentScalars = emitUnicode(body, unicodeKey, opts.standardMode, delayMs) { $0.tapPostEvent(proxy) }
            }
        }
        if let trailingVK {
            if pasted { usleep(8000) }
            CGEventEmitter.postVirtualKey(trailingVK, flags: MacKeycode.trailingKeyFlags(original.flags), delayMs: delayMs, proxy: proxy)
        } else if cursorLeft > 0 && pasted {
            usleep(8000)
        }
        if cursorLeft > 0 {
            for _ in 0..<cursorLeft {
                CGEventEmitter.postVirtualKey(CGKeyCode(kVK_LeftArrow), flags: [], delayMs: delayMs, proxy: proxy)
            }
        }
        if tracing {
            let elapsed = ProcessInfo.processInfo.systemUptime - startedAt
            let micros = Int(min(max(elapsed * 1_000_000, 0), 99_999_999))
            let delivered = pasted ? "paste" : "\(sentScalars)/\(body.unicodeScalars.count)"
            TypingTrace.record("send", "bs=\(sentBackspaces)/\(act.backspaces) text=\(delivered) us=\(micros)")
        }
        return nil
    }

    static let clipboardWaitMs = 150
    static let clipboardCacheSeconds = 30

    static func clipboardTextForMacro(
        on queue: DispatchQueue = .main,
        read: @escaping @Sendable () -> String? = { NSPasteboard.general.string(forType: .string) }
    ) -> String {
        MainWork.run(waitMs: clipboardWaitMs, on: queue) { _ in read() } ?? ""
    }

    private func emitViaPasteboard(_ text: String, delayMs: Int, proxy: CGEventTapProxy) -> Bool {
        let injected = MainWork.run(waitMs: Self.clipboardWaitMs) { ticket in
            self.injectClipboardText(text, ticket: ticket)
        }
        guard let injected else { return false }
        if delayMs > 0 {
            usleep(UInt32(min(delayMs, 10)) * 1000)
        }
        CGEventEmitter.postVirtualKey(CGKeyCode(kVK_ANSI_V), flags: .maskCommand, delayMs: 0, proxy: proxy)
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(95 + delayMs)) {
            self.lock.lock()
            let current = self.pasteGeneration == injected
            self.lock.unlock()
            if current { self.restorePendingClipboard(on: .general) }
        }
        return true
    }

    private func injectClipboardText(_ text: String, ticket: MainWorkTicket) -> UInt64? {
        let pb = NSPasteboard.general
        let count = pb.changeCount
        lock.lock()
        let known = PendingClipboard.reusable(pendingClipboard, changeCount: count)
            ?? PendingClipboard.reusable(clipboardCache, changeCount: count)
        lock.unlock()
        let saved = known ?? PasteboardSnapshot.capture(pb)
        guard ticket.claim() else {
            if known == nil { cacheClipboard(saved, changeCount: count) }
            return nil
        }
        pb.clearContents()
        pb.setString(text, forType: .string)
        lock.lock()
        defer { lock.unlock() }
        pasteGeneration &+= 1
        pendingClipboard = PendingClipboard(saved: saved, injectedCount: pb.changeCount)
        return pasteGeneration
    }

    private func restorePendingClipboard(on pb: NSPasteboard) {
        lock.lock()
        let pending = pendingClipboard
        pendingClipboard = nil
        lock.unlock()
        guard let saved = PendingClipboard.reusable(pending, changeCount: pb.changeCount) else { return }
        PasteboardSnapshot.restore(saved, to: pb)
        cacheClipboard(saved, changeCount: pb.changeCount)
    }

    private func cacheClipboard(_ saved: [[(String, Data)]], changeCount: Int) {
        lock.lock()
        clipboardCache = PendingClipboard(saved: saved, injectedCount: changeCount)
        lock.unlock()
        DispatchQueue.main.asyncAfter(deadline: .now() + .seconds(Self.clipboardCacheSeconds)) {
            self.lock.lock()
            if self.clipboardCache?.injectedCount == changeCount { self.clipboardCache = nil }
            self.lock.unlock()
        }
    }

    private func runOnMainSync<T: Sendable>(_ work: @Sendable () -> T) -> T {
        if Thread.isMainThread {
            return work()
        }
        return DispatchQueue.main.sync(execute: work)
    }
}
