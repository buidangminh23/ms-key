use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use mskey_core::{ConfigLock, update::sha256_bytes};
use serde_json::{Value, json};

static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("mskey_cli_audit_{}_{id}", std::process::id()));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, name: &str, body: impl AsRef<[u8]>) -> String {
        let path = self.0.join(name);
        fs::write(&path, body).expect("write test file");
        path.to_string_lossy().into_owned()
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.0)
            .expect("list temp dir")
            .map(|entry| entry.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mskey"))
        .args(args)
        .output()
        .expect("run mskey")
}

fn run_with_stdin(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_mskey"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mskey");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(input)
        .expect("write stdin");
    child.wait_with_output().expect("wait for mskey")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("utf-8 output")
}

fn read_json(path: &str) -> Value {
    serde_json::from_str(&fs::read_to_string(path).expect("read json")).expect("parse json")
}

#[test]
fn macros_import_without_macros_leaves_the_config_alone() {
    let dir = TempDir::new();
    let before = r#"{"macros":[{"shortcut":"hn","expansion":"Hà Nội"}]}"#;
    let config = dir.write("config.json", before);
    let file = dir.write("macros.txt", "hn=Ha Noi\n");
    for extra in [&["--replace"][..], &[]] {
        let mut args = vec!["macros", "import", "--config", &config, "--file", &file];
        args.extend(extra);
        let out = run(&args);
        assert_eq!(out.status.code(), Some(1));
        assert!(text(&out.stderr).contains("no macros found"), "{}", text(&out.stderr));
        assert_eq!(fs::read_to_string(&config).expect("read config"), before);
    }
}

#[test]
fn macros_import_clears_all_macros_only_when_asked() {
    let dir = TempDir::new();
    let before = r#"{"future_key":7,"macros":[{"shortcut":"hn","expansion":"Hà Nội"}]}"#;
    let config = dir.write("config.json", before);
    let empty = dir.write("empty.txt", "\u{FEFF}# no macros\n\n");
    let unreadable = dir.write("unreadable.txt", "hn=Ha Noi\n");
    let import = |file: &str, extra: &[&str]| {
        let mut args = vec!["macros", "import", "--config", &config, "--file", file];
        args.extend(extra);
        run(&args)
    };
    for (file, extra, reason) in [
        (&empty, &["--allow-empty"][..], "--allow-empty can only be used with --replace"),
        (&empty, &["--replace"], "--replace --allow-empty"),
        (&unreadable, &["--replace", "--allow-empty"], "no macros found"),
    ] {
        let out = import(file, extra);
        assert_eq!(out.status.code(), Some(1), "{extra:?}");
        assert!(text(&out.stderr).contains(reason), "{}", text(&out.stderr));
        assert_eq!(fs::read_to_string(&config).expect("read config"), before);
    }

    let cleared = import(&empty, &["--replace", "--allow-empty"]);
    assert!(cleared.status.success(), "{}", text(&cleared.stderr));
    assert!(text(&cleared.stdout).starts_with("Removed all macros from"));
    assert_eq!(read_json(&config), json!({"future_key": 7, "macros": []}));

    let file = dir.write("macros.txt", "sg:Sài Gòn\n");
    let filled = import(&file, &["--replace", "--allow-empty"]);
    assert!(text(&filled.stdout).starts_with("Imported 1 macro(s)"));
    assert_eq!(read_json(&config)["macros"][0]["shortcut"], "sg");
}

