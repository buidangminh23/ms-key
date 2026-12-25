use std::fs;
use std::path::Path;
use std::process::Command;

use mskey_core::Config;
use serde_json::{Map, Value};
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetClientRect, GetParent, GetWindowRect};

use crate::dialog_helpers::read_window_text;
use crate::platform::{config_file_path, save_config, sync_startup_setting_in_background};
use crate::platform_extra::{browse_file_dialog, export_config_json, import_config_json, make_win_filter};
use crate::state::with_state;
use crate::trace_win::warn;

const NOT_A_CONFIG: &str = "Tệp này không phải cấu hình MS Key.";
const NOT_AN_EVKEY_TREE: &str = "Tệp này không phải setting.tree của EVKey.";
const NOT_UTF8: &str = "Tệp này không phải văn bản UTF-8. Hãy lưu lại tệp ở dạng UTF-8 rồi thử lại.";

pub fn edit_config(change: impl FnOnce(&mut Config) -> bool) -> Option<Config> {
    let edited = with_state(|st| {
        let mut cfg = st.engine.config().clone();
        change(&mut cfg).then(|| {
            st.engine.update_config(cfg.clone());
            cfg
        })
    })?;
    save_config();
    Some(edited)
}

fn swap_derived_config<E>(derive: impl Fn(&Config) -> Result<Config, E>) -> Result<(Config, Config), E> {
    loop {
        let before = with_state(|st| st.engine.config().clone());
        let after = derive(&before)?;
        if with_state(|st| st.swap_config(&before, &after)) {
            return Ok((before, after));
        }
    }
}

pub fn rebuild_config<E>(derive: impl Fn(&Config) -> Result<Config, E>) -> Result<Config, E> {
    let (before, after) = swap_derived_config(derive)?;
    finish_config_change(&before, &after);
    Ok(after)
}

pub fn replace_config(before: &Config, next: &Config) -> bool {
    let replaced = with_state(|st| st.swap_config(before, next));
    if replaced {
        finish_config_change(before, next);
    }
    replaced
}

fn finish_config_change(before: &Config, after: &Config) {
    let (main, effective) = with_state(|st| (st.main_window(), st.effective_vietnamese()));
    save_config();
    if startup_differs(before, after) {
        sync_startup_setting_in_background(after.auto_start, after.run_as_admin);
    }
    crate::ui_osd::update_caret_osd(effective);
    crate::ui::refresh_ui_and_tray(main);
}

pub fn show_reloaded_config(main: HWND) {
    crate::ui_osd::update_caret_osd(with_state(|st| st.effective_vietnamese()));
    crate::dialogs::refresh_open_macros();
    crate::ui_extras::refresh_open_dict();
    crate::dialog_helpers::retheme_open_dialogs(main);
    crate::ui::refresh_ui_and_tray(main);
}

pub fn startup_differs(before: &Config, after: &Config) -> bool {
    (before.auto_start, before.run_as_admin) != (after.auto_start, after.run_as_admin)
}

pub fn restored_defaults(current: &Config) -> Config {
    let mut defaults = Config::default();
    defaults.keep_user_data_from(current);
    defaults.sync_config_path.clone_from(&current.sync_config_path);
    defaults
}

