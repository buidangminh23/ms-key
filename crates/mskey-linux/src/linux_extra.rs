use std::env;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mskey_core::update::{
    GITHUB_LATEST_RELEASE_API, ReleaseAsset, ReleaseInfo, checksum_asset, expected_sha256_for,
    is_newer_version, parse_github_release_json, parse_sha256sums, preferred_linux_asset,
    sha256_file, verify_sha256_match,
};
use mskey_core::{Config, Engine, MacroEntry};
use serde_json::Value;

use crate::config_store::{current_exe_path, detect_active_x11_app};

pub fn is_browser_app(app: &str) -> bool {
    let lower = app.to_ascii_lowercase();
    [
        "chrome",
        "chromium",
        "firefox",
        "brave",
        "msedge",
        "edge",
        "vivaldi",
        "opera",
        "zen",
        "librewolf",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

pub fn is_terminal_app(app: &str) -> bool {
    let lower = app.to_ascii_lowercase();
    [
        "alacritty",
        "kitty",
        "wezterm",
        "gnome-terminal",
        "konsole",
        "foot",
        "xfce4-terminal",
        "tilix",
        "terminator",
        "urxvt",
        "xterm",
        "ptyxis",
        "kgx",
        "gnome.console",
        "gnome.terminal",
        "ghostty",
        "mate-terminal",
        "lxterminal",
        "qterminal",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

pub fn parse_hypr_active_class(raw: &str) -> Option<String> {
    let val: Value = serde_json::from_str(raw).ok()?;
    for key in ["class", "initialClass"] {
        if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn sway_node_app(node: &Value) -> Option<String> {
    if let Some(id) = node.get("app_id").and_then(|v| v.as_str()) {
        let trimmed = id.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let cls = node
        .get("window_properties")
        .and_then(|w| w.get("class"))
        .and_then(|v| v.as_str())?
        .trim();
    if cls.is_empty() { None } else { Some(cls.to_string()) }
}

fn find_sway_focused_app(node: &Value) -> Option<String> {
    if node.get("focused").and_then(|v| v.as_bool()) == Some(true)
        && let Some(app) = sway_node_app(node)
    {
        return Some(app);
    }
    for key in ["nodes", "floating_nodes"] {
        if let Some(arr) = node.get(key).and_then(|v| v.as_array()) {
            for child in arr {
                if let Some(found) = find_sway_focused_app(child) {
                    return Some(found);
                }
            }
        }
    }
    None
}

pub fn parse_sway_focused_app(raw: &str) -> Option<String> {
    let val: Value = serde_json::from_str(raw).ok()?;
    find_sway_focused_app(&val)
}

pub fn parse_gnome_eval_class(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let rest = trimmed.strip_prefix("(true,")?.trim_end_matches(')').trim();
    let unquoted = rest.trim_matches('\'').trim_matches('"').trim();
    if unquoted.is_empty() || unquoted == "null" || unquoted == "undefined" {
        None
    } else {
        Some(unquoted.to_string())
    }
}

fn setxkbmap_layouts(raw: &str) -> Vec<&str> {
    raw.lines()
        .find_map(|line| line.trim().strip_prefix("layout:"))
        .map(|rest| {
            rest.split(',')
                .map(|entry| entry.split(['(', '+']).next().unwrap_or_default().trim())
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_setxkbmap_layout(raw: &str) -> Option<String> {
    parse_setxkbmap_group(raw, 0)
}

pub fn parse_setxkbmap_group(raw: &str, group: usize) -> Option<String> {
    let layouts = setxkbmap_layouts(raw);
    layouts
        .get(group)
        .filter(|layout| !layout.is_empty())
        .or_else(|| layouts.first())
        .filter(|layout| !layout.is_empty())
        .map(|layout| layout.to_string())
}

pub fn parse_gnome_mru_xkb(raw: &str) -> Option<String> {
    let start = raw.find("('")?;
    let rest = &raw[start + 2..];
    let q1 = rest.find('\'')?;
    let kind = &rest[..q1];
    if kind.eq_ignore_ascii_case("ibus") {
        return Some("us".to_string());
    }
    let after = &rest[q1 + 1..];
    let s2 = after.find('\'')?;
    let rem = &after[s2 + 1..];
    let e2 = rem.find('\'')?;
    let layout = rem[..e2].trim();
    let base = layout.split(['+', '(']).next()?.trim();
    if base.is_empty() {
        None
    } else {
        Some(base.to_string())
    }
}

pub fn is_us_xkb_layout(layout: &str) -> bool {
    let base = layout.trim().split(['(', '+', ',']).next().unwrap_or("").trim();
    matches!(base.to_ascii_lowercase().as_str(), "us" | "en")
}

fn query_gnome_eval(js: &str) -> Option<String> {
    let out = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.gnome.Shell",
            "--object-path",
            "/org/gnome/Shell",
            "--method",
            "org.gnome.Shell.Eval",
            js,
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout);
    parse_gnome_eval_class(&s)
}

pub fn detect_active_app() -> Option<String> {
    if env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
        && let Ok(out) = Command::new("hyprctl").args(["activewindow", "-j"]).output()
        && out.status.success()
    {
        let s = String::from_utf8_lossy(&out.stdout);
        if let Some(app) = parse_hypr_active_class(&s) {
            return Some(app);
        }
    }
    if env::var_os("SWAYSOCK").is_some()
        && let Ok(out) = Command::new("swaymsg").args(["-t", "get_tree"]).output()
        && out.status.success()
    {
        let s = String::from_utf8_lossy(&out.stdout);
        if let Some(app) = parse_sway_focused_app(&s) {
            return Some(app);
        }
    }
    if env::var("XDG_CURRENT_DESKTOP")
        .map(|d| d.to_ascii_lowercase().contains("gnome"))
        .unwrap_or(false)
        && let Some(cls) = query_gnome_eval("global.display.focus_window?.get_wm_class()")
    {
        return Some(cls);
    }
    detect_active_x11_app()
}

const CLIPBOARD_TOOL_LIMIT: Duration = Duration::from_millis(if cfg!(test) { 3000 } else { 500 });
const TOOL_POLL: Duration = Duration::from_millis(3);

#[derive(Debug, PartialEq, Eq)]
enum ToolOutput {
    Done(Vec<u8>),
    Failed,
    Unreadable,
    TimedOut,
}

fn is_missing_tool(command: &Command, err: &std::io::Error) -> bool {
    match err.kind() {
        std::io::ErrorKind::NotFound => true,
        std::io::ErrorKind::PermissionDenied => {
            let folders = env::var_os("PATH").unwrap_or_default();
            !env::split_paths(&folders).any(|folder| folder.join(command.get_program()).is_file())
        }
        _ => false,
    }
}

fn run_tool_for_output(mut command: Command, limit: Duration) -> ToolOutput {
    let deadline = Instant::now() + limit;
    let mut child = match command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
        Ok(child) => child,
        Err(err) if is_missing_tool(&command, &err) => return ToolOutput::Failed,
        Err(err) => {
            eprintln!("mskey-linux: cannot start {}: {err}", command.get_program().to_string_lossy());
            return ToolOutput::Unreadable;
        }
    };
    let (sender, receiver) = mpsc::channel();
    let reader = child.stdout.take().map(|mut stdout| {
        std::thread::Builder::new().spawn(move || {
            let mut bytes = Vec::new();
            let read = stdout.read_to_end(&mut bytes).map(|_| bytes);
            let _ = sender.send(read);
        })
    });
    if !matches!(reader, Some(Ok(_))) {
        let _ = wait_with_limit(&mut child, Duration::ZERO, TOOL_POLL);
        return ToolOutput::Unreadable;
    }
    match receiver.recv_timeout(limit) {
        Ok(Ok(bytes)) => {
            let left = deadline.saturating_duration_since(Instant::now());
            match wait_with_limit(&mut child, left, TOOL_POLL) {
                Ok(Some(status)) if status.success() => ToolOutput::Done(bytes),
                Ok(None) => ToolOutput::TimedOut,
                _ => ToolOutput::Failed,
            }
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let _ = wait_with_limit(&mut child, Duration::ZERO, TOOL_POLL);
            ToolOutput::TimedOut
        }
        _ => {
            let _ = wait_with_limit(&mut child, Duration::ZERO, TOOL_POLL);
            ToolOutput::Unreadable
        }
    }
}

fn clipboard_tool(bin: &str, args: &[&str]) -> Command {
    let mut command = Command::new(bin);
    command.args(args);
    command
}

fn write_tool_input(mut command: Command, text: &str, limit: Duration) -> bool {
    let Ok(mut child) = command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
    else {
        return false;
    };
    let body = text.as_bytes().to_vec();
    let writer = child.stdin.take().map(|mut stdin| {
        std::thread::Builder::new().spawn(move || {
            let _ = stdin.write_all(&body);
        })
    });
    if !matches!(writer, Some(Ok(_))) {
        let _ = wait_with_limit(&mut child, Duration::ZERO, TOOL_POLL);
        return false;
    }
    matches!(wait_with_limit(&mut child, limit, TOOL_POLL), Ok(Some(status)) if status.success())
}

fn write_clipboard_cli_cmd(bin: &str, args: &[&str], text: &str) -> bool {
    write_tool_input(clipboard_tool(bin, args), text, CLIPBOARD_TOOL_LIMIT)
}

pub fn is_wayland_session() -> bool {
    env::var_os("WAYLAND_DISPLAY").is_some()
}

fn read_clipboard_with_tools() -> ToolOutput {
    let wayland: &[(&str, &[&str])] = &[("wl-paste", &["--no-newline", "--type", "text"])];
    let x11: &[(&str, &[&str])] =
        &[("xclip", &["-o", "-selection", "clipboard"]), ("xsel", &["--clipboard", "--output"])];
    let first = if is_wayland_session() { wayland } else { &[] };
    for (bin, args) in first.iter().chain(x11) {
        match run_tool_for_output(clipboard_tool(bin, args), CLIPBOARD_TOOL_LIMIT) {
            ToolOutput::Done(bytes) if bytes.is_empty() => {}
            ToolOutput::Failed | ToolOutput::Unreadable => {}
            finished => return finished,
        }
    }
    ToolOutput::Failed
}

pub fn read_clipboard_text() -> Option<String> {
    #[cfg(target_os = "linux")]
    if linux_gui::owns_clipboard() {
        return linux_gui::read_clipboard_gtk_safe();
    }
    match read_clipboard_with_tools() {
        ToolOutput::Done(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        ToolOutput::TimedOut => None,
        ToolOutput::Failed | ToolOutput::Unreadable => {
            #[cfg(target_os = "linux")]
            {
                linux_gui::read_clipboard_gtk_safe()
            }
            #[cfg(not(target_os = "linux"))]
            {
                None
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardContent {
    Empty,
    Text(String),
    Other,
    Unreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardKind {
    Empty,
    Text,
    Other,
}

pub fn classify_clipboard_targets<'a>(targets: impl IntoIterator<Item = &'a str>) -> ClipboardKind {
    let mut kind = ClipboardKind::Empty;
    for target in targets {
        let name = target.trim().to_ascii_lowercase();
        if name.starts_with("image/") || name.starts_with("x-special/") || name.starts_with("text/uri-list") {
            return ClipboardKind::Other;
        }
        let is_text = name.starts_with("text/")
            || matches!(name.as_str(), "utf8_string" | "string" | "text" | "compound_text");
        if is_text {
            kind = ClipboardKind::Text;
        } else if kind == ClipboardKind::Empty
            && !matches!(name.as_str(), "" | "targets" | "multiple" | "timestamp" | "save_targets" | "delete")
        {
            kind = ClipboardKind::Other;
        }
    }
    kind
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct InjectedText {
    injected: String,
    original: ClipboardContent,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn original_clipboard(pending: Option<&InjectedText>, current: ClipboardContent) -> ClipboardContent {
    match (pending, current) {
        (Some(pending), ClipboardContent::Text(text)) if text == pending.injected => pending.original.clone(),
        (Some(pending), ClipboardContent::Unreadable) => pending.original.clone(),
        (_, current) => current,
    }
}

pub fn decode_text_bytes(bytes: &[u8]) -> Result<String, String> {
    let utf16 = |order: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].chunks(2).map(|pair| order([pair[0], *pair.get(1).unwrap_or(&0)])).collect();
        String::from_utf16(&units).ok()
    };
    let text = match bytes {
        [0xFF, 0xFE, ..] => utf16(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => utf16(u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8(rest.to_vec()).ok(),
        _ => String::from_utf8(bytes.to_vec()).ok(),
    };
    text.filter(|text| !text.contains('\0'))
        .ok_or_else(|| "Tệp này không phải văn bản UTF-8. Hãy lưu lại tệp ở dạng UTF-8 rồi thử lại.".to_string())
}

pub fn read_text_file(path: &Path) -> Result<String, String> {
    decode_text_bytes(&fs::read(path).map_err(|e| e.to_string())?)
}

fn config_fields(config: &Config) -> serde_json::Map<String, Value> {
    match serde_json::to_value(config) {
        Ok(Value::Object(fields)) => fields,
        _ => serde_json::Map::new(),
    }
}

fn config_with_fields(
    onto: &Config,
    fields: impl IntoIterator<Item = (String, Value)>,
) -> Result<Config, String> {
    let mut merged = config_fields(onto);
    merged.extend(fields);
    serde_json::from_value(Value::Object(merged)).map_err(|e| e.to_string())
}

pub fn merge_config_changes(base: &Config, edited: &Config, latest: &Config) -> Config {
    let before = config_fields(base);
    let changed = config_fields(edited)
        .into_iter()
        .filter(|(name, value)| before.get(name) != Some(value));
    config_with_fields(latest, changed).unwrap_or_else(|_| edited.clone())
}

pub fn import_json_over(current: &Config, raw: &str) -> Result<(Config, bool), String> {
    const NOT_A_CONFIG: &str = "Tệp này không phải cấu hình MS Key.";
    let body = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    let (loaded, lossy) = Config::load_json(body).ok_or(NOT_A_CONFIG)?;
    let Ok(Value::Object(present)) = serde_json::from_str::<Value>(body) else {
        return Err(NOT_A_CONFIG.to_string());
    };
    let readable = |name: &str| {
        present.get(name).is_some_and(|value| {
            let field = serde_json::Map::from_iter([(name.to_string(), value.clone())]);
            serde_json::from_value::<Config>(Value::Object(field)).is_ok()
        })
    };
    let known = config_fields(&loaded);
    if !known.keys().any(|name| readable(name)) {
        return Err(NOT_A_CONFIG.to_string());
    }
    let fields = known
        .into_iter()
        .filter(|(name, _)| readable(name) || present.get(name).is_some_and(Value::is_array));
    let mut next = config_with_fields(current, fields)?;
    next.sync_config_path.clone_from(&current.sync_config_path);
    next.keep_user_data_from(current);
    Ok((next, lossy))
}

fn evkey_setting_keys(content: &str) -> Vec<&str> {
    let mut in_settings = false;
    let mut keys = Vec::new();
    for line in content.lines().map(str::trim) {
        if let Some(name) = line.strip_suffix('{').filter(|name| !name.contains([':', '='])) {
            in_settings = name.trim() == "setting";
        } else if let Some(name) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            in_settings = name.trim() == "setting";
        } else if line == "}" {
            in_settings = false;
        } else if in_settings
            && !line.starts_with('#')
            && let Some((key, _)) = line.split_once('=')
        {
            keys.push(key.trim());
        }
    }
    keys
}

fn evkey_fields_of(key: &str) -> Vec<String> {
    let probe = |value: &str| config_fields(&Config::import_evkey_tree(&format!("[setting]\n{key}={value}\n")));
    let (zero, one, two) = (probe("0"), probe("1"), probe("2"));
    zero.iter()
        .filter(|(name, value)| one.get(*name) != Some(value) || two.get(*name) != Some(value))
        .map(|(name, _)| name.clone())
        .collect()
}

pub fn import_evkey_over(current: &Config, content: &str) -> Result<Config, String> {
    let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
    let parsed = Config::import_evkey_tree(content);
    let names: Vec<String> = evkey_setting_keys(content).into_iter().flat_map(evkey_fields_of).collect();
    if names.is_empty() && parsed.macros.is_empty() {
        return Err("Tệp này không phải setting.tree của EVKey.".to_string());
    }
    let fields = config_fields(&parsed).into_iter().filter(|(name, _)| names.contains(name));
    let mut next = config_with_fields(current, fields)?;
    next.macros = parsed.macros;
    next.keep_user_data_from(current);
    Ok(next)
}

fn word_break_in(shortcut: &str) -> Option<char> {
    shortcut.chars().find(|ch| Engine::is_word_delimiter(*ch))
}

pub fn store_macro(macros: &mut Vec<MacroEntry>, shortcut: &str, expansion: String) -> Result<(), char> {
    if let Some(idx) = MacroEntry::find_typed(macros, shortcut, |_| true) {
        macros[idx].expansion = expansion;
        macros[idx].enabled = true;
        return Ok(());
    }
    if let Some(ch) = word_break_in(shortcut) {
        return Err(ch);
    }
    macros.push(MacroEntry { shortcut: shortcut.to_string(), expansion, enabled: true });
    Ok(())
}

pub fn refused_shortcut_message(ch: char) -> String {
    let shown = if ch.is_whitespace() { "khoảng trắng".to_string() } else { format!("“{ch}”") };
    format!(
        "Từ viết tắt không được chứa {shown}, vì ký tự này kết thúc từ đang gõ nên mục gõ tắt sẽ không bao giờ chạy. Hãy chỉ dùng chữ và số, ví dụ brb hoặc dc1."
    )
}

fn refused_list(refused: &[String]) -> String {
    const SHOWN: usize = 10;
    let mut names = refused.iter().take(SHOWN).cloned().collect::<Vec<_>>().join("\n");
    if refused.len() > SHOWN {
        names.push_str(&format!("\n… và {} mục khác", refused.len() - SHOWN));
    }
    names
}

pub fn macro_import_message(total: usize, refused: &[String]) -> String {
    let added = format!("Đã nhập {} mục gõ tắt.", total - refused.len());
    if refused.is_empty() {
        return added;
    }
    format!(
        "{added}\n\nĐã bỏ qua {} mục có khoảng trắng hoặc dấu câu trong từ viết tắt, vì các mục này không bao giờ chạy:\n\n{}",
        refused.len(),
        refused_list(refused)
    )
}

pub const NO_MACROS_IN_FILE: &str = "Tệp này không có mục gõ tắt nào.";

pub fn import_macro_text(macros: &mut Vec<MacroEntry>, raw: &str) -> (bool, String) {
    let entries = Config::parse_macro_text(raw);
    if entries.is_empty() {
        return (false, NO_MACROS_IN_FILE.to_string());
    }
    let total = entries.len();
    let refused = merge_imported_macros(macros, entries);
    (true, macro_import_message(total, &refused))
}

pub fn merge_imported_macros(macros: &mut Vec<MacroEntry>, imported: Vec<MacroEntry>) -> Vec<String> {
    let mut refused = Vec::new();
    for entry in imported {
        let key = MacroEntry::key(&entry.shortcut);
        match macros.iter_mut().find(|m| MacroEntry::key(&m.shortcut) == key) {
            Some(existing) => {
                existing.expansion = entry.expansion;
                existing.enabled &= entry.enabled;
            }
            None if word_break_in(&entry.shortcut).is_some() => refused.push(entry.shortcut),
            None => macros.push(entry),
        }
    }
    refused
}

pub fn expansion_to_entry_text(expansion: &str) -> String {
    expansion
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
}

pub fn expansion_from_entry_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('\\') | None => out.push('\\'),
            Some(other) => out.extend(['\\', other]),
        }
    }
    out
}

pub fn write_clipboard_text(text: &str) -> bool {
    if is_wayland_session()
        && write_clipboard_cli_cmd("wl-copy", &[], text)
    {
        return true;
    }
    if write_clipboard_cli_cmd("xclip", &["-i", "-selection", "clipboard"], text)
        || write_clipboard_cli_cmd("xsel", &["--clipboard", "--input"], text)
    {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        linux_gui::write_clipboard_gtk_safe(text)
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxStagedUpdate {
    pub version: String,
    pub asset_name: String,
    pub file_path: PathBuf,
    pub sha256: String,
    pub is_deb: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxInstallOutcome {
    pub restart_setup: Option<PathBuf>,
    pub message: String,
    pub notice: Option<String>,
}

fn linux_curl_bytes(url: &str, max_secs: &str, accept: Option<&str>) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("curl");
    cmd.args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--max-time", max_secs]);
    if let Some(hdr) = accept {
        cmd.args(["-H", hdr]);
    }
    cmd.args(["-H", "User-Agent: MSKey-Linux", url]);
    let out = cmd.output().map_err(|e| format!("Không thể chạy curl: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("Lỗi kết nối HTTPS (mã {})", out.status)
        } else {
            format!("Lỗi kết nối HTTPS: {err}")
        });
    }
    Ok(out.stdout)
}

fn linux_curl_to_file(url: &str, dest: &Path) -> Result<(), String> {
    let dest_str = dest.to_string_lossy().to_string();
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            "180",
            "-H",
            "User-Agent: MSKey-Linux",
            "-o",
            &dest_str,
            url,
        ])
        .output()
        .map_err(|e| format!("Không thể chạy curl: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("Lỗi tải gói cập nhật (mã {})", out.status)
        } else {
            format!("Lỗi tải gói cập nhật: {err}")
        });
    }
    Ok(())
}

pub fn check_latest_release() -> Result<ReleaseInfo, String> {
    let bytes = linux_curl_bytes(
        GITHUB_LATEST_RELEASE_API,
        "10",
        Some("Accept: application/vnd.github+json"),
    )?;
    let body = String::from_utf8_lossy(&bytes);
    parse_github_release_json(&body)
        .ok_or_else(|| "Không phân tích được thông tin phiên bản mới".to_string())
}

pub fn format_update_check_message(current_version: &str, res: Result<ReleaseInfo, String>) -> (bool, String) {
    match res {
        Ok(info) => {
            if is_newer_version(current_version, &info.version) {
                (
                    true,
                    format!(
                        "Có bản mới {} (hiện tại {}): {}",
                        info.version, current_version, info.html_url
                    ),
                )
            } else {
                (false, format!("Đang dùng bản mới nhất ({current_version})"))
            }
        }
        Err(msg) => (false, msg),
    }
}

const LOGIN_CHECK_ATTEMPTS: u32 = 4;
const LOGIN_CHECK_PAUSE: Duration = Duration::from_secs(30);

fn new_release_notice(current_version: &str, info: &ReleaseInfo) -> Option<String> {
    is_newer_version(current_version, &info.version).then(|| {
        format!(
            "Có bản mới v{} (đang dùng v{current_version}). Mở Cài đặt MS Key, thẻ Hệ thống để cập nhật.",
            info.version
        )
    })
}

fn send_desktop_notification(title: &str, body: &str) -> bool {
    let run = |bin: &str, args: &[&str]| {
        matches!(run_tool_for_output(clipboard_tool(bin, args), Duration::from_secs(5)), ToolOutput::Done(_))
    };
    run("notify-send", &["-a", "MS Key", "-i", "mskey", title, body])
        || run(
            "gdbus",
            &[
                "call",
                "--session",
                "--dest",
                "org.freedesktop.Notifications",
                "--object-path",
                "/org/freedesktop/Notifications",
                "--method",
                "org.freedesktop.Notifications.Notify",
                "MS Key",
                "0",
                "mskey",
                title,
                body,
                "[]",
                "{}",
                "10000",
            ],
        )
}

pub fn notify_in_background(body: String) {
    std::thread::spawn(move || {
        if !send_desktop_notification("MS Key", &body) {
            eprintln!("mskey-linux: {body}");
        }
    });
}

pub fn announce_new_release_at_login() {
    for attempt in 0..LOGIN_CHECK_ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(LOGIN_CHECK_PAUSE);
        }
        match check_latest_release() {
            Ok(info) => {
                if let Some(body) = new_release_notice(env!("CARGO_PKG_VERSION"), &info)
                    && !send_desktop_notification("MS Key", &body)
                {
                    eprintln!("mskey-linux: {body}");
                }
                return;
            }
            Err(err) => eprintln!("mskey-linux: update check failed: {err}"),
        }
    }
}

pub fn is_deb_installed() -> bool {
    Path::new("/var/lib/dpkg/info/mskey.list").exists()
}

pub fn select_linux_update_asset(info: &ReleaseInfo) -> Option<(ReleaseAsset, ReleaseAsset)> {
    let asset = preferred_linux_asset(&info.assets, env::consts::ARCH, is_deb_installed())?.clone();
    let sums = checksum_asset(&info.assets)?.clone();
    Some((asset, sums))
}

pub fn linux_downloads_dir() -> PathBuf {
    if let Some(xdg) = env::var_os("XDG_DOWNLOAD_DIR") {
        let p = PathBuf::from(xdg);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    if let Some(home) = env::var_os("HOME") {
        let dl = PathBuf::from(home).join("Downloads");
        return dl;
    }
    env::temp_dir()
}

pub fn download_and_verify_linux_update(
    version: &str,
    asset: &ReleaseAsset,
    sums_asset: &ReleaseAsset,
    dest_dir: Option<&Path>,
) -> Result<LinuxStagedUpdate, String> {
    let sums_bytes = linux_curl_bytes(&sums_asset.download_url, "15", None)?;
    let sums_text = String::from_utf8(sums_bytes)
        .map_err(|_| "Tệp SHA256SUMS không phải UTF-8 hợp lệ".to_string())?;
    let sums = parse_sha256sums(&sums_text);
    if expected_sha256_for(&sums, &asset.name).is_none() {
        return Err(format!(
            "Không tìm thấy SHA-256 cho '{}' trong {}",
            asset.name, sums_asset.name
        ));
    }

    let dir = dest_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(linux_downloads_dir);
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Không tạo được thư mục tải về: {e}"))?;
    let safe_name = asset
        .name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("mskey-linux-update");
    let file_path = dir.join(safe_name);
    linux_curl_to_file(&asset.download_url, &file_path)?;

    let actual_sha = match sha256_file(&file_path) {
        Ok(h) => h,
        Err(e) => {
            let _ = fs::remove_file(&file_path);
            return Err(format!("Không tính được SHA-256: {e}"));
        }
    };
    if !verify_sha256_match(&sums, &asset.name, &actual_sha) {
        let _ = fs::remove_file(&file_path);
        return Err(format!(
            "Sai mã SHA-256 cho {}. Tệp đã bị xoá.",
            asset.name
        ));
    }

    Ok(LinuxStagedUpdate {
        version: version.to_string(),
        asset_name: asset.name.clone(),
        file_path,
        sha256: actual_sha,
        is_deb: asset.name.to_ascii_lowercase().ends_with(".deb"),
    })
}

fn find_file_recursive(dir: &Path, filename: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if let Some(hit) = find_file_recursive(&p, filename) {
                return Some(hit);
            }
        } else if p.file_name().and_then(|n| n.to_str()) == Some(filename) {
            return Some(p);
        }
    }
    None
}

pub const LINUX_UPDATE_HELPER: &str = "/usr/lib/mskey/mskey-update";
const INSTALL_TIME_LIMIT: Duration = Duration::from_secs(15 * 60);
const INSTALL_POLL: Duration = Duration::from_millis(150);
const STOP_GRACE: Duration = Duration::from_secs(2);
const TEMP_NAME_ATTEMPTS: u32 = 16;

fn unique_temp_path(prefix: &str, suffix: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    env::temp_dir().join(format!("{prefix}-{}-{seq}-{nanos:08x}{suffix}", std::process::id()))
}

fn create_private_work_dir(prefix: &str) -> std::io::Result<PathBuf> {
    let mut last_err = std::io::Error::from(std::io::ErrorKind::AlreadyExists);
    for _ in 0..TEMP_NAME_ATTEMPTS {
        let candidate = unique_temp_path(prefix, "");
        let mut builder = fs::DirBuilder::new();
        builder.recursive(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last_err = e,
            Err(e) => return Err(e),
        }
    }
    Err(last_err)
}

fn create_private_log_file(prefix: &str) -> std::io::Result<(PathBuf, fs::File)> {
    let mut last_err = std::io::Error::from(std::io::ErrorKind::AlreadyExists);
    for _ in 0..TEMP_NAME_ATTEMPTS {
        let candidate = unique_temp_path(prefix, ".log");
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last_err = e,
            Err(e) => return Err(e),
        }
    }
    Err(last_err)
}

pub fn has_linux_update_helper() -> bool {
    Path::new(LINUX_UPDATE_HELPER).is_file()
}

fn wait_with_limit(child: &mut Child, limit: Duration, poll: Duration) -> std::io::Result<Option<ExitStatus>> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if started.elapsed() >= limit {
            let _ = child.kill();
            let stop_started = Instant::now();
            while stop_started.elapsed() < STOP_GRACE && matches!(child.try_wait(), Ok(None)) {
                std::thread::sleep(poll);
            }
            return Ok(None);
        }
        std::thread::sleep(poll);
    }
}

fn restart_ibus_in_background() {
    if let Ok(mut ibus) = Command::new("ibus").arg("restart").spawn() {
        std::thread::spawn(move || {
            let _ = ibus.wait();
        });
    }
}

fn installer_failure(status: Option<ExitStatus>, detail: &str, limit: Duration) -> String {
    let reason = match status.and_then(|s| s.code()) {
        None if status.is_none() => format!("Cập nhật quá {} phút nên đã dừng", limit.as_secs() / 60),
        Some(126) => "Đã huỷ cấp quyền cập nhật".to_string(),
        Some(127) => "Máy chưa cho phép cập nhật không cần mật khẩu".to_string(),
        Some(code) => format!("Trình cập nhật dừng với mã {code}"),
        None => "Trình cập nhật bị dừng đột ngột".to_string(),
    };
    let detail = detail.trim();
    if detail.is_empty() { format!("{reason}.") } else { format!("{reason}: {detail}") }
}

fn last_error_line(text: &str) -> String {
    text.lines()
        .rev()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .find(|l| !l.starts_with("W:") && !l.contains("Download is performed unsandboxed"))
        .unwrap_or_default()
        .to_string()
}

fn run_bounded(command: Command, limit: Duration) -> Result<(Option<ExitStatus>, String), String> {
    run_logged(command, limit, "mskey-update")
}

fn run_logged(
    mut command: Command,
    limit: Duration,
    log_prefix: &str,
) -> Result<(Option<ExitStatus>, String), String> {
    let (log_path, log) =
        create_private_log_file(log_prefix).map_err(|e| format!("Không tạo được nhật ký cập nhật: {e}"))?;
    let run = || {
        let log_err = log.try_clone().map_err(|e| format!("Không tạo được nhật ký cập nhật: {e}"))?;
        let mut child = command
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(log_err)
            .spawn()
            .map_err(|e| format!("Không chạy được trình cập nhật: {e}"))?;
        let status = wait_with_limit(&mut child, limit, INSTALL_POLL)
            .map_err(|e| format!("Không theo dõi được trình cập nhật: {e}"))?;
        Ok((status, fs::read_to_string(&log_path).unwrap_or_default()))
    };
    let result = run();
    let _ = fs::remove_file(&log_path);
    result
}

pub fn install_linux_update_with_helper(version: &str) -> Result<LinuxInstallOutcome, String> {
    install_with_helper_command(version, Command::new("pkexec"), INSTALL_TIME_LIMIT)
}

fn install_with_helper_command(version: &str, mut command: Command, limit: Duration) -> Result<LinuxInstallOutcome, String> {
    command.args(["--disable-internal-agent", LINUX_UPDATE_HELPER, version]);
    let setup_path = current_exe_path();
    let (status, output) = run_bounded(command, limit)?;
    if status.is_some_and(|s| s.success()) {
        restart_ibus_in_background();
        return Ok(LinuxInstallOutcome {
            restart_setup: setup_path,
            message: format!("Đã cập nhật MS Key lên v{version}."),
            notice: None,
        });
    }
    Err(installer_failure(status, &last_error_line(&output), limit))
}

fn finish_deb_install(
    child_command: Command,
    staged: &LinuxStagedUpdate,
    setup_path: Option<PathBuf>,
    limit: Duration,
) -> Result<LinuxInstallOutcome, String> {
    let (status, output) = run_bounded(child_command, limit)?;
    if status.is_some_and(|s| s.success()) {
        restart_ibus_in_background();
        return Ok(LinuxInstallOutcome {
            restart_setup: setup_path,
            message: format!("Đã cập nhật MS Key lên v{}.", staged.version),
            notice: None,
        });
    }
    Err(format!(
        "{} Gói đã xác thực nằm tại {}.",
        installer_failure(status, &last_error_line(&output), limit),
        staged.file_path.display()
    ))
}

fn fcitx5_addon_installed(lib_dir: &Path) -> bool {
    let has_addon = |dir: &Path| dir.join("fcitx5/mskey.so").is_file();
    has_addon(lib_dir)
        || has_addon(&lib_dir.with_file_name("lib64"))
        || fs::read_dir(lib_dir)
            .is_ok_and(|entries| entries.flatten().any(|entry| has_addon(&entry.path())))
}

fn fcitx5_update_notice(new_bin: &Path, lib_dir: &Path, package: &Path) -> Option<String> {
    let has_payload = new_bin.parent().is_some_and(|dir| dir.join("fcitx5/usr").is_dir());
    (has_payload && fcitx5_addon_installed(lib_dir)).then(|| {
        format!(
            "Phần gõ cho Fcitx5 vẫn là bản cũ vì cần quyền quản trị. Hãy giải nén {} rồi chạy install.sh để cập nhật.",
            package.display()
        )
    })
}

pub fn apply_linux_staged_update(staged: &LinuxStagedUpdate) -> Result<LinuxInstallOutcome, String> {
    let short_hash: String = staged.sha256.chars().take(12).collect();
    let setup_path = current_exe_path();
    if staged.is_deb {
        if Command::new("pkexec").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok() {
            let mut command = Command::new("pkexec");
            command.args(["--disable-internal-agent", "dpkg", "-i"]).arg(&staged.file_path);
            return finish_deb_install(command, staged, setup_path, INSTALL_TIME_LIMIT);
        }
        return Ok(LinuxInstallOutcome {
            restart_setup: None,
            message: format!(
                "Đã tải và xác thực gói tại {}. Chạy: sudo dpkg -i \"{}\"",
                staged.file_path.display(),
                staged.file_path.display()
            ),
            notice: None,
        });
    }

    let extract_dir = create_private_work_dir("mskey-extract")
        .map_err(|e| format!("Không tạo được thư mục giải nén tạm: {e}"))?;
    let tar_res = Command::new("tar")
        .args([
            "-xzf",
            &staged.file_path.to_string_lossy(),
            "-C",
            &extract_dir.to_string_lossy(),
        ])
        .output()
        .map_err(|e| format!("Không thể chạy tar: {e}"))?;
    if !tar_res.status.success() {
        let _ = fs::remove_dir_all(&extract_dir);
        return Err("Giải nén gói cập nhật .tar.gz thất bại".to_string());
    }

    let new_bin = find_file_recursive(&extract_dir, "mskey-linux");
    if let (Some(src_bin), Some(cur_exe)) = (new_bin, setup_path)
        && let Some(cur_dir) = cur_exe.parent()
    {
        let temp_dest = cur_dir.join(format!(".mskey-linux.new.{}", std::process::id()));
        if fs::copy(&src_bin, &temp_dest).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&temp_dest, fs::Permissions::from_mode(0o755));
            }
            if fs::rename(&temp_dest, &cur_exe).is_ok() {
                let notice = fcitx5_update_notice(&src_bin, Path::new("/usr/lib"), &staged.file_path);
                let _ = fs::remove_dir_all(&extract_dir);
                restart_ibus_in_background();
                return Ok(LinuxInstallOutcome {
                    restart_setup: Some(cur_exe),
                    message: format!("Đã cập nhật MS Key v{} (SHA-256 {}...).", staged.version, short_hash),
                    notice,
                });
            }
            let _ = fs::remove_file(&temp_dest);
        }
    }

    let _ = fs::remove_dir_all(&extract_dir);
    if let Some(parent) = staged.file_path.parent() {
        let _ = Command::new("xdg-open").arg(parent).spawn();
    }
    Ok(LinuxInstallOutcome {
        restart_setup: None,
        message: format!(
            "Đã tải và xác thực SHA-256 ({}...) tại:\n{}\n\nThư mục cài đặt cần quyền root; hãy giải nén và chạy install.sh với sudo.",
            short_hash,
            staged.file_path.display()
        ),
        notice: None,
    })
}

