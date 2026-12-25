<p align="center">
  <img src="assets/branding/mskey-readme.png" width="280" height="193" alt="MS Key logo" />
</p>

<h1 align="center">MS Key</h1>

<p align="center">
  <a href="https://www.npmjs.com/package/@minhspark/ms-key"><img src="https://img.shields.io/npm/v/@minhspark/ms-key?logo=npm&amp;color=CB3837" height="20" alt="npm" /></a>
  <a href="https://www.npmjs.com/package/@minhspark/ms-key"><img src="https://raw.githubusercontent.com/buidangminh23/ms-key/badges/npm-downloads.svg" height="20" alt="npm downloads" /></a>
  <a href="https://www.npmcharts.com/compare/%40minhspark%2Fms-key?minimal=true"><img src="https://raw.githubusercontent.com/buidangminh23/ms-key/badges/npm-downloads-month.svg" height="20" alt="npm downloads / 30d" /></a>
  <br />
  <a href="https://github.com/buidangminh23/ms-key/network/dependents"><img src="https://img.shields.io/librariesio/dependent-repos/npm/@minhspark/ms-key?label=Used%20by&amp;logo=github&amp;color=0969da" height="20" alt="Used by repositories (Libraries.io)" /></a>
  <a href="https://github.com/buidangminh23/ms-key/actions/workflows/ci.yml"><img src="https://github.com/buidangminh23/ms-key/actions/workflows/ci.yml/badge.svg" height="20" alt="CI" /></a>
  <a href="https://github.com/buidangminh23/ms-key/releases/latest"><img src="https://img.shields.io/github/v/release/buidangminh23/ms-key" height="20" alt="release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/npm/l/@minhspark/ms-key" height="20" alt="license" /></a>
</p>

MS Key is a lightweight, open-source Vietnamese input method for **Windows, Linux and macOS**. One Rust engine does the typing on all three systems, so Telex, VNI and the rest behave the same everywhere. It follows the habits of EVKey, OpenKey, Gõ Nhanh and IBus Bamboo.

## Install

