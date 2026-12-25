# Design principles: MS Key

## Tray and menu bar

- The icon is a red "V" (#D13438) for Vietnamese and a blue "E" (#0078D4) for English, at the system icon size, centred on the glyph.
- A single click toggles V/E.
- Menu, hotkeys, on-screen display, macro table and converter match across the three systems.

## Settings and feedback

- The settings window has a sidebar with a large V/E key, an accent-insensitive search field and six pages: Gõ phím, Dấu và chính tả, Gõ tắt, Phím tắt, Tương thích and Hệ thống. Order, wording and colours match on the three systems.
- Changes are saved at once; there is no Save button. A failed save shows one row with the reason and "Thử lại".
- A row that has no effect on a system is hidden there.
- Every page and dialog can be rendered to PNG without starting the keyboard hook, tray or input method engine; use that to check UI changes.
- The caret V/E indicator and the switch popup are off by default (README).
- Animations respect the system reduced-motion setting and never delay typing (README).
- Redirected CLI output carries no animation (README).
- The Linux update section has one button and one status line, with no pop-up dialogs; checking on start only updates the status (CHANGELOG).
- No accent stripe on one side of a card, row or selected item.

## Typing behaviour

- Text replacement is sent in one batch that other key presses cannot split (CHANGELOG).
- Keys pass through while the keyboard is shared with another computer, and holding the hotkey does not toggle repeatedly (CHANGELOG).
- Slow clipboard or autostart work runs outside the keyboard hook, and focus lookups run outside the keyboard callback (CHANGELOG).
- On macOS a focus notification does not drop the word being typed; keep the last confirmed input field, and use the engine history instead of re-reading the word after a delimiter.

## Verifying changes

- Run `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings` (README).
- Every platform's tests pass before pushing; CI covers Windows, Linux and the Fcitx5 add-on.
- Swift code builds and tests only on macOS, Linux parts only on Linux.
- `crates/mskey-core/tests/corpus_tests.rs` types every syllable of the dictionary; keep it passing.
- Changes that involve keyboard sharing are checked on a real desktop; simulated input alone has not been enough.
- `scripts/test-macos-live-typing.swift` is the live typing test on macOS (README).

## Performance and footprint

- Keep the app lightweight (README).
- 60 fps and no UI blocking longer than 50 ms; record installer size and memory in release notes and explain growth above 10%.

## README header

- Logo, centred `h1` title and two centred rows of badges, following the repository template.