fn active_xkb_group(raw: &str) -> usize {
    if setxkbmap_layouts(raw).len() < 2 || is_wayland_session() {
        return 0;
    }
    #[cfg(target_os = "linux")]
    {
        linux_gui::active_x11_group().unwrap_or(0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

fn xkb_layout() -> Option<String> {
    env::var_os("DISPLAY")?;
    let out = Command::new("setxkbmap").arg("-query").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    parse_setxkbmap_group(&raw, active_xkb_group(&raw))
}

fn gnome_layout() -> Option<String> {
    let out = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.input-sources", "mru-sources"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_gnome_mru_xkb(&String::from_utf8_lossy(&out.stdout))
}

fn gnome_source_comes_first(wayland: bool, desktop: &str) -> bool {
    wayland && desktop.to_ascii_lowercase().contains("gnome")
}

fn active_layout(
    gnome_first: bool,
    xkb: impl FnOnce() -> Option<String>,
    gnome: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if gnome_first { gnome().or_else(xkb) } else { xkb().or_else(gnome) }
}

pub fn is_us_keyboard_layout() -> bool {
    let desktop = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let gnome_first = gnome_source_comes_first(is_wayland_session(), &desktop);
    active_layout(gnome_first, xkb_layout, gnome_layout).is_none_or(|layout| is_us_xkb_layout(&layout))
}

#[cfg(target_os = "linux")]
mod linux_gui {
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::raw::{c_char, c_int, c_uint};
    use std::path::Path;
    use std::ptr;
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    use super::{
        CLIPBOARD_TOOL_LIMIT, ClipboardContent, ClipboardKind, InjectedText, ToolOutput,
        classify_clipboard_targets, clipboard_tool, is_wayland_session, original_clipboard,
        read_clipboard_text, run_tool_for_output, write_clipboard_cli_cmd,
    };
    use crate::config_store::{config_dir, detect_active_x11_app};
    use crate::gio_ffi::{cstr, g_source_remove, g_timeout_add};
    use crate::gtk_ffi::*;
    use crate::gtk_helpers::{
        PRIMARY_SELECTION, STANDARD_CLIPBOARD, owns_selection_gtk, read_clipboard_gtk,
        read_selection_targets_gtk, read_selection_text_gtk, write_clipboard_gtk, write_selection_gtk,
    };

    const KEY_TOOL_LIMIT: Duration = CLIPBOARD_TOOL_LIMIT.saturating_mul(2);
    const INJECTOR_RETRY: Duration = Duration::from_secs(60);
    const RESTORE_DELAY_MS: u32 = 95;
    const RESTORE_RETRY_MS: u32 = 1000;
    const RESTORE_RETRIES: u32 = 3;
    const LOCK_EX_NB: c_int = 2 | 4;

    unsafe extern "C" {
        fn flock(fd: c_int, operation: c_int) -> c_int;
        fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    struct PendingRestore {
        clipboard: InjectedText,
        primary: Option<InjectedText>,
        timer: c_uint,
        retries_left: u32,
    }

    struct OsdWidgets {
        win: *mut GtkWidget,
        label: *mut GtkWidget,
        css_loaded: bool,
        timer_id: u32,
    }

    thread_local! {
        static OSD: RefCell<Option<OsdWidgets>> = const { RefCell::new(None) };
        static CARET_HUD: RefCell<Option<OsdWidgets>> = const { RefCell::new(None) };
        static PENDING_RESTORE: RefCell<Option<PendingRestore>> = const { RefCell::new(None) };
        static INJECTOR_RETRY_AT: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    static OSD_CSS_ONCE: OnceLock<()> = OnceLock::new();

    pub fn ensure_gtk_init() -> bool {
        static INIT: OnceLock<bool> = OnceLock::new();
        *INIT.get_or_init(|| unsafe { gtk_init_check(ptr::null_mut(), ptr::null_mut()) != 0 })
    }

    pub fn flush_gtk_events() {
        if !ensure_gtk_init() {
            return;
        }
        unsafe {
            for _ in 0..64 {
                if gtk_events_pending() == 0 {
                    break;
                }
                gtk_main_iteration_do(0);
            }
        }
    }

    pub fn acquire_setup_lock() -> io::Result<Option<File>> {
        acquire_lock_in(&config_dir())
    }

    fn acquire_lock_in(dir: &Path) -> io::Result<Option<File>> {
        std::fs::create_dir_all(dir)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("setup.lock"))?;
        if unsafe { flock(file.as_raw_fd(), LOCK_EX_NB) } == 0 {
            return Ok(Some(file));
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::WouldBlock { Ok(None) } else { Err(err) }
    }

    pub fn active_x11_group() -> Option<usize> {
        const RTLD_NOW: c_int = 2;
        const XKB_USE_CORE_KBD: c_uint = 0x100;
        type OpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut c_void;
        type GetState = unsafe extern "C" fn(*mut c_void, c_uint, *mut c_void) -> c_int;
        type CloseDisplay = unsafe extern "C" fn(*mut c_void) -> c_int;
        unsafe {
            let lib = dlopen(cstr("libX11.so.6").as_ptr(), RTLD_NOW);
            if lib.is_null() {
                return None;
            }
            let open = dlsym(lib, cstr("XOpenDisplay").as_ptr());
            let get_state = dlsym(lib, cstr("XkbGetState").as_ptr());
            let close = dlsym(lib, cstr("XCloseDisplay").as_ptr());
            if open.is_null() || get_state.is_null() || close.is_null() {
                return None;
            }
            let open: OpenDisplay = std::mem::transmute(open);
            let get_state: GetState = std::mem::transmute(get_state);
            let close: CloseDisplay = std::mem::transmute(close);
            let display = open(ptr::null());
            if display.is_null() {
                return None;
            }
            let mut state = [0u16; 32];
            let status = get_state(display, XKB_USE_CORE_KBD, state.as_mut_ptr() as *mut c_void);
            close(display);
            (status == 0).then(|| usize::from(state[0].to_ne_bytes()[0]))
        }
    }

    fn send_key_combo(wtype_args: &[&str], xdotool_combo: &str) -> bool {
        let sent = |bin: &str, args: &[&str]| {
            matches!(run_tool_for_output(clipboard_tool(bin, args), KEY_TOOL_LIMIT), ToolOutput::Done(_))
        };
        if is_wayland_session() {
            if sent("wtype", wtype_args) {
                return true;
            }
            if detect_active_x11_app().is_none() {
                return false;
            }
        }
        sent("xdotool", &["key", "--clearmodifiers", xdotool_combo])
    }

    pub fn trigger_paste_keystroke(shift_insert: bool) -> bool {
        if shift_insert {
            send_key_combo(&["-M", "shift", "-k", "Insert", "-m", "shift"], "shift+Insert")
        } else {
            send_key_combo(&["-M", "ctrl", "v", "-m", "ctrl"], "ctrl+v")
        }
    }

    pub fn trigger_copy_keystroke(terminal_mode: bool) -> bool {
        if terminal_mode {
            send_key_combo(&["-M", "ctrl", "-M", "shift", "c", "-m", "shift", "-m", "ctrl"], "ctrl+shift+c")
        } else {
            send_key_combo(&["-M", "ctrl", "c", "-m", "ctrl"], "ctrl+c")
        }
    }

    pub fn owns_clipboard() -> bool {
        ensure_gtk_init() && owns_selection_gtk(STANDARD_CLIPBOARD)
    }

    pub fn read_clipboard_gtk_safe() -> Option<String> {
        if !ensure_gtk_init() {
            return None;
        }
        let txt = read_clipboard_gtk();
        if txt.is_empty() { None } else { Some(txt) }
    }

    pub fn write_clipboard_gtk_safe(text: &str) -> bool {
        if !ensure_gtk_init() {
            return false;
        }
        let written = write_clipboard_gtk(text);
        flush_gtk_events();
        written
    }

    fn wl_selection_args<'a>(selection: &str, args: &[&'a str]) -> Vec<&'a str> {
        let mut all = args.to_vec();
        if selection == PRIMARY_SELECTION {
            all.push("--primary");
        }
        all
    }

    fn run_wl_paste(selection: &str, args: &[&str]) -> ToolOutput {
        run_tool_for_output(
            clipboard_tool("wl-paste", &wl_selection_args(selection, args)),
            CLIPBOARD_TOOL_LIMIT,
        )
    }

    fn listed_kind(listing: ToolOutput) -> Option<ClipboardKind> {
        match listing {
            ToolOutput::Done(bytes) => {
                Some(classify_clipboard_targets(String::from_utf8_lossy(&bytes).lines()))
            }
            ToolOutput::Failed => Some(ClipboardKind::Empty),
            ToolOutput::Unreadable | ToolOutput::TimedOut => None,
        }
    }

    fn selection_kind(selection: &str) -> Option<ClipboardKind> {
        if is_wayland_session() {
            return listed_kind(run_wl_paste(selection, &["--list-types"]));
        }
        let targets = read_selection_targets_gtk(selection)?;
        Some(classify_clipboard_targets(targets.iter().map(String::as_str)))
    }

    fn selection_text(selection: &str) -> Option<String> {
        if !is_wayland_session() {
            return read_selection_text_gtk(selection);
        }
        match run_wl_paste(selection, &["--no-newline", "--type", "text"]) {
            ToolOutput::Done(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
            _ => None,
        }
    }

    fn selection_content(selection: &str) -> ClipboardContent {
        match selection_kind(selection) {
            None => ClipboardContent::Unreadable,
            Some(ClipboardKind::Empty) => ClipboardContent::Empty,
            Some(ClipboardKind::Other) => ClipboardContent::Other,
            Some(ClipboardKind::Text) => {
                selection_text(selection).map_or(ClipboardContent::Unreadable, ClipboardContent::Text)
            }
        }
    }

    pub fn clipboard_replace_refusal() -> Option<&'static str> {
        let mut kind = selection_kind(STANDARD_CLIPBOARD);
        if kind == Some(ClipboardKind::Empty) && is_wayland_session() {
            let xclip = clipboard_tool("xclip", &["-o", "-selection", "clipboard", "-t", "TARGETS"]);
            kind = listed_kind(run_tool_for_output(xclip, CLIPBOARD_TOOL_LIMIT));
        }
        match kind {
            Some(ClipboardKind::Empty | ClipboardKind::Text) => None,
            Some(ClipboardKind::Other) => Some(
                "Clipboard đang chứa ảnh, tệp, ô bảng tính hoặc dữ liệu khác không phải văn bản thuần, nên MS Key không chuyển mã vùng chọn để tránh làm mất dữ liệu đó. Hãy dán dữ liệu ra nơi khác, chép một đoạn chữ rồi thử lại.",
            ),
            None => Some(
                "Không đọc được clipboard, nên MS Key không chuyển mã vùng chọn để tránh làm mất dữ liệu trong đó. Hãy thử lại sau ít giây.",
            ),
        }
    }

    fn write_selection(selection: &str, text: &str) -> bool {
        if is_wayland_session() {
            write_clipboard_cli_cmd("wl-copy", &wl_selection_args(selection, &[]), text)
        } else {
            write_selection_gtk(selection, text)
        }
    }

    fn restore_selection(selection: &str, saved: &InjectedText) -> bool {
        let ClipboardContent::Text(original) = &saved.original else {
            return true;
        };
        if *original == saved.injected {
            return true;
        }
        match selection_content(selection) {
            ClipboardContent::Text(current) if current == saved.injected => {
                let written = write_selection(selection, original);
                if !written {
                    eprintln!("mskey-linux: cannot restore the {selection} selection after pasting");
                }
                written
            }
            ClipboardContent::Unreadable => false,
            _ => true,
        }
    }

    fn schedule_restore(mut pending: PendingRestore, wait_ms: u32) {
        pending.timer = unsafe { g_timeout_add(wait_ms, Some(restore_clipboard_cb), ptr::null_mut()) };
        PENDING_RESTORE.set(Some(pending));
    }

    fn restore_all(mut pending: PendingRestore) {
        let clipboard_done = restore_selection(STANDARD_CLIPBOARD, &pending.clipboard);
        let primary_done =
            pending.primary.as_ref().is_none_or(|primary| restore_selection(PRIMARY_SELECTION, primary));
        if clipboard_done && primary_done {
            return;
        }
        if pending.retries_left == 0 {
            eprintln!("mskey-linux: gave up restoring the clipboard after pasting");
            return;
        }
        pending.retries_left -= 1;
        schedule_restore(pending, RESTORE_RETRY_MS);
    }

    unsafe extern "C" fn restore_clipboard_cb(_: *mut c_void) -> c_int {
        if let Some(pending) = PENDING_RESTORE.take() {
            restore_all(pending);
        }
        0
    }

    fn put_on_selection(selection: &str, text: &str, original: &ClipboardContent) -> bool {
        matches!(original, ClipboardContent::Text(current) if current == text) || write_selection(selection, text)
    }

    fn keep_last_injected(selection: &str, saved: &mut InjectedText, last: Option<String>) {
        let Some(last) = last else {
            return;
        };
        if !matches!(selection_content(selection), ClipboardContent::Text(now) if now == saved.injected) {
            saved.injected = last;
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum PasteRefusal {
        CallerCommits,
        TextWouldBeLost,
    }

    pub fn apply_clipboard_paste_linux(text: &str, shift_insert: bool, delay_ms: u32) -> bool {
        paste_text(text, shift_insert, delay_ms, PasteRefusal::TextWouldBeLost)
    }

    pub fn try_clipboard_paste_linux(text: &str, shift_insert: bool, delay_ms: u32) -> bool {
        paste_text(text, shift_insert, delay_ms, PasteRefusal::CallerCommits)
    }

    fn paste_text(text: &str, shift_insert: bool, delay_ms: u32, refusal: PasteRefusal) -> bool {
        let may_refuse = refusal == PasteRefusal::CallerCommits;
        if may_refuse && INJECTOR_RETRY_AT.get().is_some_and(|at| Instant::now() < at) {
            return false;
        }
        if !is_wayland_session() && !ensure_gtk_init() {
            return false;
        }
        let pending = PENDING_RESTORE.take();
        if let Some(pending) = &pending {
            unsafe { g_source_remove(pending.timer) };
        }
        let last_clipboard = pending.as_ref().map(|pending| &pending.clipboard);
        let clipboard_now = selection_content(STANDARD_CLIPBOARD);
        let mut original = original_clipboard(last_clipboard, clipboard_now.clone());
        let unsaved = |content: &ClipboardContent| {
            matches!(content, ClipboardContent::Other | ClipboardContent::Unreadable)
        };
        if unsaved(&original) {
            if may_refuse {
                if let Some(pending) = pending {
                    schedule_restore(pending, RESTORE_DELAY_MS);
                }
                return false;
            }
            if unsaved(&clipboard_now)
                && let Some(text) = read_clipboard_text().filter(|text| !text.is_empty())
            {
                original = original_clipboard(last_clipboard, ClipboardContent::Text(text));
            }
        }
        let clipboard = InjectedText { injected: text.to_string(), original };
        let last_injected = last_clipboard.map(|last| last.injected.clone());
        let last_primary = pending.and_then(|pending| pending.primary);
        let last_injected_primary = last_primary.as_ref().map(|last| last.injected.clone());
        let primary_now = shift_insert.then(|| selection_content(PRIMARY_SELECTION));
        let primary = match &primary_now {
            Some(now) => Some(InjectedText {
                injected: text.to_string(),
                original: original_clipboard(last_primary.as_ref(), now.clone()),
            }),
            None => last_primary,
        };
        let mut pending = PendingRestore { clipboard, primary, timer: 0, retries_left: RESTORE_RETRIES };
        let written = put_on_selection(STANDARD_CLIPBOARD, text, &clipboard_now)
            && primary_now.is_none_or(|now| put_on_selection(PRIMARY_SELECTION, text, &now));
        if !written {
            eprintln!("mskey-linux: cannot put the text to paste on the clipboard");
            keep_last_injected(STANDARD_CLIPBOARD, &mut pending.clipboard, last_injected);
            if let Some(primary) = &mut pending.primary {
                keep_last_injected(PRIMARY_SELECTION, primary, last_injected_primary);
            }
            restore_all(pending);
            return false;
        }
        if !trigger_paste_keystroke(shift_insert) {
            eprintln!("mskey-linux: no working paste tool (wtype or xdotool)");
            INJECTOR_RETRY_AT.set(Some(Instant::now() + INJECTOR_RETRY));
            restore_all(pending);
            return false;
        }
        schedule_restore(pending, RESTORE_DELAY_MS + delay_ms.min(500));
        true
    }

    fn hide_popup(cell_ref: &'static std::thread::LocalKey<RefCell<Option<OsdWidgets>>>) {
        cell_ref.with(|cell| {
            if let Some(ref mut w) = *cell.borrow_mut() {
                if w.timer_id != 0 {
                    unsafe {
                        g_source_remove(w.timer_id);
                    }
                    w.timer_id = 0;
                }
                unsafe {
                    gtk_widget_hide(w.win);
                }
            }
        });
    }

    unsafe extern "C" fn hide_osd_cb(_: *mut c_void) -> c_int {
        OSD.with(|cell| {
            if let Some(ref mut osd) = *cell.borrow_mut() {
                osd.timer_id = 0;
                unsafe {
                    gtk_widget_hide(osd.win);
                }
            }
        });
        0
    }

    unsafe extern "C" fn hide_caret_hud_cb(_: *mut c_void) -> c_int {
        CARET_HUD.with(|cell| {
            if let Some(ref mut hud) = *cell.borrow_mut() {
                hud.timer_id = 0;
                unsafe {
                    gtk_widget_hide(hud.win);
                }
            }
        });
        0
    }

    fn ensure_osd_css_loaded() {
        OSD_CSS_ONCE.get_or_init(|| unsafe {
            let css = gtk_css_provider_new();
            let rules = "window.mskey-osd { border-radius: 10px; border: 1px solid #0e7490; background: #0f172a; }
                         window.mskey-osd.osd-en { border-color: #d97706; background: #1e293b; }
                         .mskey-osd-text { font-weight: 700; font-size: 13px; color: #f8fafc; padding: 2px 8px; }
                         window.mskey-caret-hud { border-radius: 6px; border: 1px solid #0e7490; background: #0f172a; }
                         window.mskey-caret-hud.osd-en { border-color: #d97706; background: #1e293b; }
                         .mskey-caret-hud-text { font-weight: 700; font-size: 11px; color: #f8fafc; padding: 1px 5px; }";
            let rc = cstr(rules);
            gtk_css_provider_load_from_data(css, rc.as_ptr(), -1, ptr::null_mut());
            let screen = gdk_screen_get_default();
            if !screen.is_null() {
                gtk_style_context_add_provider_for_screen(
                    screen,
                    css,
                    GTK_STYLE_PROVIDER_PRIORITY_APPLICATION + 10,
                );
            }
        });
    }

    fn init_popup_window(
        width: c_int,
        height: c_int,
        border: u32,
        win_class: &str,
        text_class: &str,
        initial_text: &str,
    ) -> OsdWidgets {
        unsafe {
            let win = gtk_window_new(GTK_WINDOW_POPUP);
            gtk_window_set_decorated(win, 0);
            gtk_window_set_keep_above(win, 1);
            gtk_window_set_accept_focus(win, 0);
            gtk_window_set_skip_taskbar_hint(win, 1);
            gtk_window_set_skip_pager_hint(win, 1);
            gtk_window_set_default_size(win, width, height);
            gtk_container_set_border_width(win, border);
            let ctx = gtk_widget_get_style_context(win);
            gtk_style_context_add_class(ctx, cstr(win_class).as_ptr());

            let lbl = gtk_label_new(cstr(initial_text).as_ptr());
            gtk_label_set_xalign(lbl, 0.5);
            let lctx = gtk_widget_get_style_context(lbl);
            gtk_style_context_add_class(lctx, cstr(text_class).as_ptr());
            gtk_container_add(win, lbl);

            ensure_osd_css_loaded();
            OsdWidgets {
                win,
                label: lbl,
                css_loaded: true,
                timer_id: 0,
            }
        }
    }

    struct PopupSpec {
        width: i32,
        height: i32,
        y_offset: i32,
        fallback_right_margin: i32,
        fallback_y: i32,
        duration_ms: u32,
    }

    fn show_popup_pill(
        cell_ref: &'static std::thread::LocalKey<RefCell<Option<OsdWidgets>>>,
        init_fn: fn() -> OsdWidgets,
        text: &str,
        vietnamese: bool,
        anchor: Option<(i32, i32)>,
        spec: &PopupSpec,
        hide_cb: unsafe extern "C" fn(*mut c_void) -> c_int,
    ) {
        if !ensure_gtk_init() {
            return;
        }
        cell_ref.with(|cell| {
            let mut opt = cell.borrow_mut();
            if opt.is_none() {
                *opt = Some(init_fn());
            }
            if let Some(ref mut w) = *opt {
                if w.timer_id != 0 {
                    unsafe {
                        g_source_remove(w.timer_id);
                    }
                    w.timer_id = 0;
                }
                unsafe {
                    let _ = w.css_loaded;
                    gtk_label_set_text(w.label, cstr(text).as_ptr());
                    let ctx = gtk_widget_get_style_context(w.win);
                    let cls = cstr("osd-en");
                    if vietnamese {
                        gtk_style_context_remove_class(ctx, cls.as_ptr());
                    } else {
                        gtk_style_context_add_class(ctx, cls.as_ptr());
                    }
                    let screen = gdk_screen_get_default();
                    let sw = if !screen.is_null() {
                        gdk_screen_get_width(screen)
                    } else {
                        1280
                    };
                    let sh = if !screen.is_null() {
                        gdk_screen_get_height(screen)
                    } else {
                        800
                    };
                    let max_x = (sw - spec.width - 12).max(16);
                    let max_y = (sh - spec.height - 16).max(16);
                    let (x, y) = match anchor {
                        Some((ax, ay)) if ax > 0 || ay > 0 => {
                            let target_y = if spec.y_offset < 0 && ay + spec.y_offset < 12 {
                                ay + 24
                            } else {
                                ay + spec.y_offset
                            };
                            ((ax + 8).clamp(16, max_x), target_y.clamp(12, max_y))
                        }
                        _ => ((sw - spec.fallback_right_margin).max(24), spec.fallback_y),
                    };
                    gtk_window_move(w.win, x, y);
                    gtk_widget_show_all(w.win);
                    w.timer_id = g_timeout_add(spec.duration_ms, Some(hide_cb), ptr::null_mut());
                }
            }
        });
    }

    fn init_osd_window() -> OsdWidgets {
        init_popup_window(168, 38, 8, "mskey-osd", "mskey-osd-text", "V  |  Tiếng Việt")
    }

    fn init_caret_hud_window() -> OsdWidgets {
        init_popup_window(30, 22, 2, "mskey-caret-hud", "mskey-caret-hud-text", "V")
    }

    pub fn show_linux_switch_osd(vietnamese: bool, anchor: Option<(i32, i32)>) {
        let text = if vietnamese {
            "V  |  Tiếng Việt"
        } else {
            "E  |  English"
        };
        let spec = PopupSpec {
            width: 188,
            height: 44,
            y_offset: 28,
            fallback_right_margin: 196,
            fallback_y: 48,
            duration_ms: 950,
        };
        show_popup_pill(&OSD, init_osd_window, text, vietnamese, anchor, &spec, hide_osd_cb);
    }

    pub fn show_linux_caret_hud(vietnamese: bool, anchor: Option<(i32, i32)>) {
        let text = if vietnamese { "V" } else { "E" };
        let spec = PopupSpec {
            width: 34,
            height: 26,
            y_offset: -28,
            fallback_right_margin: 64,
            fallback_y: 24,
            duration_ms: 1500,
        };
        show_popup_pill(
            &CARET_HUD,
            init_caret_hud_window,
            text,
            vietnamese,
            anchor,
            &spec,
            hide_caret_hud_cb,
        );
    }

    pub fn hide_linux_caret_hud() {
        hide_popup(&CARET_HUD);
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        #[test]
        fn a_busy_lock_and_a_broken_folder_are_told_apart() {
            let dir = std::env::temp_dir().join(format!("mskey-lock-test-{}", std::process::id()));
            let held = acquire_lock_in(&dir).unwrap();
            assert!(held.is_some());
            assert!(acquire_lock_in(&dir).unwrap().is_none());
            drop(held);
            let is_free_again = (0..200).any(|_| {
                let is_free = acquire_lock_in(&dir).unwrap().is_some();
                if !is_free {
                    std::thread::sleep(Duration::from_millis(10));
                }
                is_free
            });
            assert!(is_free_again);
            let file = dir.join("setup.lock");
            assert!(acquire_lock_in(&file).is_err());
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::remove_dir(&dir);
        }

        const PASTE_SANDBOX: &str = "MSKEY_TEST_PASTE_SANDBOX";

        fn saved(injected: &str, original: ClipboardContent) -> InjectedText {
            InjectedText { injected: injected.into(), original }
        }

        fn arm(original: ClipboardContent) {
            let pending = PendingRestore {
                clipboard: saved("â", original),
                primary: Some(saved("â", ClipboardContent::Text("bôi đen".into()))),
                timer: 0,
                retries_left: RESTORE_RETRIES,
            };
            schedule_restore(pending, 60_000);
        }

        fn held_original() -> Option<ClipboardContent> {
            PENDING_RESTORE.with_borrow(|slot| slot.as_ref().map(|pending| pending.clipboard.original.clone()))
        }

        fn fire_restore() {
            unsafe { restore_clipboard_cb(ptr::null_mut()) };
        }

        fn write_fake_tools(dir: &Path) {
            let pick = "name=clipboard; for arg in \"$@\"; do [ \"$arg\" = --primary ] && name=primary; done\n";
            let paste = "[ -e \"$DIR/slow\" ] && exec sleep 60\n\
                         if [ \"$1\" = --list-types ]; then\n\
                         [ $name = clipboard ] && [ -e \"$DIR/image\" ] && echo image/png && exit 0\n\
                         echo text/plain; exit 0\nfi\ncat \"$DIR/$name\"\n";
            let copy = "[ -e \"$DIR/refuse\" ] && exit 1\ncat > \"$DIR/$name\"\n";
            for (tool, body) in [("wl-paste", paste), ("wl-copy", copy), ("wtype", "exit 0\n")] {
                let path = dir.join(tool);
                std::fs::write(&path, format!("#!/bin/sh\nPATH=/usr/bin:/bin\nDIR='{}'\n{pick}{body}", dir.display())).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }

        fn keep_from_starting(tool: &Path) -> std::fs::File {
            std::fs::OpenOptions::new().append(true).open(tool).unwrap()
        }

        fn check_pastes_with_fake_tools(dir: &Path) {
            write_fake_tools(dir);
            let wl_paste = dir.join("wl-paste");
            let (clip, primary) = (dir.join("clipboard"), dir.join("primary"));
            let (slow, image) = (dir.join("slow"), dir.join("image"));
            let read = |path: &Path| std::fs::read_to_string(path).unwrap();
            let paragraph = ClipboardContent::Text("đoạn văn".into());
            std::fs::write(&clip, "â").unwrap();
            std::fs::write(&primary, "â").unwrap();

            arm(paragraph.clone());
            std::fs::write(&slow, "").unwrap();
            assert!(try_clipboard_paste_linux("ê", false, 0));
            assert_eq!(read(&clip), "ê");
            assert_eq!(held_original(), Some(paragraph.clone()));

            fire_restore();
            assert_eq!(held_original(), Some(paragraph.clone()));
            std::fs::remove_file(&slow).unwrap();
            fire_restore();
            assert_eq!(held_original(), None);
            assert_eq!(read(&clip), "đoạn văn");
            assert_eq!(read(&primary), "bôi đen");

            std::fs::write(&primary, "â").unwrap();
            std::fs::write(&image, "").unwrap();
            arm(paragraph.clone());
            assert!(!try_clipboard_paste_linux("ê", false, 0));
            assert_eq!(held_original(), Some(paragraph));
            fire_restore();
            assert_eq!(held_original(), None);
            assert_eq!(read(&clip), "đoạn văn");
            assert_eq!(read(&primary), "bôi đen");
            std::fs::remove_file(&image).unwrap();

            let busy = keep_from_starting(&wl_paste);
            assert_eq!(run_wl_paste(STANDARD_CLIPBOARD, &["--list-types"]), ToolOutput::Unreadable);
            assert!(clipboard_replace_refusal().is_some_and(|reason| reason.contains("Không đọc được")));
            assert!(!try_clipboard_paste_linux("ê", false, 0));
            assert_eq!(held_original(), None);
            assert_eq!(read(&clip), "đoạn văn");

            std::fs::write(&clip, "â").unwrap();
            let paragraph = ClipboardContent::Text("đoạn văn".into());
            arm(paragraph.clone());
            assert!(try_clipboard_paste_linux("ê", false, 0));
            assert_eq!(read(&clip), "ê");
            assert_eq!(held_original(), Some(paragraph.clone()));
            fire_restore();
            assert_eq!(held_original(), Some(paragraph));
            drop(busy);
            fire_restore();
            assert_eq!(held_original(), None);
            assert_eq!(read(&clip), "đoạn văn");

            let busy = keep_from_starting(&wl_paste);
            arm(ClipboardContent::Text("đoạn văn".into()));
            for _ in 0..=RESTORE_RETRIES {
                assert!(held_original().is_some());
                fire_restore();
            }
            assert_eq!(held_original(), None);
            drop(busy);

            let refuse = dir.join("refuse");
            for shift_insert in [false, true] {
                std::fs::write(&clip, "â").unwrap();
                std::fs::write(&primary, "â").unwrap();
                std::fs::write(&refuse, "").unwrap();
                let paragraph = ClipboardContent::Text("đoạn văn".into());
                arm(paragraph.clone());
                assert!(!try_clipboard_paste_linux("ê", shift_insert, 0));
                assert_eq!(held_original(), Some(paragraph));
                std::fs::remove_file(&refuse).unwrap();
                fire_restore();
                assert_eq!(held_original(), None);
                assert_eq!(read(&clip), "đoạn văn");
                assert_eq!(read(&primary), "bôi đen");
            }

            std::fs::set_permissions(&wl_paste, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(selection_content(STANDARD_CLIPBOARD), ClipboardContent::Unreadable);
            std::fs::remove_file(&wl_paste).unwrap();
            assert_eq!(selection_content(STANDARD_CLIPBOARD), ClipboardContent::Empty);
        }

        #[test]
        fn a_slow_or_refused_probe_keeps_the_saved_clipboard() {
            if let Some(dir) = std::env::var_os(PASTE_SANDBOX) {
                check_pastes_with_fake_tools(Path::new(&dir));
                return;
            }
            let dir = std::env::temp_dir().join(format!("mskey-paste-test-{}", std::process::id()));
            let locked = dir.join("locked");
            std::fs::create_dir_all(&locked).unwrap();
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["a_slow_or_refused_probe_keeps_the_saved_clipboard", "--nocapture"])
                .env(PASTE_SANDBOX, &dir)
                .env("WAYLAND_DISPLAY", "mskey-test-no-such-display")
                .env("PATH", format!("{}:{}", dir.display(), locked.display()))
                .output()
                .unwrap();
            for name in ["wl-paste", "wl-copy", "wtype", "clipboard", "primary", "slow", "image", "refuse"] {
                let _ = std::fs::remove_file(dir.join(name));
            }
            let _ = std::fs::remove_dir(&locked);
            let _ = std::fs::remove_dir(&dir);
            let log = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.status.success() && log.contains("1 passed"), "{log}");
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux_gui::{
    acquire_setup_lock, apply_clipboard_paste_linux, clipboard_replace_refusal, ensure_gtk_init, flush_gtk_events,
    hide_linux_caret_hud, show_linux_caret_hud, show_linux_switch_osd, trigger_copy_keystroke,
    try_clipboard_paste_linux,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> ClipboardContent {
        ClipboardContent::Text(value.to_string())
    }

    fn entry(shortcut: &str, expansion: &str, enabled: bool) -> MacroEntry {
        MacroEntry { shortcut: shortcut.into(), expansion: expansion.into(), enabled }
    }

    fn customised() -> Config {
        let mut config = Config {
            modern_tone: false,
            send_delay_ms: 7,
            macros: vec![entry("vn", "Việt Nam", true)],
            user_dict_words: vec!["deskflow".into()],
            sync_config_path: "/home/minh/sync.json".into(),
            ..Config::default()
        };
        config.custom_keymap.acute = '9';
        config
    }

    #[test]
    fn current_terminals_are_recognised() {
        for app in ["org.gnome.Ptyxis", "ptyxis", "org.gnome.Console", "kgx", "com.mitchellh.ghostty", "org.gnome.Terminal"] {
            assert!(is_terminal_app(app), "{app}");
        }
        for app in ["org.gnome.Nautilus", "firefox", "code"] {
            assert!(!is_terminal_app(app), "{app}");
        }
    }

    #[test]
    fn the_active_group_selects_the_layout() {
        let raw = "rules: evdev\nmodel: pc105\nlayout: us,ru(phonetic)\nvariant: ,\n";
        assert_eq!(parse_setxkbmap_group(raw, 0).as_deref(), Some("us"));
        assert_eq!(parse_setxkbmap_group(raw, 1).as_deref(), Some("ru"));
        assert_eq!(parse_setxkbmap_group(raw, 5).as_deref(), Some("us"));
        assert_eq!(parse_setxkbmap_group("layout: \n", 0), None);
    }

    #[test]
    fn a_second_paste_keeps_the_first_original() {
        let first = InjectedText { injected: "â".into(), original: text("đoạn văn") };
        assert_eq!(original_clipboard(Some(&first), text("â")), text("đoạn văn"));
        assert_eq!(original_clipboard(Some(&first), text("vừa chép")), text("vừa chép"));
        assert_eq!(original_clipboard(Some(&first), ClipboardContent::Other), ClipboardContent::Other);
        assert_eq!(original_clipboard(Some(&first), ClipboardContent::Unreadable), text("đoạn văn"));
        assert_eq!(original_clipboard(None, ClipboardContent::Unreadable), ClipboardContent::Unreadable);
        assert_eq!(original_clipboard(None, text("x")), text("x"));
    }

    #[test]
    fn pictures_and_files_are_not_text() {
        assert_eq!(classify_clipboard_targets(["TARGETS", "TIMESTAMP"]), ClipboardKind::Empty);
        assert_eq!(classify_clipboard_targets(["TARGETS", "UTF8_STRING"]), ClipboardKind::Text);
        assert_eq!(classify_clipboard_targets(["text/html", "text/plain"]), ClipboardKind::Text);
        assert_eq!(classify_clipboard_targets(["TARGETS", "image/png"]), ClipboardKind::Other);
        assert_eq!(classify_clipboard_targets(["text/plain", "text/uri-list"]), ClipboardKind::Other);
        assert_eq!(classify_clipboard_targets(["UTF8_STRING", "text/plain", "image/png"]), ClipboardKind::Other);
        assert_eq!(classify_clipboard_targets(["application/pdf"]), ClipboardKind::Other);
    }

    #[test]
    fn text_files_are_decoded_or_refused() {
        assert_eq!(decode_text_bytes("\u{FEFF}tiếng".as_bytes()).unwrap(), "tiếng");
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend("tiếng".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(decode_text_bytes(&utf16).unwrap(), "tiếng");
        assert!(decode_text_bytes(b"a\0b\0").is_err());
        assert!(decode_text_bytes(&[0xC3, 0x28]).is_err());
        assert_eq!(decode_text_bytes(b"").unwrap(), "");
    }

    #[test]
    fn a_stale_window_only_writes_what_it_changed() {
        let base = Config::default();
        let edited = Config { beep_on_switch: !base.beep_on_switch, ..base.clone() };
        let latest = Config {
            vietnamese_enabled: !base.vietnamese_enabled,
            input_method: mskey_core::InputMethod::Vni,
            ..base.clone()
        };
        let merged = merge_config_changes(&base, &edited, &latest);
        assert_eq!(merged, Config { beep_on_switch: edited.beep_on_switch, ..latest });
    }

    #[test]
    fn an_unrelated_json_file_is_refused() {
        let current = customised();
        assert!(import_json_over(&current, r#"{"name":"demo","version":"1.0"}"#).is_err());
        assert!(import_json_over(&current, "[]").is_err());
        assert!(import_json_over(&current, "{}").is_err());
        assert!(import_json_over(&current, r#"{"theme":"One Dark Pro"}"#).is_err());
    }

    #[test]
    fn a_json_backup_keeps_this_machines_sync_file_and_user_data() {
        let current = customised();
        let backup = Config {
            sync_config_path: "D:\\Sync\\mskey.json".into(),
            macros: vec![entry("hn", "Hà Nội", true)],
            beep_on_switch: true,
            ..Config::default()
        };
        let (next, lossy) = import_json_over(&current, &backup.to_json_pretty().unwrap()).unwrap();
        assert!(!lossy);
        assert_eq!(next.sync_config_path, current.sync_config_path);
        assert!(next.beep_on_switch && next.modern_tone);
        assert_eq!(next.macros.len(), 2);
        assert_eq!(next.user_dict_words, current.user_dict_words);
        let (partial, _) = import_json_over(&current, r#"{"beep_on_switch":true}"#).unwrap();
        assert_eq!(partial, Config { beep_on_switch: true, ..current });
    }

    #[test]
    fn an_evkey_file_changes_only_what_it_contains() {
        let mut current = customised();
        current.input_method = mskey_core::InputMethod::Vni;
        current.spelling_check = false;
        let raw = "[setting]\nType=1\nSCheck=1\nUnknown=5\n[macro]\nhn:Hà Nội\n";
        let next = import_evkey_over(&current, raw).unwrap();
        assert_eq!(next.input_method, mskey_core::InputMethod::Telex);
        assert!(next.spelling_check);
        assert!(!next.modern_tone);
        assert_eq!(next.custom_keymap, current.custom_keymap);
        assert_eq!(next.send_delay_ms, 7);
        assert_eq!(next.sync_config_path, current.sync_config_path);
        assert_eq!(next.macros.len(), 2);
        assert!(import_evkey_over(&current, "ghi chú của tôi\nmua = sữa\n").is_err());
    }

    #[test]
    fn every_known_evkey_setting_is_detected() {
        for key in ["Lang", "Type", "Codec", "SModern", "SCheck", "ThemeColor", "SKey", "AutoStart"] {
            assert_eq!(evkey_fields_of(key).len(), 1, "{key}");
        }
        assert!(evkey_fields_of("Nope").is_empty());
    }

    #[test]
    fn importing_macros_does_not_switch_disabled_ones_on() {
        let mut macros = vec![entry("vn", "cũ", false), entry("hn", "Hà Nội", true)];
        let imported = vec![entry("VN", "mới", true), entry("sg", "Sài Gòn", true)];
        assert!(merge_imported_macros(&mut macros, imported).is_empty());
        assert_eq!(
            macros,
            vec![entry("vn", "mới", false), entry("hn", "Hà Nội", true), entry("sg", "Sài Gòn", true)]
        );
    }

    #[test]
    fn a_shortcut_that_can_never_expand_is_refused() {
        let mut macros = vec![entry("Đc", "cũ", false), entry("@@", "cũ", false)];
        assert_eq!(store_macro(&mut macros, "a@b", "x".into()), Err('@'));
        assert_eq!(store_macro(&mut macros, "a b", "x".into()), Err(' '));
        assert_eq!(macros.len(), 2);
        assert_eq!(store_macro(&mut macros, "đc", "địa chỉ".into()), Ok(()));
        assert_eq!(store_macro(&mut macros, "@@", "mới".into()), Ok(()));
        assert_eq!(macros, [entry("Đc", "địa chỉ", true), entry("@@", "mới", true)]);
        assert_eq!(store_macro(&mut macros, "dc1", "x".into()), Ok(()));
        assert_eq!(macros.len(), 3);
        assert!(refused_shortcut_message(' ').contains("chứa khoảng trắng,"));
        assert!(refused_shortcut_message('@').contains("chứa “@”,"));
    }

    #[test]
    fn imported_shortcuts_with_a_delimiter_are_skipped_and_listed() {
        let mut macros = vec![entry("@@", "cũ", true)];
        let imported = vec![entry("@@", "mới", true), entry("thêm", "x", true), entry("a@b", "x", true)];
        let refused = merge_imported_macros(&mut macros, imported);
        assert_eq!(refused, ["a@b"]);
        assert_eq!(macros, [entry("@@", "mới", true), entry("thêm", "x", true)]);
        let message = macro_import_message(3, &refused);
        assert!(message.starts_with("Đã nhập 2 mục") && message.contains("bỏ qua 1 mục"), "{message}");
        assert!(message.ends_with("\n\na@b"), "{message}");
        assert_eq!(macro_import_message(3, &[]), "Đã nhập 3 mục gõ tắt.");
        let many: Vec<String> = (0..12).map(|n| format!("k {n}")).collect();
        let message = macro_import_message(12, &many);
        assert!(message.contains("k 9") && !message.contains("k 10"), "{message}");
        assert!(message.ends_with("… và 2 mục khác"), "{message}");
    }

    #[test]
    fn a_real_backslash_survives_the_macro_editor() {
        for expansion in [
            "D:\\nhansu\\bangluong",
            "C:\\reports\\2026",
            "\\\\server\\nas",
            "dòng 1\ndòng 2",
            "cuối\\",
        ] {
            assert_eq!(expansion_from_entry_text(&expansion_to_entry_text(expansion)), expansion);
        }
        assert_eq!(expansion_from_entry_text("a\\nb"), "a\nb");
        assert_eq!(expansion_from_entry_text("D:\\data"), "D:\\data");
        assert_eq!(expansion_from_entry_text("C:\\reports\\2026"), "C:\\reports\\2026");
        assert_eq!(expansion_from_entry_text("C:\\new"), "C:\new");
        assert_eq!(expansion_from_entry_text("C:\\\\new"), "C:\\new");
        assert_eq!(expansion_to_entry_text("a\r\nb\rc\nd"), "a\\nb\\nc\\nd");
    }

    #[test]
    fn the_gnome_source_decides_the_layout_on_wayland_only() {
        assert!(gnome_source_comes_first(true, "ubuntu:GNOME"));
        assert!(!gnome_source_comes_first(false, "ubuntu:GNOME"));
        assert!(!gnome_source_comes_first(true, "KDE"));
        let layout = |name: &str| Some(name.to_string());
        assert_eq!(active_layout(true, || layout("us"), || layout("fr")).as_deref(), Some("fr"));
        assert_eq!(active_layout(true, || layout("us"), || None).as_deref(), Some("us"));
        assert_eq!(active_layout(false, || layout("us"), || layout("fr")).as_deref(), Some("us"));
        assert_eq!(active_layout(false, || None, || layout("fr")).as_deref(), Some("fr"));
        assert_eq!(active_layout(true, || None, || None), None);
    }

    #[test]
    fn only_a_newer_release_is_announced() {
        let info = ReleaseInfo {
            tag_name: "v9.9.9".into(),
            version: "9.9.9".into(),
            html_url: String::new(),
            body: String::new(),
            assets: Vec::new(),
        };
        assert!(new_release_notice("0.2.0", &info).unwrap().contains("v9.9.9"));
        assert!(new_release_notice("9.9.9", &info).is_none());
    }
}

#[cfg(all(test, unix))]
mod installer_tests {
    use super::*;

    fn shell(script: &str) -> Command {
        clipboard_tool("sh", &["-c", script])
    }

    #[test]
    fn a_hung_clipboard_tool_is_stopped() {
        let started = Instant::now();
        let limit = Duration::from_millis(150);
        assert_eq!(run_tool_for_output(shell("exec sleep 30"), limit), ToolOutput::TimedOut);
        assert_eq!(run_tool_for_output(shell("sleep 3 & exit 0"), limit), ToolOutput::TimedOut);
        assert!(!write_tool_input(shell("exec sleep 30"), &"x".repeat(200_000), limit));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_failing_tool_is_not_taken_for_success() {
        let limit = Duration::from_secs(5);
        assert_eq!(run_tool_for_output(shell("echo hi; exit 1"), limit), ToolOutput::Failed);
        assert_eq!(run_tool_for_output(shell("printf hi"), limit), ToolOutput::Done(b"hi".to_vec()));
        assert_eq!(run_tool_for_output(Command::new("mskey-no-such-tool"), limit), ToolOutput::Failed);
        assert!(!write_tool_input(shell("cat >/dev/null; exit 3"), "x", limit));
        assert!(write_tool_input(shell("cat >/dev/null"), &"x".repeat(200_000), limit));
    }

    #[test]
    fn a_missing_installer_leaves_no_log_behind() {
        let prefix = format!("mskey-missing-{}", std::process::id());
        assert!(run_logged(Command::new("mskey-no-such-tool"), Duration::from_secs(1), &prefix).is_err());
        let left = fs::read_dir(env::temp_dir())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
            .count();
        assert_eq!(left, 0);
    }

    #[test]
    fn an_old_fcitx5_addon_is_mentioned_after_a_tarball_update() {
        let root = create_private_work_dir("mskey-fcitx-test").unwrap();
        let lib = root.join("lib");
        let addon_dir = lib.join("x86_64-linux-gnu/fcitx5");
        let payload = root.join("pkg/fcitx5/usr");
        let bin = root.join("pkg/mskey-linux");
        fs::create_dir_all(&addon_dir).unwrap();
        fs::create_dir_all(&payload).unwrap();
        let package = Path::new("/home/minh/Downloads/MSKey.tar.gz");
        assert!(fcitx5_update_notice(&bin, &lib, package).is_none());
        fs::write(addon_dir.join("mskey.so"), b"").unwrap();
        assert!(fcitx5_update_notice(&bin, &lib, package).unwrap().contains("install.sh"));
        assert!(fcitx5_update_notice(&root.join("other/mskey-linux"), &lib, package).is_none());
        let _ = fs::remove_dir_all(&root);
    }

    fn fake(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script, "fake-pkexec"]);
        command
    }

    #[test]
    fn a_successful_helper_reports_the_new_version() {
        let out = install_with_helper_command("9.9.9", fake("exit 0"), Duration::from_secs(5)).unwrap();
        assert!(out.message.contains("v9.9.9"));
    }

    #[test]
    fn a_hung_helper_is_stopped_at_the_limit() {
        let started = Instant::now();
        let err = install_with_helper_command("9.9.9", fake("sleep 30"), Duration::from_millis(400)).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(err.contains("quá"));
    }

    #[test]
    fn a_failed_helper_shows_its_last_message() {
        let err = install_with_helper_command("9.9.9", fake("echo 'W: noise' >&2; echo 'Sai mã SHA-256' >&2; exit 6"), Duration::from_secs(5)).unwrap_err();
        assert!(err.contains("mã 6"));
        assert!(err.contains("Sai mã SHA-256"));
    }

    #[test]
    fn a_refused_authorization_is_explained() {
        let err = install_with_helper_command("9.9.9", fake("exit 126"), Duration::from_secs(5)).unwrap_err();
        assert!(err.contains("huỷ"));
    }

    #[test]
    fn a_replaced_binary_path_drops_the_deleted_marker() {
        use crate::config_store::strip_deleted_marker;
        assert_eq!(
            strip_deleted_marker(PathBuf::from("/usr/bin/mskey-linux (deleted)")),
            PathBuf::from("/usr/bin/mskey-linux")
        );
        assert_eq!(
            strip_deleted_marker(PathBuf::from("/usr/bin/mskey-linux")),
            PathBuf::from("/usr/bin/mskey-linux")
        );
        assert_eq!(strip_deleted_marker(PathBuf::from(" (deleted)")), PathBuf::from(" (deleted)"));
    }

    #[test]
    fn work_directories_are_new_and_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let first = create_private_work_dir("mskey-extract-test").unwrap();
        let second = create_private_work_dir("mskey-extract-test").unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::metadata(&first).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(fs::DirBuilder::new().create(&first).is_err());
        let _ = fs::remove_dir(&first);
        let _ = fs::remove_dir(&second);
    }

    #[test]
    fn update_logs_never_reuse_an_existing_file() {
        use std::os::unix::fs::PermissionsExt;
        let (path, file) = create_private_log_file("mskey-update-test").unwrap();
        drop(file);
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(fs::OpenOptions::new().write(true).create_new(true).open(&path).is_err());
        let (other, _) = create_private_log_file("mskey-update-test").unwrap();
        assert_ne!(path, other);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&other);
    }
}
