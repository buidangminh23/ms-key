import AppKit
import Carbon
import SwiftUI

final class TypingPreviewTextView: NSTextView {
    static let height: CGFloat = 56
    static let fontSize: CGFloat = 22
    static let placeholder = "Gõ thử tại đây"

    let engine = RustEngine()
    var appliedConfig: MSKeyConfig?
    var onFocusChange: ((Bool) -> Void)?
    private(set) var hasTypingFocus = false
    private var windowObservers: [NSObjectProtocol] = []

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        super.viewWillMove(toWindow: newWindow)
        windowObservers.forEach(NotificationCenter.default.removeObserver)
        windowObservers = []
        guard let newWindow else {
            setTypingFocus(false)
            return
        }
        for name in [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification] {
            windowObservers.append(NotificationCenter.default.addObserver(
                forName: name, object: newWindow, queue: .main
            ) { [weak self] note in
                let isKey = note.name == NSWindow.didBecomeKeyNotification
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.setTypingFocus(isKey && self.window?.firstResponder === self)
                }
            })
        }
    }

    private func setTypingFocus(_ focused: Bool) {
        guard focused != hasTypingFocus else { return }
        hasTypingFocus = focused
        if !focused { engine.resetWord() }
        onFocusChange?(focused)
    }

    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted {
            setTypingFocus(true)
            needsDisplay = true
        }
        return accepted
    }

    override func resignFirstResponder() -> Bool {
        let accepted = super.resignFirstResponder()
        if accepted {
            setTypingFocus(false)
            needsDisplay = true
        }
        return accepted
    }

    override func didChangeText() {
        super.didChangeText()
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard string.isEmpty, let font else { return }
        let origin = NSPoint(x: textContainerInset.width, y: textContainerInset.height)
        Self.placeholder.draw(at: origin, withAttributes: [
            .font: font, .foregroundColor: NSColor(Palette.secondText),
        ])
    }

    override func mouseDown(with event: NSEvent) {
        engine.resetWord()
        super.mouseDown(with: event)
    }

    override func insertNewline(_ sender: Any?) {}
    override func insertTab(_ sender: Any?) { window?.selectNextKeyView(self) }
    override func insertBacktab(_ sender: Any?) { window?.selectPreviousKeyView(self) }

    override func keyDown(with event: NSEvent) {
        let modifiers = event.modifierFlags.intersection([.command, .control, .option])
        let keyCode = event.keyCode
        guard modifiers.isEmpty, !(Int(keyCode) == kVK_Tab && event.modifierFlags.contains(.shift)) else {
            engine.resetWord()
            super.keyDown(with: event)
            return
        }
        if Int(keyCode) == kVK_Escape {
            apply(engine.processEscape()) { super.keyDown(with: event) }
            return
        }
        if Int(keyCode) == kVK_Delete {
            apply(engine.processBackspace()) { super.keyDown(with: event) }
            return
        }
        guard !MacKeycode.isNavigationKey(keyCode), let scalar = Self.scalar(of: event) else {
            engine.resetWord()
            super.keyDown(with: event)
            return
        }
        if engine.needsClipboard(for: scalar) {
            engine.setClipboardText(NSPasteboard.general.string(forType: .string) ?? "")
        }
        let action = engine.processKey(scalar: scalar)
        let cursorLeft = action.replace ? engine.takePendingCursorLeft() : 0
        apply(action) { super.keyDown(with: event) }
        for _ in 0..<cursorLeft { moveLeft(nil) }
    }

    static func scalar(of event: NSEvent) -> UInt32? {
        switch Int(event.keyCode) {
        case kVK_Return, kVK_ANSI_KeypadEnter: return 10
        case kVK_Tab: return 9
        default:
            guard let scalar = event.characters?.unicodeScalars.first?.value,
                  MacKeycode.isTypedScalar(scalar) else { return nil }
            return scalar
        }
    }

    func apply(_ action: KeyActionResult, fallback: () -> Void) {
        let content = string
        guard action.replace, let selection = Range(selectedRange(), in: content) else {
            fallback()
            return
        }
        let scalars = content[..<selection.lowerBound].unicodeScalars
        let start = scalars.index(scalars.endIndex, offsetBy: -action.backspaces, limitedBy: scalars.startIndex)
            ?? scalars.startIndex
        let range = NSRange(start..<selection.upperBound, in: content)
        let replacement = action.text.replacingOccurrences(of: "\n", with: " ")
        if shouldChangeText(in: range, replacementString: replacement) {
            replaceCharacters(in: range, with: replacement)
            didChangeText()
        }
    }
}

struct TypingPreviewField: NSViewRepresentable {
    let config: MSKeyConfig
    let accent: Color
    let onFocusChange: (Bool) -> Void

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.drawsBackground = false
        scroll.borderType = .noBorder
        let view = TypingPreviewTextView(frame: NSRect(x: 0, y: 0, width: 420, height: TypingPreviewTextView.height))
        let font = NSFont.systemFont(ofSize: TypingPreviewTextView.fontSize)
        let lineHeight = NSLayoutManager().defaultLineHeight(for: font)
        view.isRichText = false
        view.drawsBackground = false
        view.font = font
        view.textColor = NSColor(Palette.text)
        view.textContainerInset = NSSize(width: 16, height: ((TypingPreviewTextView.height - lineHeight) / 2).rounded(.down))
        view.textContainer?.lineFragmentPadding = 0
        view.textContainer?.widthTracksTextView = false
        view.textContainer?.containerSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: lineHeight * 2)
        view.isHorizontallyResizable = true
        view.isVerticallyResizable = false
        view.minSize = NSSize(width: 0, height: TypingPreviewTextView.height)
        view.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: TypingPreviewTextView.height)
        view.autoresizingMask = [.width]
        view.isAutomaticQuoteSubstitutionEnabled = false
        view.isAutomaticDashSubstitutionEnabled = false
        view.isAutomaticTextReplacementEnabled = false
        view.isAutomaticSpellingCorrectionEnabled = false
        view.isContinuousSpellCheckingEnabled = false
        view.setAccessibilityLabel("Gõ thử")
        view.setAccessibilityPlaceholderValue(TypingPreviewTextView.placeholder)
        scroll.documentView = view
        update(view)
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? TypingPreviewTextView else { return }
        update(view)
    }

    private func update(_ view: TypingPreviewTextView) {
        view.onFocusChange = onFocusChange
        view.insertionPointColor = NSColor(accent)
        guard view.appliedConfig != config else { return }
        view.engine.setConfig(config)
        view.engine.resetWord()
        view.appliedConfig = config
    }

    static func dismantleNSView(_ scroll: NSScrollView, coordinator: ()) {
        (scroll.documentView as? TypingPreviewTextView)?.onFocusChange?(false)
    }
}
