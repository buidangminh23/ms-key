# Security principles: MS Key

An input method sees every key the user types. Treat typed text as sensitive.

## Data handled

- Keystrokes are processed on the computer; the optional typing trace is off by default, is kept in memory until saved and is never sent anywhere (README).
- Recognised password fields are bypassed and recorded in a trace only as `key=hidden`; on Windows they are detected through UI Automation (README). On macOS, Secure Input bypasses composition (CHANGELOG).
- Turning the trace off erases what was kept (CHANGELOG).
- Settings live in `%APPDATA%\MSKey\config.json` or `~/.config/mskey/config.json` and survive uninstall (README).
- Settings are written to a temporary file and renamed, so a crash cannot leave an empty file (CHANGELOG).

## Permissions

- The Windows installer is per user and needs no administrator rights (README).
- "Run as administrator" is an option; after an update the app restarts with the same rights, and a failure is written to the update log (CHANGELOG).
- macOS needs Accessibility permission. A per-machine local signing certificate, kept out of any keychain search list, lets the permission survive updates (README, CHANGELOG). An agent must not change the permission itself.

## Update and download integrity

- Installers and updaters verify SHA-256 against `SHA256SUMS`; on Windows the check is repeated right before running the package and before copying the executable (README, CHANGELOG).
- The Linux updater accepts only a newer `x.y.z` version from this repository's GitHub releases, checks `SHA256SUMS` and the package name and version, and follows HTTPS only (`linux/update/mskey-update`, CHANGELOG).
- The polkit policy lets the active local user update without a password; remote or inactive sessions need an administrator password (CHANGELOG, `linux/update/org.mskey.update.policy`).
- `mskey update --apply` uses a new private temporary folder, rejects `--to-dir` and installs only the binary at the top of the archive (CHANGELOG).
- A failed update restores or keeps the previous version (CHANGELOG).
- The macOS installer checks checksums and the app signature (README).

## Release

- Releases are built by `release.yml` from a version tag and carry `SHA256SUMS` (README).
- npm publishing uses trusted publishing, without a stored token.
- The Windows installer is not code signed and the macOS app is not notarized; say so in install instructions.

## What an agent must never do

- Add any network sending of typed text or traces (README states the trace is never sent).
- Kill the running app by name or force it; update through the app's own update check.
- During install tests, stop only the process the agent started.
- Change system security settings such as Accessibility on the user's behalf.