fn decode_text(bytes: &[u8]) -> Result<String, String> {
    let utf16 = |unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..]
            .chunks(2)
            .map(|pair| unit([pair[0], pair.get(1).copied().unwrap_or(0)]))
            .collect();
        String::from_utf16(&units).ok()
    };
    let text = match bytes {
        [0xFF, 0xFE, ..] => utf16(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => utf16(u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8(rest.to_vec()).ok(),
        _ => String::from_utf8(bytes.to_vec()).ok(),
    };
    text.filter(|text| !text.contains('\0')).ok_or_else(|| NOT_UTF8.to_string())
}

pub fn read_text_file(path: &Path) -> Result<String, String> {
    decode_text(&fs::read(path).map_err(|err| err.to_string())?)
}

fn config_fields(config: &Config) -> Map<String, Value> {
    match serde_json::to_value(config) {
        Ok(Value::Object(fields)) => fields,
        _ => Map::new(),
    }
}

fn config_with_fields(
    onto: &Config,
    fields: impl IntoIterator<Item = (String, Value)>,
) -> Result<Config, String> {
    let mut merged = config_fields(onto);
    merged.extend(fields);
    serde_json::from_value(Value::Object(merged)).map_err(|err| err.to_string())
}

fn overlay_backup(current: &Config, loaded: &Config, raw: &str) -> Result<Config, String> {
    let Ok(Value::Object(present)) = serde_json::from_str::<Value>(raw) else {
        return Err(NOT_A_CONFIG.to_string());
    };
    let readable = |name: &str| {
        present.get(name).is_some_and(|value| {
            let field = Map::from_iter([(name.to_string(), value.clone())]);
            serde_json::from_value::<Config>(Value::Object(field)).is_ok()
        })
    };
    let known = config_fields(loaded);
    if !known.keys().any(|name| readable(name)) {
        return Err(NOT_A_CONFIG.to_string());
    }
    let fields = known
        .into_iter()
        .filter(|(name, _)| readable(name) || present.get(name).is_some_and(Value::is_array));
    let mut next = config_with_fields(current, fields)?;
    next.sync_config_path.clone_from(&current.sync_config_path);
    next.keep_user_data_from(current);
    Ok(next)
}

fn import_json_over(current: &Config, path: &Path) -> Result<Config, String> {
    let (loaded, raw) = import_config_json(path)?;
    overlay_backup(current, &loaded, &raw)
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
    let probe = |value: &str| {
        config_fields(&Config::import_evkey_tree(&format!("[setting]\n{key}={value}\n")))
    };
    let (zero, one, two) = (probe("0"), probe("1"), probe("2"));
    zero.iter()
        .filter(|(name, value)| one.get(*name) != Some(value) || two.get(*name) != Some(value))
        .map(|(name, _)| name.clone())
        .collect()
}

fn import_evkey_over(current: &Config, content: &str) -> Result<Config, String> {
    let parsed = Config::import_evkey_tree(content);
    let names: Vec<String> = evkey_setting_keys(content).into_iter().flat_map(evkey_fields_of).collect();
    if names.is_empty() && parsed.macros.is_empty() {
        return Err(NOT_AN_EVKEY_TREE.to_string());
    }
    let fields = config_fields(&parsed).into_iter().filter(|(name, _)| names.contains(name));
    let mut next = config_with_fields(current, fields)?;
    next.macros = parsed.macros;
    next.keep_user_data_from(current);
    Ok(next)
}

pub fn warn_about_file(owner: HWND, what: &str, path: &Path, reason: &str) {
    warn(owner, &format!("{what}\n\n{}\n{reason}", path.display()));
}

fn import_config_file(
    owner: HWND,
    path: &Path,
    import: impl Fn(&Config) -> Result<Config, String>,
) -> bool {
    match rebuild_config(import) {
        Ok(_) => true,
        Err(reason) => {
            warn_about_file(owner, "Không nhập được tệp, cấu hình hiện tại được giữ nguyên.", path, &reason);
            false
        }
    }
}

pub fn import_evkey_tree_via_dialog(hwnd: HWND) {
    let filter = make_win_filter(&[("Cấu hình EVKey (*.tree)", "*.tree"), ("Tất cả tệp (*.*)", "*.*")]);
    if let Some(path) = browse_file_dialog(hwnd, false, &filter, "tree") {
        import_config_file(hwnd, &path, |current| {
            import_evkey_over(current, &read_text_file(&path)?)
        });
    }
}

pub fn open_config_directory(hwnd: HWND) {
    let path = config_file_path();
    let Some(dir) = path.parent() else {
        return;
    };
    let opened = fs::create_dir_all(dir).and_then(|()| Command::new("explorer").arg(dir).spawn());
    if let Err(err) = opened {
        warn_about_file(hwnd, "Không mở được thư mục cấu hình.", dir, &err.to_string());
    }
}

fn json_backup_filter() -> Vec<u16> {
    make_win_filter(&[("MS Key JSON (*.json)", "*.json"), ("All Files (*.*)", "*.*")])
}

pub fn export_json_backup_dialog(hwnd: HWND) {
    let Some(path) = browse_file_dialog(hwnd, true, &json_backup_filter(), "json") else {
        return;
    };
    let cfg = with_state(|st| st.engine.config().clone());
    if let Err(reason) = export_config_json(&cfg, &path) {
        warn_about_file(hwnd, "Không xuất được tệp sao lưu.", &path, &reason);
    }
}

pub fn import_json_backup_dialog(hwnd: HWND) -> bool {
    browse_file_dialog(hwnd, false, &json_backup_filter(), "json").is_some_and(|path| {
        import_config_file(hwnd, &path, |current| import_json_over(current, &path))
    })
}

pub fn dump_layout_report(hwnd: HWND, out_path: &Path) {
    let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(hwnd, &mut client) };
    let mut items: Vec<(String, i32, i32, i32, i32)> = Vec::new();
    let ptr = &mut items as *mut Vec<(String, i32, i32, i32, i32)> as LPARAM;
    unsafe extern "system" fn collect_child(child: HWND, lparam: LPARAM) -> i32 {
        let list = unsafe { &mut *(lparam as *mut Vec<(String, i32, i32, i32, i32)>) };
        let parent = unsafe { GetParent(child) };
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe {
            GetWindowRect(child, &mut r);
            ScreenToClient(parent, &mut r.left as *mut i32 as *mut _);
            ScreenToClient(parent, &mut r.right as *mut i32 as *mut _);
        }
        let id = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetDlgCtrlID(child) };
        let txt = read_window_text(child);
        list.push((
            format!("id={id} {txt}"),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
        ));
        1
    }
    unsafe {
        EnumChildWindows(hwnd, Some(collect_child), ptr);
    }
    let mut lines = vec![format!("client={}x{}", client.right, client.bottom)];
    for (name, x, y, w, h) in items {
        lines.push(format!("{name}: x={x}, y={y}, w={w}, h={h}"));
    }
    if let Err(err) = fs::write(out_path, lines.join("\n")) {
        crate::crash::log_error(&format!("cannot write {}: {err}", out_path.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mskey_core::{InputMethod, MacroEntry, ThemeMode};

    fn entry(shortcut: &str, expansion: &str) -> MacroEntry {
        MacroEntry { shortcut: shortcut.into(), expansion: expansion.into(), enabled: true }
    }

    fn customised() -> Config {
        Config {
            input_method: InputMethod::Vni,
            theme: ThemeMode::Dark,
            modern_tone: false,
            spelling_check: false,
            send_delay_ms: 3,
            macros: vec![entry("vn", "Việt Nam")],
            user_dict_words: vec!["kubectl".into()],
            sync_config_path: "D:\\Dropbox\\mskey.json".into(),
            ..Config::default()
        }
    }

    fn import_bytes(name: &str, bytes: &[u8]) -> Result<Config, String> {
        let path = std::env::temp_dir().join(format!("mskey-ui-{}-{name}.json", std::process::id()));
        fs::write(&path, bytes).unwrap();
        let imported = import_json_over(&customised(), &path);
        fs::remove_file(&path).unwrap();
        imported
    }

    #[test]
    fn json_that_is_not_an_ms_key_backup_is_refused() {
        for (idx, raw) in ["{}", "[]", r#"{"name":"demo","version":"1.0"}"#, r#"{"theme":"One Dark Pro"}"#]
            .iter()
            .enumerate()
        {
            assert!(import_bytes(&format!("foreign-{idx}"), raw.as_bytes()).is_err(), "{raw}");
        }
    }

    #[test]
    fn a_json_backup_keeps_user_data_and_the_sync_file() {
        let backup = Config {
            beep_on_switch: true,
            macros: vec![entry("hn", "Hà Nội")],
            sync_config_path: "E:\\other.json".into(),
            ..Config::default()
        };
        let raw = format!("\u{FEFF}{}", backup.to_json_pretty().unwrap());
        let next = import_bytes("backup", raw.as_bytes()).unwrap();
        let current = customised();
        assert_eq!(next.sync_config_path, current.sync_config_path);
        assert_eq!(next.macros, vec![entry("hn", "Hà Nội"), entry("vn", "Việt Nam")]);
        assert_eq!(next.user_dict_words, current.user_dict_words);
        assert!(next.beep_on_switch && next.modern_tone);
        assert_eq!(next.input_method, InputMethod::Telex);

        let partial = import_bytes("partial", br#"{"beep_on_switch":true}"#).unwrap();
        assert_eq!(partial, Config { beep_on_switch: true, ..current });
    }

    #[test]
    fn a_json_backup_is_decoded_or_refused_but_never_garbled() {
        let raw = r#"{"macros":[{"shortcut":"hn","expansion":"Hà Nội","enabled":true}]}"#;
        for (name, bom, unit) in [
            ("utf16-le", [0xFF, 0xFE], u16::to_le_bytes as fn(u16) -> [u8; 2]),
            ("utf16-be", [0xFE, 0xFF], u16::to_be_bytes),
        ] {
            let bytes: Vec<u8> = bom.into_iter().chain(raw.encode_utf16().flat_map(unit)).collect();
            let next = import_bytes(name, &bytes).unwrap();
            assert_eq!(next.macros, [entry("hn", "Hà Nội"), entry("vn", "Việt Nam")], "{name}");
        }
        let latin1 = b"{\"macros\":[{\"shortcut\":\"hn\",\"expansion\":\"H\xE0 N\xF4i\"}]}";
        assert_eq!(import_bytes("latin1", latin1), Err(NOT_UTF8.to_string()));
    }

    #[test]
    fn an_evkey_file_changes_only_what_it_contains() {
        let current = customised();
        let next = import_evkey_over(&current, "[setting]\nSCheck=1\nUnknown=5\n[macro]\nhn:Hà Nội\n").unwrap();
        assert_eq!(next.macros, vec![entry("hn", "Hà Nội"), entry("vn", "Việt Nam")]);
        assert_eq!(next, Config { spelling_check: true, macros: next.macros.clone(), ..current });
    }

    #[test]
    fn a_file_without_evkey_settings_is_refused() {
        for raw in ["", "hello world", "[setting]\nUnknown=5\n", r#"{"a": 1}"#] {
            assert!(import_evkey_over(&customised(), raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn text_files_are_decoded_or_refused() {
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("Hà".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(decode_text(&utf16).unwrap(), "Hà");
        assert_eq!(decode_text("\u{FEFF}Hà".as_bytes()).unwrap(), "Hà");
        assert!(decode_text(b"H\xE0").is_err());
        assert!(decode_text(b"a\0b").is_err());
        assert!(decode_text(&[0xFF, 0xFE, 0x41]).is_ok_and(|text| text == "A"));
    }

    #[test]
    fn restoring_defaults_keeps_the_sync_file_and_user_data() {
        let current = customised();
        let restored = restored_defaults(&current);
        assert_eq!(restored.sync_config_path, current.sync_config_path);
        assert_eq!(restored.macros, current.macros);
        assert_eq!(restored.user_dict_words, current.user_dict_words);
        assert_eq!(restored.input_method, Config::default().input_method);
    }

    #[test]
    fn a_change_landing_during_an_import_or_a_restore_is_kept() {
        let _state = crate::state::lock_test_state(customised());
        let change_once = |pending: &std::cell::Cell<bool>, change: fn(&mut Config)| {
            if pending.replace(false) {
                with_state(|st| {
                    let seen = st.engine.config().clone();
                    let mut outside = seen.clone();
                    change(&mut outside);
                    assert!(st.swap_config(&seen, &outside));
                });
            }
        };
        let pending = std::cell::Cell::new(true);
        let (before, after) = swap_derived_config(|current| {
            change_once(&pending, |cfg| cfg.quick_telex = !cfg.quick_telex);
            overlay_backup(current, &Config::default(), r#"{"beep_on_switch":true}"#)
        })
        .unwrap();
        assert_eq!(before, Config { quick_telex: !customised().quick_telex, ..customised() });
        assert_eq!(after.quick_telex, before.quick_telex);
        assert_eq!(with_state(|st| st.engine.config().clone()), after);

        let pending = std::cell::Cell::new(true);
        let (_, restored) = swap_derived_config(|current| {
            change_once(&pending, |cfg| cfg.user_dict_words.push("zalo".into()));
            Ok::<_, String>(restored_defaults(current))
        })
        .unwrap();
        assert_eq!(restored.user_dict_words, ["kubectl", "zalo"]);
        assert_eq!(with_state(|st| st.engine.config().clone()), restored);
    }

    #[test]
    fn a_config_built_from_an_older_one_is_refused() {
        let _state = crate::state::lock_test_state(customised());
        assert!(!replace_config(&Config::default(), &Config::default()));
        assert_eq!(with_state(|st| st.engine.config().clone()), customised());
    }

    #[test]
    fn a_refused_import_changes_nothing() {
        let _state = crate::state::lock_test_state(customised());
        assert_eq!(rebuild_config(|_| Err("bad")), Err("bad"));
        assert_eq!(with_state(|st| st.engine.config().clone()), customised());
    }

    #[test]
    fn only_startup_flags_ask_for_a_startup_update() {
        let base = Config::default();
        assert!(!startup_differs(&base, &customised()));
        assert!(startup_differs(&base, &Config { auto_start: !base.auto_start, ..base.clone() }));
        assert!(startup_differs(&base, &Config { run_as_admin: !base.run_as_admin, ..base.clone() }));
    }
}