Download the files from the [latest release](https://github.com/buidangminh23/ms-key/releases/latest). Every file is listed with its checksum in `SHA256SUMS`.

With Node.js 18 or newer you can also let npm pick the right file for your system, verify it and run it (Windows on ARM64 has no installer: use the portable zip below):

```bash
npx @minhspark/ms-key
```

Add `--download <folder>` to only download and verify the installer.

The installer shows live download progress in interactive terminals and verifies the download before running it. Set `MSKEY_REDUCE_MOTION=1` to use plain progress messages. Redirected output stays free of animation and terminal controls.

### Windows 10/11

Run `MSKey-Setup-<version>-windows-x64.exe`. It installs for your user only and needs no administrator rights. MS Key then sits in the tray as **V** (Vietnamese) or **E** (English).

Windows SmartScreen may warn because the installer is not code-signed: choose **More info > Run anyway**. You can also unzip `MSKey-<version>-windows-x64-portable.zip` (or `MSKey-<version>-windows-arm64-portable.zip` on Windows ARM64) and run `MSKey.exe` without installing. Standalone CLI archives (`mskey-cli-<version>-windows-x64.zip` and `mskey-cli-<version>-windows-arm64.zip`) provide `mskey.exe`.

Package managers (manifests in `packaging/`, run from a clone of this repository):

- **WinGet**: MS Key is not in the public WinGet catalogue yet. To install from the local manifest, run `winget settings --enable LocalManifestFiles` once in an administrator terminal, then `winget install --manifest packaging\winget`.
- **Scoop**: `scoop install packaging/scoop/mskey.json` (installs the portable app with an **MS Key** Start menu shortcut, and the `mskey` CLI command). To upgrade, refresh the clone with `git pull`, then run `scoop update mskey`.

To remove the installer version, use **Settings > Apps > Installed apps > MS Key > Uninstall**. Your settings in `%APPDATA%\MSKey` are kept.

### Ubuntu / Debian / Arch Linux

```bash
sudo apt install ./mskey_<version>_amd64.deb
ibus restart
```

For ARM64 Debian/Ubuntu systems, use `mskey_<version>_arm64.deb`. Then add **MS Key (Tiếng Việt)** in **Settings > Keyboard > Input Sources** (or `ibus-setup`). Remove it with `sudo apt remove mskey`.

The `.deb` and `.tar.gz` packages also carry the Fcitx5 addon. The `.deb` only suggests `fcitx5` and does not install it, so on an IBus-only system the addon stays unused. To type with Fcitx5, run `sudo apt install fcitx5`, restart Fcitx5 and add **MS Key (Tiếng Việt)** in its configuration tool. The tarball installer adds the addon only when `fcitx5` is already installed. See [Platform limits](#platform-limits) for what works differently under Fcitx5.

On other distributions with GTK 3 and IBus, extract `MSKey-<version>-linux-amd64.tar.gz` (or `MSKey-<version>-linux-arm64.tar.gz`) and run `./install.sh` (`./uninstall.sh` to remove). Prebuilt binaries require glibc 2.35 or newer.

- **Arch Linux (AUR)**: build from `packaging/aur/PKGBUILD` (`makepkg -si`), which packages `mskey-linux`, the `mskey` CLI, and optionally compiles the Fcitx5 addon when `fcitx5` headers are installed. To upgrade, refresh the clone and run `makepkg -si` again.
- **CLI tarball**: use `mskey-cli-<version>-linux-amd64.tar.gz` (`arm64` also available).

### macOS 13+ (Apple Silicon and Intel)

Install from Terminal:

```bash
curl -fsSL https://github.com/buidangminh23/ms-key/releases/latest/download/install-macos.sh | bash
```

The installer downloads the zip, checks it against `SHA256SUMS`, verifies the app signature, installs `MSKey.app` into `/Applications` (or `~/Applications`) and opens it. Use this method: MS Key is ad-hoc signed and not notarized, so macOS blocks copies that a browser downloaded.

The script installs the latest release by default. To install a specific release, add `-s -- --version <x.y.z>` after `bash`, or put `MSKEY_VERSION=<x.y.z>` right before `bash` (after the pipe).

Homebrew is not supported yet: the cask and formula in `packaging/homebrew/` are not published to a tap, and Homebrew refuses to install from a file path.

Or download `MSKey-<version>-macos-universal.dmg` from the latest release and open **Install MS Key.app** inside it (or drag **MSKey.app** into **Applications**). A browser marks DMG downloads as downloaded from the internet, so macOS refuses to open unnotarized apps from it until you clear the quarantine attribute once:

```bash
xattr -dr com.apple.quarantine /Applications/MSKey.app
```

On first launch, allow MS Key in **System Settings > Privacy & Security > Accessibility**. The installer and the in-app updater sign MS Key with a certificate created once on your Mac (kept in `~/Library/Application Support/MSKey/signing`), so the permission stays across updates. If you installed by dragging the app out of the DMG, remove the old MS Key entry after an update and allow it again.

## Quick start

- Press **Ctrl + Shift** to switch between Vietnamese (**V**) and English (**E**). Alt + Z, Ctrl + Space, Shift + Shift or your own shortcut can be chosen instead.
- Open the settings panel from the tray icon (Windows), the IBus menu or app launcher (Linux), or the menu bar icon (macOS).
- The MS logo appears across app icons, settings and installers. Opening settings briefly animates the logo without delaying typing; system reduced-motion settings are respected.

| You type (Telex) | You get | You type (VNI) | You get |
|---|---|---|---|
| `tieesng vieejt` | tiếng việt | `tie61ng vie65t` | tiếng việt |
| `nguwowfi` | người | `ngu7o72i` | người |
| `dduowcj` | được | `d9uo75c` | được |
| `hoaf` | hoà | `hoa2` | hoà |
| `windows` | windows | | |

In Vietnamese mode, a tone can come before the vowel in a word starting with `qu`, so both `qufa` and `quaf` produce “quà”. Some English spellings are also valid Telex input, such as `visa` → “vía” and `taxi` → “tãi”. Press **Esc** before the next space or punctuation mark to keep the literal spelling, or switch to **E** to type English.

## Features

**Typing**

- Telex, VNI, VIQR, Simple Telex and a fully custom keymap.
- Modern (`hoà`, `thuý`) or classic (`hòa`, `thúy`) tone placement, and free tone placement anywhere in the word.
- Spelling check, so invalid Vietnamese syllables are left alone.
- **Smart Code Bypass** (`smart_code_bypass`): automatically keeps camelCase, `snake_case`/`__init__`, alphanumeric identifiers (`sha256`), URLs, email addresses, and file paths unaccented, plus personal dictionary restore support.
- **Hold-to-English & CapsLock Quick Switch**: hold `RightShift`, `LeftShift`, `RightAlt`, `RightCtrl`, or `CapsLock` (`hold_english_key`) to temporarily type English, or enable single-tap CapsLock mode switching (`quick_capslock_switch`).
- **Undo Last Word** (`Ctrl+Shift+Z` by default, alongside `Esc` before delimiters): restores raw keystrokes on the previous committed word.
- **Surrounding-text Re-edit** (`reedit_surrounding_word`): continues editing marks and tones when returning to an existing word before the cursor.
- **Caret HUD** (`show_caret_osd`): compact **V**/**E** overlay near the caret on mode switches. Off by default, like the mode-switch popup (`show_switch_osd`); turn them on in settings.
- Quick typing: `w` → `ư`, `[` → `ơ`, `]` → `ư`, `cc` → `ch`, `nn` → `ng`, `f` → `ph` at the start of a word, and more.
- Optional capitalisation at the start of a sentence.

**Output**

- Unicode (NFC), Unicode composite (NFD), TCVN3 (ABC) and VNI Windows.
- **Selection Converter** (`Ctrl+Shift+F7` by default) to convert highlighted text in-place, plus **Clipboard Converter** (`Ctrl+Shift+F6` by default) for charset conversion, case transforms, and diacritic removal.

**Dynamic Macros**

- Short triggers that expand into longer text (`vn` → `Việt Nam`), configurable to require `Tab` only (`macro_trigger_tab_only`) or trigger on delimiters/punctuation, optionally even while Vietnamese input is off.
- Dynamic tokens: `{cursor}` (`$|`) cursor placement after expansion, `{clipboard}` clipboard insertion, and formatted dates `{date:FORMAT}` alongside `{date}`, `{time}`, `{datetime}`, `{year}`, `{month}`, `{day}`, and `{weekday}`.

**Compatibility & Privacy**

- **UIA Password detection (Windows)**: queries Windows UI Automation (`IUIAutomation` `IsPassword`) asynchronously so password boxes stay bypassed automatically.
- Fixes for browser address bar suggestions and terminals.
- **Typing trace (off by default)**: to report lost or doubled letters, turn on **Chẩn đoán lỗi gõ → Ghi vết gõ** in the tray or menu bar menu (Linux: `mskey-linux --trace on`), then choose **Lưu vết gõ vừa rồi…** (Linux: `mskey-linux --trace save`) right after it happens. The recent key events stay in memory until you save; the file is written to the `traces` folder next to `config.json` and is never sent anywhere. Recognised password fields are recorded as `key=hidden`.

**Settings, Profiles & Sync**

- **Configuration Profiles & Sync**: switch between built-in presets (`Mặc định`, `Lập trình`, `Soạn thảo`) or custom profiles, and sync changes to a shared config path via `sync_config_path`. On Windows and Linux the **V**/**E** state, start with the system and run as administrator stay on each computer.
- Import an existing EVKey `setting.tree`.
- Light, dark or system theme; start with the system.
- Settings are stored as JSON: `%APPDATA%\MSKey\config.json` on Windows and `~/.config/mskey/config.json` on Linux and macOS.

## Command-line interface (`mskey`)

`crates/mskey-cli` provides the standalone `mskey` CLI tool backed by `mskey-core`:

```bash
mskey convert [--from auto|unicode|tcvn3|vni|nfd|viqr] [--to unicode|tcvn3|vni|nfd|viqr] [--case none|upper|lower|sentence|title|strip|modern-tone|classic-tone] [--in <PATH>] [--out <PATH>]
mskey detect [--in <PATH>] [--json]
mskey check <WORD>... [--in <PATH>] [--allow-fjwz] [--json]
mskey import-evkey <TREE_PATH> [--out <PATH>]
mskey macros export --config <PATH> [--out <PATH>]
mskey macros import --config <PATH> [--file <PATH>] [--replace [--allow-empty]]
mskey update [--check] [--target app|cli] [--json]
mskey update --download [--target app|cli] [--to-dir <PATH>] [--json]
mskey update --apply [--force] [--json]
mskey help [COMMAND]
mskey --version
```

On Windows and macOS, quit MS Key before `macros import` writes to its own `config.json`, then start it again: a running app does not pick up the imported macros.

`macros import` merges by shortcut; `--replace` drops the existing macros first. An input without macros is an error and leaves the config unchanged. To remove every macro on purpose, import an empty file with `--replace --allow-empty`; a file that has text but no valid `shortcut:expansion` line is still refused.

`mskey update` alone only checks for a new release. `--download` saves the package for this computer (the app unless `--target cli` is given) and verifies its SHA-256. `--apply` updates the CLI itself, not the app: for the app, use `--download` and run the installer. `--apply` does nothing when the release is not newer, and refuses a binary that reports another version than the release; `--force` skips both checks but never the SHA-256 check. A CLI that Homebrew, Scoop, pacman, dpkg or RPM installed is never replaced, even with `--force`: the command stops and says how to upgrade it instead.

## How it works on each system

| | Windows | Linux | macOS |
|---|---|---|---|
| Key capture | `WH_KEYBOARD_LL` keyboard hook | IBus engine over D-Bus (preedit or direct mode, X11 and Wayland) | `CGEventTap` |
| Settings UI | Native Win32 | GTK 3 | SwiftUI + AppKit menu bar app |
| Code | `crates/mskey-win` | `crates/mskey-linux` | `macos/MSKeyMac` via `crates/mskey-ffi` |

All three call the same engine in `crates/mskey-core`, which has no OS dependencies.

### Platform limits

- **Windows**: password fields are recognised through UI Automation, so an app that does not expose them is treated as a normal text field. Without administrator rights, MS Key cannot type into a window that runs as administrator.
- **Linux (IBus)**: editing a word that is already in the document needs an app that supports surrounding text. The Selection Converter detects the encoding and always converts to Unicode, without the menu of conversions that Windows shows. It and the clipboard send option paste with `wtype` on Wayland or `xdotool` on X11. On Wayland, using `CapsLock` as the hold-to-English or quick switch key leaves Caps Lock itself on, because only X11 lets MS Key turn it off again.
- **Linux (Fcitx5)**: the settings window is the same `mskey-linux --setup`, but these options have no effect: clipboard send, send delay, `Shift+Insert` paste, both browser suggestion fixes and the typing trace. The Selection Converter also converts to Unicode only; it needs an app that reports its selection, otherwise it opens the converter window. The mode-switch popup and Caret HUD use the Fcitx5 input method popup. With **disable on non-US layout** on (the default), MS Key does not compose while the Fcitx5 group uses another layout than US.
- **macOS**: Accessibility permission is required, and typing is not processed while macOS secure input is on (for example in password fields).

## Build from source

You need Rust 1.90 or newer.

**Windows**

```powershell
cargo test --workspace
cargo build --release -p mskey-win -p mskey-cli
```

The GUI app is `target\release\mskey-win.exe` (run with `--show` to open settings immediately) and the CLI is `target\release\mskey.exe`. For Windows ARM64 cross-builds, add `--target aarch64-pc-windows-msvc`.

**Linux** (GTK 3, IBus, and optional Fcitx5 C++ addon)

```bash
sudo apt install libgtk-3-dev pkg-config ibus
cargo test -p mskey-core -p mskey-ffi -p mskey-cli -p mskey-linux
cargo build --release -p mskey-cli
bash scripts/install-linux.sh
```

`install-linux.sh` builds and installs `mskey-linux` into `/usr/local`. Run `ibus restart` afterwards.

To build the optional Fcitx5 C++ addon (`libmskey_ffi` + CMake):

```bash
sudo apt install cmake fcitx5 libfcitx5core-dev
cargo build --release -p mskey-ffi
cmake -B build-fcitx5 -S linux/fcitx5 \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_INSTALL_PREFIX=/usr \
  -DMSKEY_FFI_LIB_DIR="$PWD/target/release" \
  -DMSKEY_FFI_INCLUDE_DIR="$PWD/crates/mskey-ffi/include"
cmake --build build-fcitx5
sudo cmake --install build-fcitx5
```

**macOS** (Xcode or the Swift 6 toolchain)

```bash
cargo test -p mskey-core -p mskey-ffi -p mskey-cli
bash scripts/build-macos.sh
open dist/MSKey.app
```

To exercise the installed macOS event tap, select the ABC layout and run `swift scripts/test-macos-live-typing.swift` with MS Key set to its default Telex/Unicode profile and Vietnamese enabled. For English pass-through, switch MS Key to English and run `swift scripts/test-macos-live-typing.swift --english`. Use a terminal with Accessibility permission and leave the test window focused. Each run first checks the raw US keyboard mapping in its own native editor, including Shift presses and releases. It then sends the test keys through the system event tap at 9 ms intervals with separate and overlapping presses while its editor stalls three times. Letter events carry their original ASCII characters so queued Shift transitions preserve the intended case. The Telex corpus includes all 29 Vietnamese letters in both cases, all vowel and tone combinations, repeated letters and mixed sentences. Both modes cover the ASCII alphabet, digits and punctuation. The test compares the complete text, prints aggregate counts and returns a nonzero status on failure.

## Packaging and releases

Brand assets live in `assets/branding`. `mskey-logo.png` preserves the supplied full logo; `mskey-mark.png` is the transparent symbol used at small sizes. To regenerate ICO, ICNS, PNG sizes and installer bitmaps, install Pillow and run `python scripts/prepare-branding.py`.

| Script / Manifests | Output / Target |
|---|---|
| `scripts/package-windows.ps1` | NSIS installer and portable zip (needs NSIS) |
| `scripts/package-linux.sh` | `.deb` and `.tar.gz` (`amd64` and `arm64`) |
| `scripts/package-macos.sh` | Universal ad-hoc signed `MSKey.app`, animated `Install MS Key.app` DMG, zip, and `install-macos.sh` |
| `packaging/winget/` | WinGet multi-file manifests (`BuiDangMinh.MSKey`) |
| `packaging/scoop/mskey.json` | Scoop manifest (`x64`/`arm64` portable app + `mskey.exe` CLI shim) |
| `packaging/homebrew/` | Homebrew Cask (`Casks/mskey.rb`) and CLI Formula (`Formula/mskey-cli.rb`) |
| `packaging/aur/` | Arch Linux `PKGBUILD` and `.SRCINFO` (`mskey-linux`, `mskey`, optional Fcitx5 addon) |

Pushing a tag such as `v0.1.3` runs `.github/workflows/release.yml`. It builds desktop packages and `mskey-cli` archives across Windows (`x64` and cross-compiled `arm64`), Linux (`amd64` and `arm64`), and macOS (universal), runs smoke checks, and publishes the release with `SHA256SUMS` and the matching section of [CHANGELOG.md](CHANGELOG.md). The tag must match the version in `Cargo.toml`. After publishing, update the version and checksums of every manifest under `packaging/` in a follow-up commit. For the AUR files, run `node scripts/update-aur-checksums.mjs v<version>`: it downloads the archive of the released tag, which exists only once the tag does, and writes the version, source and `sha256sums` into `PKGBUILD` and `.SRCINFO`. Add `--archive <file>` to use a copy you already have.

The DMG installer animates the MS Key logo while copying, reports bytes copied, verifies the app signature and restores the previous app if the final replacement fails. It supports cancellation and Reduce Motion. Finder drag-to-Applications remains available. The Terminal installer adds live download progress and activity indicators during unpacking, signature verification and copying.

## Repository layout

```text
crates/
  mskey-core/     Typing engine, charset converter, dictionaries, EVKey importer
  mskey-ffi/      C ABI used by macOS and Fcitx5 (mskey_core.h)
  mskey-win/      Windows hook, UIA password detection, tray icon, settings UI
  mskey-linux/    IBus engine and GTK settings UI
  mskey-cli/      Standalone mskey command-line interface
macos/
  MSKeyMac/       Swift menu bar app
  MSKeyInstaller/ SwiftUI DMG installer app
linux/fcitx5/     Optional Fcitx5 C++ addon
packaging/        WinGet, Scoop, Homebrew, and AUR distribution manifests
data/             IBus component and desktop entry
scripts/          Build, install and packaging scripts
```

## Contributing

Bug reports and pull requests are welcome in [Issues](https://github.com/buidangminh23/ms-key/issues). Please run `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings` before opening a pull request.

## License

MS Key is released under the [MIT License](LICENSE).

The Vietnamese and English word lists in `crates/mskey-core/data` come from [Gõ Nhanh](https://github.com/khaphanspace/gonhanh.org) under the BSD 3-Clause License; see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
