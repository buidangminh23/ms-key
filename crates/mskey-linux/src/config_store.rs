use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use mskey_core::{Config, ConfigLock};

pub fn config_dir() -> PathBuf {
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("mskey");
        }
    let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".config").join("mskey")
}

pub fn config_file_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn resolve_sync_config_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
        return Some(PathBuf::from(home).join(rest));
    }
    if trimmed == "~" {
        let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
        return Some(PathBuf::from(home));
    }
    Some(PathBuf::from(trimmed))
}

fn set_aside_path(path: &Path) -> PathBuf {
    PathBuf::from(format!(
        "{}.unreadable-{}.bak",
        path.to_string_lossy(),
        file_mtime_nanos(path) / 1_000_000_000
    ))
}

fn read_config_or_set_aside(path: &Path) -> io::Result<Option<Config>> {
    let Some(bytes) = read_unless_missing(path)? else {
        return Ok(None);
    };
    let loaded = Config::load_json(&String::from_utf8_lossy(&bytes));
    if !bytes.is_empty() && !matches!(loaded, Some((_, false))) {
        let _ = fs::write(set_aside_path(path), &bytes);
    }
    Ok(loaded.map(|(config, _)| config))
}

pub fn adopt_sync_file(current: &Config, path: &str) -> Result<Config, String> {
    let mut next = current.clone();
    if let Some(file) = resolve_sync_config_path(path) {
        match fs::read(&file) {
            Ok(bytes) => {
                let raw = String::from_utf8_lossy(&bytes);
                if !raw.trim().is_empty() {
                    let (shared, _) = Config::load_json(&raw)
                        .ok_or_else(|| "Tệp này không phải cấu hình MS Key.".to_string())?;
                    next = shared;
                    next.keep_user_data_from(current);
                    next.keep_machine_settings_from(current);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.to_string()),
        }
    }
    next.sync_config_path = path.trim().to_string();
    Ok(next)
}

pub fn file_mtime_nanos(path: &Path) -> u128 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

pub const NEVER_READ: u128 = 0;

pub fn load_config_at(primary: &Path) -> Config {
    load_config_and_mtime_at(primary).0
}

pub fn load_config_and_mtime_at(primary: &Path) -> (Config, u128) {
    match read_config_or_set_aside(primary) {
        Ok(local) => {
            let config = load_with_sync(primary, local);
            let mtime = effective_mtime_at(primary, &config);
            (config, mtime)
        }
        Err(err) => {
            report_unreadable(primary, &err);
            (Config::default(), NEVER_READ)
        }
    }
}

pub fn load_config_and_mtime() -> (Config, u128) {
    load_config_and_mtime_at(&config_file_path())
}

pub fn read_saved_config_at(primary: &Path) -> io::Result<Option<Config>> {
    let local = read_config_or_set_aside(primary)?;
    Ok(local.map(|local| load_with_sync(primary, Some(local))))
}

pub fn read_saved_config() -> io::Result<Option<Config>> {
    read_saved_config_at(&config_file_path())
}

pub fn load_readable_config_at(primary: &Path) -> Option<Config> {
    read_saved_config_at(primary).ok().flatten()
}

pub fn load_readable_config() -> Option<Config> {
    load_readable_config_at(&config_file_path())
}

fn load_with_sync(primary: &Path, primary_cfg: Option<Config>) -> Config {
    let cfg = primary_cfg.unwrap_or_default();
    if resolve_sync_config_path(&cfg.sync_config_path).is_none() {
        return cfg;
    }
    let _lock = ConfigLock::acquire(primary);
    let cfg = read_config_or_set_aside(primary).ok().flatten().unwrap_or(cfg);
    let Some(sync_path) = resolve_sync_config_path(&cfg.sync_config_path) else {
        return cfg;
    };
    match cfg.pull_from_sync_file(primary, &sync_path) {
        Ok(merged) => merged.unwrap_or(cfg),
        Err(err) => {
            report_sync_failure(&sync_path, &err);
            cfg
        }
    }
}

pub fn load_config() -> Config {
    load_config_at(&config_file_path())
}

fn create_staged_file(path: &Path, owner_only: bool) -> io::Result<(PathBuf, fs::File)> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    loop {
        let mut staged = path.as_os_str().to_owned();
        staged.push(format!(".{}-{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let staged = PathBuf::from(staged);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if owner_only {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = owner_only;
        match options.open(&staged) {
            Ok(file) => return Ok((staged, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
}

fn write_atomic(path: &Path, body: &str, owner_only: bool) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let (staged, mut file) = create_staged_file(path, owner_only)?;
    let written = file.write_all(body.as_bytes()).and_then(|()| file.sync_all());
    drop(file);
    let replaced = written.and_then(|()| fs::rename(&staged, path));
    if replaced.is_err() {
        let _ = fs::remove_file(&staged);
    }
    replaced
}

fn report_write(path: &Path, result: io::Result<()>) {
    if let Err(err) = result {
        eprintln!("mskey-linux: cannot write {}: {err}", path.display());
    }
}

fn report_unreadable(path: &Path, err: &io::Error) {
    eprintln!("mskey-linux: cannot read {}: {err}", path.display());
}

fn report_sync_failure(path: &Path, err: &io::Error) {
    eprintln!("mskey-linux: cannot sync {}: {err}", path.display());
}

fn read_unless_missing(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

pub fn unreadable_config_notice(primary: &Path) -> Option<String> {
    let Ok(stored) = read_unless_missing(primary) else {
        return Some(format!(
            "Không đọc được tệp cấu hình {}. MS Key đang dùng cài đặt mặc định và sẽ không ghi đè tệp này. Hãy kiểm tra quyền truy cập của tệp.",
            primary.display()
        ));
    };
    let bytes = stored.filter(|bytes| !bytes.is_empty())?;
    if Config::load_json(&String::from_utf8_lossy(&bytes)).is_some() {
        return None;
    }
    let mut notice = format!(
        "Tệp cấu hình {} bị hỏng nên MS Key đang dùng cài đặt mặc định.",
        primary.display()
    );
    let copy = set_aside_path(primary);
    if copy.is_file() {
        notice.push_str(&format!(" Bản sao của tệp cũ được giữ tại {}.", copy.display()));
    }
    Some(notice)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveOutcome {
    Stored,
    Unread,
    Unwritten,
}

pub fn save_config_at(primary: &Path, cfg: &Config) -> bool {
    store_config_at(primary, cfg) == SaveOutcome::Stored
}

fn store_config_at(primary: &Path, cfg: &Config) -> SaveOutcome {
    let _lock = ConfigLock::acquire(primary);
    let previous_local = match read_unless_missing(primary) {
        Ok(bytes) => bytes.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
        Err(err) => {
            report_unreadable(primary, &err);
            return SaveOutcome::Unread;
        }
    };
    let written = cfg
        .to_json_pretty()
        .map_err(io::Error::from)
        .and_then(|json| write_atomic(primary, &json, false));
    let is_stored = written.is_ok();
    report_write(primary, written);
    if !is_stored {
        return SaveOutcome::Unwritten;
    }
    if let Some(sync_path) = resolve_sync_config_path(&cfg.sync_config_path)
        && let Err(err) = cfg.push_to_sync_file(primary, previous_local.as_deref(), &sync_path)
    {
        report_sync_failure(&sync_path, &err);
    }
    SaveOutcome::Stored
}

pub fn save_config(cfg: &Config) {
    save_config_at(&config_file_path(), cfg);
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedChange {
    pub config: Config,
    pub seen_mtime: u128,
    pub is_stored: bool,
}

pub fn save_change_at(
    primary: &Path,
    seen_mtime: u128,
    in_memory: &Config,
    change: impl Fn(&mut Config),
) -> SavedChange {
    let _lock = ConfigLock::acquire(primary);
    let is_current =
        seen_mtime != NEVER_READ && effective_mtime_at(primary, in_memory) == seen_mtime;
    let saved = if is_current { Ok(None) } else { read_saved_config_at(primary) };
    let unread = saved.as_ref().err().map(|err| report_unreadable(primary, err)).is_some();
    let mut config = saved.ok().flatten().unwrap_or_else(|| in_memory.clone());
    change(&mut config);
    let outcome = if unread { SaveOutcome::Unread } else { store_config_at(primary, &config) };
    let seen_mtime = match outcome {
        SaveOutcome::Unread => NEVER_READ,
        SaveOutcome::Stored | SaveOutcome::Unwritten => effective_mtime_at(primary, &config),
    };
    SavedChange { config, seen_mtime, is_stored: outcome == SaveOutcome::Stored }
}

pub fn save_change(
    seen_mtime: u128,
    in_memory: &Config,
    change: impl Fn(&mut Config),
) -> SavedChange {
    save_change_at(&config_file_path(), seen_mtime, in_memory, change)
}

pub fn last_esc_word_file_path() -> PathBuf {
    config_dir().join("last_esc_word.txt")
}

pub fn save_last_esc_word(word: Option<&str>) {
    if let Some(word) = word {
        save_last_esc_word_at(&last_esc_word_file_path(), word);
    }
}

fn save_last_esc_word_at(path: &Path, word: &str) {
    let trimmed = word.trim();
    if !trimmed.is_empty() {
        report_write(path, write_atomic(path, trimmed, true));
    }
}

pub fn load_last_esc_word() -> Option<String> {
    fs::read_to_string(last_esc_word_file_path())
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn export_config_json(path: &Path, cfg: &Config) -> Result<(), String> {
    let json = cfg.to_json_pretty().map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

pub fn parse_tz_offset(raw: &str) -> Option<i32> {
    let t = raw.trim();
    let (sign, rest) = if let Some(r) = t.strip_prefix('+') {
        (1i32, r)
    } else {
        let r = t.strip_prefix('-')?;
        (-1i32, r)
    };
    let clean: String = rest.chars().filter(|c| *c != ':').collect();
    if clean.len() != 4 || !clean.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hours: i32 = clean[0..2].parse().ok()?;
    let mins: i32 = clean[2..4].parse().ok()?;
    if hours > 23 || mins > 59 {
        return None;
    }
    Some(sign * (hours * 3600 + mins * 60))
}

pub fn local_utc_offset_secs() -> i32 {
    if let Ok(out) = Command::new("date").arg("+%z").output()
        && out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout);
            if let Some(secs) = parse_tz_offset(&s) {
                return secs;
            }
        }
    0
}

pub fn config_mtime_nanos() -> u128 {
    file_mtime_nanos(&config_file_path())
}

pub fn effective_config_mtime_nanos(cfg: &Config) -> u128 {
    effective_mtime_at(&config_file_path(), cfg)
}

pub fn effective_mtime_at(primary: &Path, cfg: &Config) -> u128 {
    let mut best = file_mtime_nanos(primary);
    if let Some(sync_path) = resolve_sync_config_path(&cfg.sync_config_path)
        && sync_path != primary
    {
        best = best.max(file_mtime_nanos(&sync_path));
    }
    best
}

pub fn autostart_file_path() -> PathBuf {
    let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
    env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(&home).join(".config"))
        .join("autostart")
        .join("mskey.desktop")
}

pub fn render_autostart_desktop_entry(exe: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=MS Key\nExec=\"{exe}\" --autostart\nIcon=mskey\nHidden=false\nNoDisplay=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

/// Installed binary locations, preferred over a cargo build output so a dev
/// run never points the login entry at a `target/` directory.
const INSTALLED_EXE_CANDIDATES: [&str; 2] = ["/usr/bin/mskey-linux", "/usr/local/bin/mskey-linux"];

pub fn preferred_autostart_exe(current: Option<&Path>, installed: &[&Path]) -> String {
    let is_build_output = |p: &Path| {
        p.components()
            .any(|c| c.as_os_str() == "target")
    };
    if let Some(cur) = current
        && !is_build_output(cur)
        && let Some(s) = cur.to_str()
    {
        return s.to_string();
    }
    installed
        .iter()
        .find(|p| p.is_file())
        .and_then(|p| p.to_str())
        .or_else(|| current.and_then(|p| p.to_str()))
        .unwrap_or("mskey-linux")
        .to_string()
}

/// Creates or removes the XDG autostart entry at `file`. Rewrites only when the
/// content differs, so it is cheap to call on every launch.
pub fn sync_linux_autostart_at(file: &Path, enable: bool, exe: &str) {
    if !enable {
        let _ = fs::remove_file(file);
        return;
    }
    let body = render_autostart_desktop_entry(exe);
    if fs::read_to_string(file).ok().as_deref() == Some(body.as_str()) {
        return;
    }
    if let Some(dir) = file.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(file, body);
}

pub fn strip_deleted_marker(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|raw| raw.strip_suffix(" (deleted)")) {
        Some(clean) if !clean.is_empty() => PathBuf::from(clean),
        _ => path,
    }
}

pub fn current_exe_path() -> Option<PathBuf> {
    env::current_exe().ok().map(strip_deleted_marker)
}

pub fn sync_linux_autostart(enable: bool) {
    let current = current_exe_path();
    let installed: Vec<&Path> = INSTALLED_EXE_CANDIDATES.iter().map(Path::new).collect();
    let exe = preferred_autostart_exe(current.as_deref(), &installed);
    sync_linux_autostart_at(&autostart_file_path(), enable, &exe);
}

/// Brings the autostart entry in line with the saved `auto_start` flag.
/// Called on every launch so a fresh install or an upgrade does not wait for
/// the user to press Save before the login entry exists.
pub fn sync_autostart_from_config() {
    match read_saved_config() {
        Ok(saved) => sync_linux_autostart(saved.unwrap_or_default().auto_start),
        Err(err) => report_unreadable(&config_file_path(), &err),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginTask {
    OpenSettings,
    AnnounceUpdate,
    Nothing,
}

pub fn login_task(config: &Config) -> LoginTask {
    if config.show_on_startup {
        LoginTask::OpenSettings
    } else if config.check_updates_on_start {
        LoginTask::AnnounceUpdate
    } else {
        LoginTask::Nothing
    }
}

/// Starts ibus-daemon for this session when nothing answers on the IBus bus,
/// so the MS Key engine can load on desktops that do not launch IBus themselves.
pub fn ensure_ibus_daemon_running() {
    if resolve_ibus_address_live() {
        return;
    }
    let _ = Command::new("ibus-daemon").args(["--daemonize", "--xim", "--replace"]).spawn();
}

fn resolve_ibus_address_live() -> bool {
    Command::new("ibus")
        .arg("address")
        .output()
        .map(|out| {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            out.status.success() && !s.is_empty() && !s.eq_ignore_ascii_case("(null)")
        })
        .unwrap_or(false)
}

pub fn resolve_ibus_address() -> Option<String> {
    if let Ok(addr) = env::var("IBUS_ADDRESS") {
        let t = addr.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Ok(out) = Command::new("ibus").arg("address").output()
        && out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() && !s.eq_ignore_ascii_case("(null)") {
                return Some(s);
            }
        }
    let home = env::var("HOME").ok()?;
    let bus_dir = Path::new(&home).join(".config/ibus/bus");
    let entries = fs::read_dir(bus_dir).ok()?;
    let mut best: Option<(std::time::SystemTime, String)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(txt) = fs::read_to_string(&path)
            && let Some(addr) = parse_ibus_bus_file(&txt) {
                let mt = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                if best.as_ref().map(|(t, _)| mt >= *t).unwrap_or(true) {
                    best = Some((mt, addr));
                }
            }
    }
    best.map(|(_, a)| a)
}

pub fn parse_ibus_bus_file(contents: &str) -> Option<String> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("IBUS_ADDRESS=") {
            let addr = rest.trim().trim_matches('\'').trim_matches('"');
            if !addr.is_empty() {
                return Some(addr.to_string());
            }
        }
    }
    None
}

pub const SYSTEM_THEME_QUERY_LIMIT: Duration = Duration::from_millis(1500);

pub fn output_within(command: &mut Command, limit: Duration) -> Option<String> {
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut text = String::new();
                child.stdout.take()?.read_to_string(&mut text).ok()?;
                return status.success().then_some(text);
            }
            Ok(None) if started.elapsed() < limit => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

pub fn parse_color_scheme(reply: &str) -> Option<bool> {
    let reply = reply.to_ascii_lowercase();
    if reply.contains("prefer-dark") {
        Some(true)
    } else if reply.contains("prefer-light") || reply.contains("default") {
        Some(false)
    } else {
        None
    }
}

pub fn detect_system_dark_mode() -> bool {
    let mut query = Command::new("gsettings");
    query.args(["get", "org.gnome.desktop.interface", "color-scheme"]);
    output_within(&mut query, SYSTEM_THEME_QUERY_LIMIT)
        .and_then(|reply| parse_color_scheme(&reply))
        .unwrap_or_else(|| env::var("GTK_THEME").map(|t| t.to_ascii_lowercase().contains("dark")).unwrap_or(false))
}

pub fn parse_x11_wm_class(raw: &str) -> Option<String> {
    for line in raw.lines() {
        if line.contains("WM_CLASS") {
            let last_quoted = line.rsplit('"').nth(1)?.trim();
            if !last_quoted.is_empty() {
                return Some(last_quoted.to_string());
            }
        }
    }
    None
}

pub fn detect_active_x11_app() -> Option<String> {
    let win_out = Command::new("xprop").args(["-root", "_NET_ACTIVE_WINDOW"]).output().ok()?;
    if !win_out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&win_out.stdout);
    let win_id = raw
        .split_whitespace()
        .find(|w| w.starts_with("0x"))?
        .trim_end_matches(',');
    if win_id == "0x0" {
        return None;
    }
    let class_out = Command::new("xprop").args(["-id", win_id, "WM_CLASS"]).output().ok()?;
    if !class_out.status.success() {
        return None;
    }
    parse_x11_wm_class(&String::from_utf8_lossy(&class_out.stdout))
}

pub fn render_ibus_component_xml(exec_path: &str, setup_path: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <component>\n\
         \t<name>org.freedesktop.IBus.MSKey</name>\n\
         \t<description>MS Key Vietnamese Unicode Input Method</description>\n\
         \t<exec>{exec_path} --ibus</exec>\n\
         \t<version>{version}</version>\n\
         \t<author>MS Key</author>\n\
         \t<license>MIT</license>\n\
         \t<textdomain>mskey</textdomain>\n\
         \t<engines>\n\
         \t\t<engine>\n\
         \t\t\t<name>mskey</name>\n\
         \t\t\t<language>vi</language>\n\
         \t\t\t<license>MIT</license>\n\
         \t\t\t<author>MS Key</author>\n\
         \t\t\t<icon>mskey</icon>\n\
         \t\t\t<layout>us</layout>\n\
         \t\t\t<longname>MS Key (Tiếng Việt)</longname>\n\
         \t\t\t<description>Vietnamese Unicode IME inspired by EVKey, OpenKey, Gonhanh, IBus Bamboo</description>\n\
         \t\t\t<rank>99</rank>\n\
         \t\t\t<setup>{setup_path} --setup</setup>\n\
         \t\t</engine>\n\
         \t</engines>\n\
         </component>\n",
        version = env!("CARGO_PKG_VERSION")
    )
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn the_system_theme_reply_is_read_and_a_hung_query_is_cut_off() {
        assert_eq!(parse_color_scheme("'prefer-dark'\n"), Some(true));
        assert_eq!(parse_color_scheme("'default'\n"), Some(false));
        assert_eq!(parse_color_scheme("'prefer-light'"), Some(false));
        assert_eq!(parse_color_scheme(""), None);
        let mut quick = Command::new("sh");
        quick.args(["-c", "echo \"'prefer-dark'\""]);
        assert_eq!(output_within(&mut quick, Duration::from_secs(5)).as_deref(), Some("'prefer-dark'\n"));
        let mut hung = Command::new("sh");
        hung.args(["-c", "sleep 30"]);
        let started = Instant::now();
        assert_eq!(output_within(&mut hung, Duration::from_millis(200)), None);
        assert!(started.elapsed() < Duration::from_secs(5), "the hung query was waited for");
        assert_eq!(output_within(&mut Command::new("mskey-no-such-tool"), Duration::from_secs(1)), None);
    }

    #[test]
    fn the_saved_escape_word_is_private_even_over_an_older_file() {
        let dir = env::temp_dir().join(format!("mskey-esc-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("last_esc_word.txt");
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        save_last_esc_word_at(&path, " vieejt ");
        assert_eq!(fs::read_to_string(&path).unwrap(), "vieejt");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        save_last_esc_word_at(&path, "  ");
        assert_eq!(fs::read_to_string(&path).unwrap(), "vieejt");
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}