#[test]
fn macros_import_keeps_fields_from_newer_versions() {
    let dir = TempDir::new();
    let config = dir.write(
        "config.json",
        r#"{"future_key":7,"modern_tone":false,"macros":[{"shortcut":"hn","expansion":"x","color":"red"},{"shortcut":"vn","expansion":"y"}]}"#,
    );
    let file = dir.write("macros.txt", "HN:Hà Nội\nsg:Sài Gòn\n");
    let out = run(&["macros", "import", "--config", &config, "--file", &file]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        read_json(&config),
        json!({
            "future_key": 7,
            "modern_tone": false,
            "macros": [
                {"shortcut": "hn", "expansion": "Hà Nội", "enabled": true, "color": "red"},
                {"shortcut": "vn", "expansion": "y"},
                {"shortcut": "sg", "expansion": "Sài Gòn", "enabled": true},
            ],
        })
    );
    let out = run(&["macros", "import", "--config", &config, "--file", &file, "--replace"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let replaced = read_json(&config);
    assert_eq!(replaced["future_key"], 7);
    assert_eq!(replaced["macros"].as_array().map(Vec::len), Some(2));
    assert_eq!(replaced["macros"][0]["shortcut"], "HN");
    assert_eq!(dir.names(), ["config.json", "config.json.lock", "macros.txt"]);
}

#[test]
fn macros_import_waits_for_an_app_that_is_saving_the_config() {
    let dir = TempDir::new();
    let config = dir.write("config.json", r#"{"modern_tone":false,"macros":[]}"#);
    let file = dir.write("macros.txt", "sg:Sài Gòn\n");
    let empty = dir.write("empty.txt", "");
    let import_during_save = |saved: &str, args: &[&str]| {
        let saving = ConfigLock::acquire(Path::new(&config));
        assert!(saving.is_held());
        let child = Command::new(env!("CARGO_BIN_EXE_mskey"))
            .args(["macros", "import", "--config", &config, "--file"])
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn mskey");
        thread::sleep(Duration::from_secs(1));
        fs::write(&config, saved).expect("save config");
        drop(saving);
        let out = child.wait_with_output().expect("wait for mskey");
        assert!(out.status.success(), "{}", text(&out.stderr));
        read_json(&config)
    };

    let merged = import_during_save(
        r#"{"modern_tone":true,"macros":[{"shortcut":"hn","expansion":"Hà Nội"}]}"#,
        &[&file],
    );
    assert_eq!(merged["modern_tone"], true);
    assert_eq!(merged["macros"][0]["shortcut"], "hn");
    assert_eq!(merged["macros"][1]["shortcut"], "sg");

    let cleared = import_during_save(
        r#"{"modern_tone":false,"macros":[{"shortcut":"hn","expansion":"Hà Nội"}]}"#,
        &[&empty, "--replace", "--allow-empty"],
    );
    assert_eq!(cleared, json!({"modern_tone": false, "macros": []}));
}

#[test]
fn a_config_with_an_unknown_value_is_read_with_a_warning() {
    let dir = TempDir::new();
    let config = dir.write(
        "config.json",
        r#"{"theme":"Sepia","macros":[{"shortcut":"hn","expansion":"Hà Nội"}]}"#,
    );
    let out = run(&["macros", "export", "--config", &config]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("hn:Hà Nội"), "{}", text(&out.stdout));
    let warning = text(&out.stderr);
    assert!(warning.starts_with("warning: some values in config"), "{warning}");
    assert_eq!(warning.lines().count(), 1);

    let file = dir.write("macros.txt", "sg:Sài Gòn\n");
    let out = run(&["macros", "import", "--config", &config, "--file", &file]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(read_json(&config)["theme"], "Sepia");
    assert_eq!(read_json(&config)["macros"].as_array().map(Vec::len), Some(2));

    for broken in ["{\"theme\":", "[]"] {
        let config = dir.write("broken.json", broken);
        let out = run(&["macros", "export", "--config", &config]);
        assert_eq!(out.status.code(), Some(1), "{broken}");
        assert!(text(&out.stderr).contains("failed to parse config"), "{}", text(&out.stderr));
    }
}

#[test]
fn check_accepts_decomposed_words() {
    let nfd = run_with_stdin(&["convert", "--to", "nfd"], "tiếng việt Đường".as_bytes());
    assert_ne!(text(&nfd.stdout), "tiếng việt Đường");
    let out = run_with_stdin(&["check", "--in", "-", "--json"], &nfd.stdout);
    assert!(out.status.success(), "{}", text(&out.stdout));
    let report: Value = serde_json::from_slice(&out.stdout).expect("parse report");
    let shown = report["results"][0]["word"].as_str().expect("word");
    assert!(text(&nfd.stdout).starts_with(shown));
}

#[test]
fn utf16_files_are_read_and_damaged_utf8_is_refused() {
    let dir = TempDir::new();
    let mut utf16 = vec![0xFF, 0xFE];
    utf16.extend("Tiếng Việt".encode_utf16().flat_map(u16::to_le_bytes));
    let path = dir.write("utf16.txt", &utf16);
    assert_eq!(text(&run(&["detect", "--in", &path]).stdout).trim(), "unicode");
    let out = run(&["convert", "--in", &path]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "Tiếng Việt");

    let mut damaged = "Tiếng Việt ".as_bytes().to_vec();
    damaged.push(0xFF);
    for bytes in [&damaged, &utf16[2..].to_vec()] {
        let path = dir.write("bad.txt", bytes);
        let out = run(&["convert", "--in", &path, "--out", &path]);
        assert_eq!(out.status.code(), Some(1));
        assert!(!out.stderr.is_empty());
        assert_eq!(&fs::read(&path).expect("read input"), bytes);
    }
}

#[test]
fn legacy_smart_punctuation_becomes_unicode_punctuation() {
    let input = b"\x93Ti\xD5ng Vi\xD6t\x94 \x96 xong\x85";
    for from in ["tcvn3", "auto"] {
        let out = run_with_stdin(&["convert", "--from", from], input);
        assert!(out.status.success(), "{}", text(&out.stderr));
        assert_eq!(text(&out.stdout), "“Tiếng Việt” – xong…");
    }
}

#[test]
fn detection_ignores_letters_that_only_exist_in_windows_1252() {
    let input = b"\x8A Ti\xD5ng Vi\xD6t r\xCAt \xAE\xD1p \x9C";
    let out = run_with_stdin(&["detect"], input);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout).trim(), "tcvn3");
}

#[test]
fn an_argument_that_is_not_unicode_is_a_normal_error() {
    #[cfg(windows)]
    let raw = {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&[0x62, 0xD800, 0x6F])
    };
    #[cfg(unix)]
    let raw = {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(b"b\xE1o.txt".to_vec())
    };
    let out = Command::new(env!("CARGO_BIN_EXE_mskey"))
        .args(["convert", "--in"])
        .arg(raw)
        .output()
        .expect("run mskey");
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(stderr.starts_with("error: argument is not valid Unicode"), "{stderr}");
}

fn asset_name(kind: &str) -> String {
    let arm = std::env::consts::ARCH == "aarch64";
    match (std::env::consts::OS, kind) {
        ("windows", _) => {
            let arch = if arm { "arm64" } else { "x64" };
            match kind {
                "cli" => format!("mskey-cli-1.0.0-windows-{arch}.zip"),
                _ => format!("MSKey-1.0.0-windows-{arch}-portable.zip"),
            }
        }
        ("macos", "cli") => "mskey-cli-1.0.0-macos-universal.tar.gz".to_string(),
        ("macos", _) => "MSKey-1.0.0-macos-universal.dmg".to_string(),
        (_, _) => {
            let arch = if arm { "arm64" } else { "amd64" };
            let prefix = if kind == "cli" { "mskey-cli" } else { "MSKey" };
            format!("{prefix}-1.0.0-linux-{arch}.tar.gz")
        }
    }
}

fn write_release(dir: &TempDir, tag: &str, asset: &str, source: &Path, digest: &str) -> [String; 4] {
    let url = format!("file:///{}", source.to_string_lossy().trim_start_matches('/'));
    let manifest = json!({
        "draft": false,
        "tag_name": tag,
        "html_url": "https://example.invalid/release",
        "body": "",
        "assets": [{"name": asset, "browser_download_url": url, "size": 1}],
    });
    [
        "--manifest".to_string(),
        dir.write("release.json", manifest.to_string()),
        "--checksums".to_string(),
        dir.write("SHA256SUMS", format!("{digest}  {asset}\n")),
    ]
}

#[test]
fn a_failed_download_keeps_the_previous_file_and_leaves_nothing_behind() {
    let dir = TempDir::new();
    let asset = asset_name("app");
    let payload = b"new package";
    let source = dir.0.join("source.bin");
    fs::write(&source, payload).expect("write package");
    let target = TempDir::new();
    target.write(&asset, "good copy");
    let target_dir = target.0.to_string_lossy().into_owned();
    let download = |release: [String; 4]| {
        let mut args = vec!["update", "--download", "--to-dir", &target_dir];
        args.extend(release.iter().map(String::as_str));
        run(&args)
    };

    let mismatch = download(write_release(&dir, "v9.9.9", &asset, &source, &"0".repeat(64)));
    assert!(text(&mismatch.stderr).contains("SHA-256 verification failed"));
    let missing = dir.0.join("missing.bin");
    let broken = download(write_release(&dir, "v9.9.9", &asset, &missing, &sha256_bytes(payload)));
    assert_eq!(broken.status.code(), Some(1));
    assert_eq!(target.names(), [asset.as_str()]);
    assert_eq!(fs::read_to_string(target.0.join(&asset)).expect("read copy"), "good copy");

    let done = download(write_release(&dir, "v9.9.9", &asset, &source, &sha256_bytes(payload)));
    assert!(done.status.success(), "{}", text(&done.stderr));
    assert_eq!(target.names(), [asset.as_str()]);
    assert_eq!(fs::read(target.0.join(&asset)).expect("read copy"), payload);
}

fn archive_cli(dir: &TempDir, asset: &str) -> PathBuf {
    let stage = dir.0.join("stage");
    fs::create_dir_all(&stage).expect("create stage dir");
    let name = if cfg!(windows) { "mskey.exe" } else { "mskey" };
    fs::copy(env!("CARGO_BIN_EXE_mskey"), stage.join(name)).expect("copy cli");
    let archive = dir.0.join(asset);
    let tar = std::env::var_os("SystemRoot").filter(|_| cfg!(windows)).map_or_else(
        || PathBuf::from("tar"),
        |root| PathBuf::from(root).join("System32").join("tar.exe"),
    );
    let made = Command::new(tar)
        .arg(if cfg!(windows) { "-acf" } else { "-czf" })
        .arg(&archive)
        .arg("-C")
        .arg(&stage)
        .arg(name)
        .status()
        .expect("run tar");
    assert!(made.success());
    archive
}

fn run_installed(command: &mut Command) -> Output {
    for _ in 0..50 {
        match command.output() {
            Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            result => return result.expect("run installed cli"),
        }
    }
    panic!("installed cli stayed busy");
}

#[test]
fn apply_installs_only_newer_releases_unless_forced() {
    let dir = TempDir::new();
    let asset = asset_name("cli");
    let archive = archive_cli(&dir, &asset);
    let digest = sha256_bytes(&fs::read(&archive).expect("read archive"));

    let install = TempDir::new();
    let exe = install.0.join(if cfg!(windows) { "mskey.exe" } else { "mskey" });
    fs::copy(env!("CARGO_BIN_EXE_mskey"), &exe).expect("copy cli");
    let marker = b"\nold copy";
    let mut old_bytes = fs::read(&exe).expect("read cli");
    old_bytes.extend(marker);
    if cfg!(not(target_os = "macos")) {
        fs::write(&exe, &old_bytes).expect("mark old cli");
    }
    let before = fs::read(&exe).expect("read installed cli");
    let update = |release: &[String; 4], extra: &[&str]| {
        run_installed(Command::new(&exe).arg("update").args(extra).args(release))
    };

    let same = format!("v{}", env!("CARGO_PKG_VERSION"));
    for tag in ["v0.0.1", same.as_str()] {
        let release = write_release(&dir, tag, &asset, &archive, &digest);
        let out = update(&release, &["--apply", "--json"]);
        assert!(out.status.success(), "{}", text(&out.stderr));
        let report: Value = serde_json::from_slice(&out.stdout).expect("parse report");
        assert_eq!(report["status"], "up_to_date");
        assert!(text(&update(&release, &["--apply"]).stdout).contains("already up to date"));
        assert_eq!(fs::read(&exe).expect("read installed cli"), before);
    }

    let mislabelled = write_release(&dir, "v9.9.9", &asset, &archive, &digest);
    let refused = update(&mislabelled, &["--apply"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(text(&refused.stderr).contains("instead of 9.9.9"), "{}", text(&refused.stderr));
    assert_eq!(fs::read(&exe).expect("read installed cli"), before);
    assert_eq!(install.names().len(), 1, "{:?}", install.names());

    let release = write_release(&dir, "v0.0.1", &asset, &archive, &digest);
    assert_eq!(update(&release, &["--force"]).status.code(), Some(1));
    let forced = update(&release, &["--apply", "--force"]);
    assert!(forced.status.success(), "{}", text(&forced.stderr));
    assert!(text(&forced.stdout).contains("Updated CLI to v0.0.1"));
    let expected = fs::read(env!("CARGO_BIN_EXE_mskey")).expect("read built cli");
    assert_eq!(fs::read(&exe).expect("read installed cli"), expected);

    let version = run_installed(Command::new(&exe).arg("--version"));
    assert!(version.status.success());
    assert_eq!(install.names().len(), 1, "{:?}", install.names());
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn apply_leaves_a_packaged_install_to_its_package_manager() {
    let dir = TempDir::new();
    let asset = asset_name("cli");
    let archive = archive_cli(&dir, &asset);
    let digest = sha256_bytes(&fs::read(&archive).expect("read archive"));
    let release = write_release(&dir, "v9.9.9", &asset, &archive, &digest);

    let install = dir.0.join("scoop").join("apps").join("mskey").join("0.2.24").join("cli");
    fs::create_dir_all(&install).expect("create install dir");
    let exe = install.join(if cfg!(windows) { "mskey.exe" } else { "mskey" });
    fs::copy(env!("CARGO_BIN_EXE_mskey"), &exe).expect("copy cli");

    let mut command = Command::new(&exe);
    command.args(["update", "--apply", "--force"]).args(&release);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let stubs = dir.0.join("stubs");
        fs::create_dir_all(&stubs).expect("create stub dir");
        let pacman = stubs.join("pacman");
        let owned = fs::canonicalize(&exe).expect("resolve cli");
        let body = format!(
            "#!/bin/sh\n[ \"$1\" = -Qqo ] && [ \"$3\" = \"{}\" ] && echo mskey\n",
            owned.display()
        );
        fs::write(&pacman, body).expect("write stub");
        fs::set_permissions(&pacman, fs::Permissions::from_mode(0o755)).expect("make executable");
        let path = std::env::var("PATH").expect("PATH");
        command.env("PATH", format!("{}:{path}", stubs.display()));
    }
    let refused = run_installed(&mut command);
    let advice = if cfg!(windows) { "scoop update mskey" } else { "makepkg -si" };
    assert_eq!(refused.status.code(), Some(1));
    assert!(text(&refused.stderr).contains(advice), "{}", text(&refused.stderr));
    assert_eq!(fs::read_dir(&install).expect("list install dir").count(), 1);
}
