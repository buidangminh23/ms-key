# Product principles: MS Key

Read this before working in this repository. Details are in `README.md` and `CHANGELOG.md`.

## Who it is for and the job it does

- A lightweight open-source Vietnamese input method for Windows, Linux and macOS (README).
- It follows the typing habits of EVKey, OpenKey, Gõ Nhanh and IBus Bamboo (README).

## Main flows

- Type Vietnamese with Telex, VNI, VIQR, Simple Telex or a custom method, in the supported output encodings (README).
- Switch between Vietnamese and English with a hotkey (Ctrl+Shift by default) or a single click on the tray or menu bar icon.
- Manage macros, convert text between encodings, manage profiles and sync, and import EVKey settings (README).
- Use the `mskey` command line for conversion, detection, checks, macro import and export, and updates (README).
- Update from inside the app or with the CLI (README).

## Product invariants

- One Rust engine in `crates/mskey-core`, free of OS dependencies, serves every platform (README).
- A feature or UI change on one operating system is made on all three in the same release. Where a platform cannot do it, record that in `CHANGELOG.md`.
- The V/E mode changes only when the user switches it. Per-app memory and per-app rules were removed; do not add any per-app V/E mechanism without the owner asking. Changing window only resets the typing buffer.
- Password fields are bypassed (README).
- The typing trace is off by default, stays in memory until the user saves it and is never sent anywhere (README).
- Uninstalling keeps the user's settings (README).
- Updating and saving must not lose user data: only local changes are written to the sync file, a non-MS Key file is left untouched, and an unreadable value is preserved in a backup (CHANGELOG).
- Restoring defaults and importing from EVKey keep macros, dictionary and profiles (CHANGELOG).

## Deliberately not done

- The Windows installer is not code signed, so SmartScreen can warn (README).
- The macOS build is ad-hoc signed and not notarized (README).
- Homebrew and the public WinGet catalogue are not published (README).
- MS Key does not switch language per application.

## Release rules

- Release after every fix or feature, including fixes for a single platform: bump the version and check that the GitHub release marked Latest has installers for Windows, macOS and Linux.
- A `v*` tag runs `release.yml`; the tag matches the version in `Cargo.toml`, and the release has `SHA256SUMS` and the matching changelog section. Update the manifests under `packaging/` afterwards (README).
- On macOS the `curl` installer is the primary install path.
- New UI is screenshotted and approved before release.
