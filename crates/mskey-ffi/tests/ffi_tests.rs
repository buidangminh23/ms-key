use std::ffi::{CStr, CString, c_char};
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, Instant, SystemTime};

use mskey_core::{ConfigLock, config_lock_path};
use mskey_ffi::{
    MsKeyHandle, mskey_apply_profile, mskey_convert_text, mskey_current_word,
    mskey_convert_with_encoding, mskey_create, mskey_default_config_json, mskey_destroy,
    mskey_detect_charset, mskey_format_macro_text, mskey_free_action, mskey_free_string,
    mskey_get_config_json, mskey_hydrate_word, mskey_import_evkey_tree, mskey_is_active_delimiter,
    mskey_is_enabled, mskey_is_newer_version, mskey_is_word_delimiter, mskey_last_word_for_dict,
    mskey_config_lock_acquire, mskey_config_lock_release, mskey_load_synced_config_json,
    mskey_needs_clipboard, mskey_save_synced_config_json, mskey_switch_preset_refusal,
    mskey_shared_file_update, mskey_sync_file_update,
    mskey_save_vietnamese_enabled,
    mskey_normalize_tone_style, mskey_parse_macro_text, mskey_process_backspace,
    mskey_process_escape, mskey_process_key, mskey_reset_all, mskey_reset_word,
    mskey_set_clipboard_text, mskey_set_clock_offset, mskey_set_config_json, mskey_set_enabled,
    mskey_set_temporary_english, mskey_step_back_delimiter, mskey_take_pending_cursor_left, mskey_toggle_last_committed_word,
    mskey_trace_enabled, mskey_trace_record, mskey_trace_render, mskey_trace_set_enabled,
};

#[test]
fn ffi_lifecycle_typing_and_converter() {
    unsafe {
        let def_ptr = mskey_default_config_json();
        assert!(!def_ptr.is_null());
        mskey_free_string(def_ptr);

        let handle = mskey_create(ptr::null());
        assert!(!handle.is_null());
        assert!(mskey_is_enabled(handle));

        let mut screen = String::new();
        for ch in "tieesng".chars() {
            let act = mskey_process_key(handle, ch as u32);
            if act.kind == 0 {
                screen.push(ch);
            } else {
                for _ in 0..act.backspaces {
                    screen.pop();
                }
                if !act.text.is_null() {
                    let s = CStr::from_ptr(act.text).to_str().unwrap();
                    screen.push_str(s);
                }
            }
            mskey_free_action(act);
        }
        assert_eq!(screen, "tiếng");

        let esc = mskey_process_escape(handle);
        assert_eq!(esc.kind, 1);
        assert_eq!(esc.backspaces, 5);
        mskey_free_action(esc);

        let bs = mskey_process_backspace(handle);
        assert_eq!(bs.kind, 0);
        mskey_free_action(bs);

        mskey_reset_word(handle);
        mskey_set_enabled(handle, false);
        assert!(!mskey_is_enabled(handle));
        mskey_reset_all(handle);

        let tree = CString::new("setting{\nQTelex=1\n}\n").unwrap();
        let cfg_ptr = mskey_import_evkey_tree(tree.as_ptr());
        assert!(!cfg_ptr.is_null());
        assert!(mskey_set_config_json(handle, cfg_ptr));
        mskey_free_string(cfg_ptr);

        let fetched = mskey_get_config_json(handle);
        assert!(!fetched.is_null());
        mskey_free_string(fetched);

        let sample = CString::new("tiếng việt").unwrap();
        let titled = mskey_convert_text(sample.as_ptr(), 0, 0, 4);
        let titled_str = CStr::from_ptr(titled).to_str().unwrap().to_owned();
        mskey_free_string(titled);
        assert_eq!(titled_str, "Tiếng Việt");

        let stripped = mskey_convert_with_encoding(sample.as_ptr(), 0, 4, 5);
        let stripped_str = CStr::from_ptr(stripped).to_str().unwrap().to_owned();
        mskey_free_string(stripped);
        assert_eq!(stripped_str, "tieng viet");

        let viqr = CString::new("Tie^'ng Vie^.t").unwrap();
        assert_eq!(mskey_detect_charset(viqr.as_ptr()), 4);
        assert!(mskey_is_active_delimiter(handle, ' ' as u32));
        assert!(!mskey_is_active_delimiter(handle, '[' as u32));
        mskey_set_clock_offset(handle, 7 * 3600);

        let mraw = CString::new("ddn:Đà Nẵng\n").unwrap();
        let parsed_ptr = mskey_parse_macro_text(mraw.as_ptr());
        let parsed_str = CStr::from_ptr(parsed_ptr).to_str().unwrap().to_owned();
        mskey_free_string(parsed_ptr);
        assert!(parsed_str.contains("ddn"));

        let def2 = mskey_default_config_json();
        let fmt_ptr = mskey_format_macro_text(def2);
        assert!(!fmt_ptr.is_null());
        mskey_free_string(fmt_ptr);
        mskey_free_string(def2);

        mskey_destroy(handle);
        mskey_destroy(ptr::null_mut());
        mskey_free_string(ptr::null_mut());

        let h2 = mskey_create(ptr::null());
        mskey_set_clipboard_text(h2, CString::new("X").unwrap().as_ptr());
        let mut cfg_json = String::new();
        let cfg_p = mskey_get_config_json(h2);
        cfg_json.push_str(CStr::from_ptr(cfg_p).to_str().unwrap());
        mskey_free_string(cfg_p);
        let updated_cfg = cfg_json.replace("\"macros\": []", "\"macros\": [{\"shortcut\":\"tag\",\"expansion\":\"<a>{cursor}</a>\",\"enabled\":true}]");
        assert!(mskey_set_config_json(h2, CString::new(updated_cfg).unwrap().as_ptr()));
        for ch in "tag ".chars() {
            let a = mskey_process_key(h2, ch as u32);
            mskey_free_action(a);
        }
        assert_eq!(mskey_take_pending_cursor_left(h2), 5);
        mskey_set_temporary_english(h2, true);
        let passthrough = mskey_process_key(h2, 'a' as u32);
        assert_eq!(passthrough.kind, 0);
        mskey_free_action(passthrough);
        mskey_set_temporary_english(h2, false);
        mskey_hydrate_word(h2, CString::new("việt").unwrap().as_ptr());
        let tone_chg = mskey_process_key(h2, 's' as u32);
        assert_eq!(tone_chg.kind, 1);
        mskey_free_action(tone_chg);
        let esc2 = mskey_process_escape(h2);
        mskey_free_action(esc2);
        let last_dict = mskey_last_word_for_dict(h2);
        assert!(!last_dict.is_null());
        mskey_free_string(last_dict);
        let sp = mskey_process_key(h2, ' ' as u32);
        mskey_free_action(sp);
        for ch in "tooi ".chars() {
            let a = mskey_process_key(h2, ch as u32);
            mskey_free_action(a);
        }
        let undo_a = mskey_toggle_last_committed_word(h2);
        assert_eq!(undo_a.kind, 1);
        mskey_free_action(undo_a);
        assert!(mskey_apply_profile(h2, CString::new("Lập trình").unwrap().as_ptr()));
        mskey_destroy(h2);

        let norm = mskey_normalize_tone_style(CString::new("hòa").unwrap().as_ptr(), true);
        assert_eq!(CStr::from_ptr(norm).to_str().unwrap(), "hoà");
        mskey_free_string(norm);
        assert!(mskey_is_newer_version(
            CString::new("0.1.2").unwrap().as_ptr(),
            CString::new("v0.2.0").unwrap().as_ptr()
        ));
    }
}

#[test]
fn ffi_trace_records_renders_and_tolerates_bad_pointers() {
    let render = |version: *const c_char, platform: *const c_char, saved_at: *const c_char| unsafe {
        let text = mskey_trace_render(version, platform, saved_at);
        if text.is_null() {
            return None;
        }
        let owned = CStr::from_ptr(text).to_str().unwrap().to_owned();
        mskey_free_string(text);
        Some(owned)
    };
    let record = |kind: &str, detail: &str| {
        let kind = CString::new(kind).unwrap();
        let detail = CString::new(detail).unwrap();
        unsafe { mskey_trace_record(kind.as_ptr(), detail.as_ptr()) };
    };
    let version = CString::new("1.2.3").unwrap();
    let platform = CString::new("macos").unwrap();
    let saved_at = CString::new("2026-12-09 10:11:12 +07:00").unwrap();

    mskey_trace_set_enabled(false);
    assert!(!mskey_trace_enabled());
    record("key", "marker=ignored");
    assert!(render(version.as_ptr(), platform.as_ptr(), saved_at.as_ptr()).is_none());

    mskey_trace_set_enabled(true);
    assert!(mskey_trace_enabled());
    let kinds = ["on", "key", "eng", "out", "send", "echo", "reset", "focus", "sur"];
    for kind in kinds {
        record(kind, &format!("marker={kind}"));
    }
    record("weird", "marker=weird");
    record("key", "text=\"không\"");
    let invalid: [u8; 3] = [0xFF, 0xFE, 0];
    let lossy: [u8; 6] = [b'b', b'a', b'd', b'=', 0xFF, 0];
    let null_kind = CString::new("marker=null-kind").unwrap();
    let invalid_kind = CString::new("marker=invalid-kind").unwrap();
    let sur = CString::new("sur").unwrap();
    let echo = CString::new("echo").unwrap();
    unsafe {
        mskey_trace_record(ptr::null(), null_kind.as_ptr());
        mskey_trace_record(invalid.as_ptr().cast::<c_char>(), invalid_kind.as_ptr());
        mskey_trace_record(sur.as_ptr(), lossy.as_ptr().cast::<c_char>());
        mskey_trace_record(echo.as_ptr(), ptr::null());
        mskey_trace_record(ptr::null(), ptr::null());
    }

    let text = render(version.as_ptr(), platform.as_ptr(), saved_at.as_ptr()).unwrap();
    assert!(text.starts_with(
        "MS Key typing trace\napp: MS Key 1.2.3 (macos)\nsaved: 2026-12-09 10:11:12 +07:00\n"
    ));
    let lines: Vec<&str> = text.lines().skip_while(|line| !line.is_empty()).skip(1).collect();
    assert_eq!(lines.len(), kinds.len() + 7);
    assert!(!text.contains("marker=ignored"));
    for (line, kind) in lines.iter().zip(kinds) {
        assert!(line.ends_with(&format!(" {kind:<5} marker={kind}")), "{line}");
    }
    let rest = &lines[kinds.len()..];
    assert!(rest[0].ends_with(" info  marker=weird"), "{}", rest[0]);
    assert!(rest[1].ends_with(" key   text=\"không\""), "{}", rest[1]);
    assert!(rest[2].ends_with(" info  marker=null-kind"), "{}", rest[2]);
    assert!(rest[3].ends_with(" info  marker=invalid-kind"), "{}", rest[3]);
    assert!(rest[4].ends_with(" sur   bad=\u{FFFD}"), "{}", rest[4]);
    assert!(rest[5].ends_with(" echo  "), "{}", rest[5]);
    assert!(rest[6].ends_with(" info  "), "{}", rest[6]);

    let fallback = render(ptr::null(), invalid.as_ptr().cast::<c_char>(), ptr::null()).unwrap();
    assert!(fallback.starts_with("MS Key typing trace\napp: MS Key unknown (unknown)\nsaved: unknown\n"));

    mskey_trace_set_enabled(false);
    assert!(!mskey_trace_enabled());
    assert!(render(version.as_ptr(), platform.as_ptr(), saved_at.as_ptr()).is_none());
    mskey_trace_set_enabled(true);
    let fresh = render(version.as_ptr(), platform.as_ptr(), saved_at.as_ptr()).unwrap();
    assert!(fresh.contains("events: 0 "));
    assert!(!fresh.contains("marker=weird"));
    mskey_trace_set_enabled(false);
}

fn c(text: &str) -> CString {
    CString::new(text).unwrap()
}

unsafe fn config_of(handle: *mut MsKeyHandle) -> serde_json::Value {
    unsafe {
        let raw = mskey_get_config_json(handle);
        let value = serde_json::from_str(CStr::from_ptr(raw).to_str().unwrap()).unwrap();
        mskey_free_string(raw);
        value
    }
}

unsafe fn type_keys(handle: *mut MsKeyHandle, keys: &str) -> String {
    let mut last = String::new();
    for ch in keys.chars() {
        unsafe {
            let act = mskey_process_key(handle, ch as u32);
            if !act.text.is_null() {
                last = CStr::from_ptr(act.text).to_str().unwrap().to_owned();
            }
            mskey_free_action(act);
        }
    }
    last
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("mskey-ffi-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_at(path: &Path, body: &str, at: SystemTime) {
    fs::write(path, body).unwrap();
    fs::File::options().write(true).open(path).unwrap().set_modified(at).unwrap();
}

fn save_enabled(path: &Path, sync: Option<&Path>, enabled: bool) -> bool {
    let path = c(path.to_str().unwrap());
    let sync = sync.map(|sync| c(sync.to_str().unwrap()));
    unsafe {
        mskey_save_vietnamese_enabled(
            path.as_ptr(),
            sync.as_ref().map_or(ptr::null(), |sync| sync.as_ptr()),
            enabled,
        )
    }
}

fn load_synced(path: &Path, sync: &Path) -> Option<serde_json::Value> {
    let (path, sync) = (c(path.to_str().unwrap()), c(sync.to_str().unwrap()));
    unsafe {
        let raw = mskey_load_synced_config_json(path.as_ptr(), sync.as_ptr());
        if raw.is_null() {
            return None;
        }
        let json = serde_json::from_str(CStr::from_ptr(raw).to_str().unwrap()).unwrap();
        mskey_free_string(raw);
        Some(json)
    }
}

fn save_synced(path: &Path, sync: Option<&Path>, config: &str) -> bool {
    let (path, config) = (c(path.to_str().unwrap()), c(config));
    let sync = sync.map(|sync| c(sync.to_str().unwrap()));
    unsafe {
        mskey_save_synced_config_json(
            path.as_ptr(),
            sync.as_ref().map_or(ptr::null(), |sync| sync.as_ptr()),
            config.as_ptr(),
        )
    }
}

fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn ffi_config_loading_keeps_every_readable_field() {
    let raw = c("\u{FEFF}{\"input_method\":\"Vni\",\"theme\":\"Neon\",\"macros\":[{\"shortcut\":\"vn\",\"expansion\":\"Việt Nam\"}]}");
    unsafe {
        let created = mskey_create(raw.as_ptr());
        assert_eq!(config_of(created)["input_method"], "Vni");
        mskey_destroy(created);

        let handle = mskey_create(ptr::null());
        assert!(mskey_set_config_json(handle, raw.as_ptr()));
        let config = config_of(handle);
        assert_eq!(config["input_method"], "Vni");
        assert_eq!(config["macros"][0]["expansion"], "Việt Nam");
        assert_eq!(config["theme"], "System");

        assert!(!mskey_set_config_json(handle, c("{\"input_method\":").as_ptr()));
        assert!(!mskey_set_config_json(handle, ptr::null()));
        assert_eq!(config_of(handle)["input_method"], "Vni");
        mskey_destroy(handle);
    }
}

#[test]
fn ffi_word_delimiters_match_the_engine() {
    for ch in [' ', '\t', '\n', ',', '\u{00A0}', '\u{3000}', '\u{2026}'] {
        assert!(mskey_is_word_delimiter(ch as u32), "{ch:?}");
    }
    for ch in ['a', 'ế', '5'] {
        assert!(!mskey_is_word_delimiter(ch as u32), "{ch:?}");
    }
    assert!(!mskey_is_word_delimiter(0xD800));
}

#[test]
fn ffi_clipboard_is_needed_only_for_a_pending_enabled_macro() {
    let config = |fields: &str| c(&format!("{{{fields}}}"));
    let entry = |enabled: bool| {
        format!(r#""macros":[{{"shortcut":"cb","expansion":"[{{clipboard}}]","enabled":{enabled}}}]"#)
    };
    unsafe {
        assert!(!mskey_needs_clipboard(ptr::null_mut(), ' ' as u32));
        let handle = mskey_create(config(&entry(true)).as_ptr());
        assert!(!mskey_needs_clipboard(handle, ' ' as u32));
        type_keys(handle, "ban");
        assert!(!mskey_needs_clipboard(handle, ' ' as u32));
        mskey_reset_word(handle);
        type_keys(handle, "cb");
        assert!(mskey_needs_clipboard(handle, ' ' as u32));
        assert!(mskey_needs_clipboard(handle, '\n' as u32));
        assert!(!mskey_needs_clipboard(handle, 'a' as u32));

        let tab_only = config(&format!("{},\"macro_trigger_tab_only\":true", entry(true)));
        assert!(mskey_set_config_json(handle, tab_only.as_ptr()));
        assert!(!mskey_needs_clipboard(handle, ' ' as u32));
        assert!(mskey_needs_clipboard(handle, '\t' as u32));

        assert!(mskey_set_config_json(handle, config(&entry(false)).as_ptr()));
        assert!(!mskey_needs_clipboard(handle, ' ' as u32));
        let off = config(&format!("{},\"macro_enabled\":false", entry(true)));
        assert!(mskey_set_config_json(handle, off.as_ptr()));
        assert!(!mskey_needs_clipboard(handle, ' ' as u32));
        mskey_destroy(handle);
    }
}

#[test]
fn ffi_clipboard_with_broken_utf8_still_reaches_the_macro() {
    let raw = c(r#"{"macros":[{"shortcut":"cb","expansion":"{clipboard}"}]}"#);
    let clipboard: [u8; 4] = [b'x', b'y', 0xC3, 0];
    unsafe {
        let handle = mskey_create(raw.as_ptr());
        mskey_set_clipboard_text(handle, clipboard.as_ptr().cast::<c_char>());
        assert_eq!(type_keys(handle, "cb "), "xy\u{FFFD} ");
        mskey_destroy(handle);
    }
}

#[test]
fn ffi_saving_the_input_mode_changes_only_that_field() {
    let dir = TempDir::new("mode");
    let path = dir.file("nested/config.json");
    assert!(save_enabled(&path, None, false));
    assert_eq!(read_json(&path)["vietnamese_enabled"], false);
    assert_eq!(read_json(&path)["input_method"], "Telex");

    fs::write(&path, "\u{FEFF}{\"future_option\":7,\"theme\":\"Neon\",\"vietnamese_enabled\":false}").unwrap();
    assert!(save_enabled(&path, None, true));
    let stored = read_json(&path);
    assert_eq!(stored["vietnamese_enabled"], true);
    assert_eq!(stored["future_option"], 7);
    assert_eq!(stored["theme"], "Neon");
    let mut names: Vec<_> = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["config.json", "config.json.lock"]);

    fs::write(&path, "{\"macros\":[").unwrap();
    assert!(!save_enabled(&path, None, false));
    assert_eq!(fs::read_to_string(&path).unwrap(), "{\"macros\":[");
    unsafe {
        assert!(!mskey_save_vietnamese_enabled(ptr::null(), ptr::null(), true));
    }
}

const LOCAL: &str = r#"{"input_method":"Telex","sync_config_path":"~/shared.json"}"#;
const REMOTE: &str = r#"{"input_method":"Vni","sync_config_path":"/elsewhere.json","future_option":7}"#;

#[test]
fn ffi_saving_the_input_mode_adopts_a_newer_sync_file() {
    let dir = TempDir::new("sync-newer");
    let (path, shared) = (dir.file("config.json"), dir.file("shared.json"));
    let now = SystemTime::now();
    write_at(&path, LOCAL, now - Duration::from_secs(60));
    write_at(&shared, REMOTE, now - Duration::from_secs(30));
    assert!(save_enabled(&path, Some(&shared), false));
    let stored = read_json(&path);
    assert_eq!(stored["input_method"], "Vni");
    assert_eq!(stored["sync_config_path"], "~/shared.json");
    assert_eq!(stored["vietnamese_enabled"], false);
    let sent = read_json(&shared);
    assert_eq!(sent["input_method"], "Vni");
    assert!(sent.get("vietnamese_enabled").is_none());
    assert_eq!(sent["future_option"], 7);
}

#[test]
fn ffi_a_synced_setting_is_not_migrated_away_on_the_next_load() {
    let dir = TempDir::new("sync-migrate");
    let (path, shared) = (dir.file("config.json"), dir.file("shared.json"));
    let now = SystemTime::now();
    write_at(&path, LOCAL, now - Duration::from_secs(60));
    let remote = r#"{"show_switch_osd":true,"config_version":1}"#;
    write_at(&shared, remote, now - Duration::from_secs(30));
    assert_eq!(load_synced(&path, &shared).unwrap()["show_switch_osd"], true);
    assert_eq!(load_synced(&path, &shared).unwrap()["show_switch_osd"], true);
}

#[test]
fn ffi_saving_the_input_mode_survives_a_broken_sync_file() {
    let dir = TempDir::new("sync-broken");
    let (path, shared) = (dir.file("config.json"), dir.file("shared.json"));
    let now = SystemTime::now();
    write_at(&path, LOCAL, now - Duration::from_secs(60));
    write_at(&shared, "{\"input_method\":", now - Duration::from_secs(30));
    assert!(save_enabled(&path, Some(&shared), false));
    assert_eq!(read_json(&path)["input_method"], "Telex");
    assert_eq!(read_json(&path)["vietnamese_enabled"], false);
    assert_eq!(fs::read_to_string(&shared).unwrap(), "{\"input_method\":");
    assert!(load_synced(&path, &shared).is_none());
}

#[test]
fn ffi_saving_the_input_mode_keeps_a_newer_local_file() {
    let dir = TempDir::new("sync-older");
    let (path, shared) = (dir.file("config.json"), dir.file("shared.json"));
    let now = SystemTime::now();
    write_at(&path, LOCAL, now - Duration::from_secs(10));
    write_at(&shared, REMOTE, now - Duration::from_secs(30));
    assert!(save_enabled(&path, Some(&shared), true));
    assert_eq!(read_json(&path)["input_method"], "Telex");
}

#[test]
fn ffi_changes_on_both_sides_are_merged_whatever_the_file_times() {
    let dir = TempDir::new("sync-merge");
    let (path, shared) = (dir.file("config.json"), dir.file("shared.json"));
    let now = SystemTime::now();
    let local = r#"{"theme":"Neon","input_method":"Telex","sync_config_path":"~/shared.json","macros":[{"shortcut":"vn","expansion":"Việt Nam"}]}"#;
    write_at(&path, local, now - Duration::from_secs(60));
    assert!(save_enabled(&path, Some(&shared), true));

    let edit = |file: &Path, name: &str, value: serde_json::Value, age: u64| {
        let mut json = read_json(file);
        json[name] = value;
        write_at(file, &json.to_string(), now - Duration::from_secs(age));
    };
    edit(&shared, "input_method", "Vni".into(), 50);
    edit(&path, "modern_tone", false.into(), 5);
    let merged = load_synced(&path, &shared).unwrap();
    assert_eq!(merged["input_method"], "Vni");
    assert_eq!(merged["modern_tone"], false);
    let stored = read_json(&path);
    assert_eq!(stored["input_method"], "Vni");
    assert_eq!(stored["theme"], "Neon");

    edit(&shared, "macros", serde_json::json!([{"shortcut":"hn","expansion":"Hà Nội"}]), 50);
    edit(&path, "beep_on_switch", true.into(), 5);
    assert!(save_enabled(&path, Some(&shared), false));
    for file in [&path, &shared] {
        let json = read_json(file);
        assert_eq!(json["modern_tone"], false, "{file:?}");
        assert_eq!(json["beep_on_switch"], true, "{file:?}");
        assert_eq!(json["macros"][0]["shortcut"], "hn", "{file:?}");
        assert_eq!(json["macros"].as_array().unwrap().len(), 1, "{file:?}");
    }
    assert_eq!(read_json(&path)["theme"], "Neon");
    assert_eq!(read_json(&path)["vietnamese_enabled"], false);
    assert!(read_json(&shared).get("vietnamese_enabled").is_none());
}

#[test]
fn ffi_sync_update_keeps_the_machine_settings_of_the_local_config() {
    let ours = c(r#"{"vietnamese_enabled":false,"run_as_admin":true,"auto_start":false}"#);
    let base = c(r#"{"vietnamese_enabled":false,"run_as_admin":true,"auto_start":false,"modern_tone":true}"#);
    for shared in [
        r#"{"modern_tone":false}"#,
        r#"{"vietnamese_enabled":false,"run_as_admin":true,"auto_start":false,"modern_tone":false}"#,
    ] {
        let shared = c(shared);
        let merged: serde_json::Value = unsafe {
            let raw = mskey_sync_file_update(ours.as_ptr(), base.as_ptr(), shared.as_ptr());
            let json = serde_json::from_str(CStr::from_ptr(raw).to_str().unwrap()).unwrap();
            mskey_free_string(raw);
            json
        };
        assert_eq!(merged["vietnamese_enabled"], false);
        assert_eq!(merged["run_as_admin"], true);
        assert_eq!(merged["auto_start"], false);
        assert_eq!(merged["modern_tone"], false);
    }
}

#[test]
fn ffi_shared_update_withholds_machine_settings() {
    let ours = c(r#"{"vietnamese_enabled":false,"run_as_admin":true,"auto_start":false,"modern_tone":false}"#);
    let base = c("{}");
    let written_by_0_2_24 = c(r#"{"vietnamese_enabled":true,"auto_start":true,"future_option":7}"#);
    let update = |shared: *const c_char| unsafe {
        let raw = mskey_shared_file_update(ours.as_ptr(), base.as_ptr(), shared);
        let json: serde_json::Value =
            serde_json::from_str(CStr::from_ptr(raw).to_str().unwrap()).unwrap();
        mskey_free_string(raw);
        json
    };
    let fresh = update(ptr::null());
    assert_eq!(fresh["modern_tone"], false);
    for name in ["vietnamese_enabled", "run_as_admin", "auto_start"] {
        assert!(fresh.get(name).is_none(), "{name}");
    }
    let merged = update(written_by_0_2_24.as_ptr());
    assert_eq!(merged["modern_tone"], false);
    assert_eq!(merged["vietnamese_enabled"], true);
    assert_eq!(merged["auto_start"], true);
    assert!(merged.get("run_as_admin").is_none());
    assert_eq!(merged["future_option"], 7);
}

#[test]
fn ffi_reports_a_switch_preset_that_another_action_uses() {
    let config = c(r#"{"switch_preset":"CtrlSpace",
        "undo_last_word_hotkey":{"ctrl":false,"alt":true,"shift":false,"win_cmd":false,"key_code":90},
        "convert_selection_hotkey":{"ctrl":true,"alt":false,"shift":false,"win_cmd":false,"key_code":32}}"#);
    let refusal = |preset: Option<&str>, shown: Option<&str>| unsafe {
        let (preset, shown) = (preset.map(c), shown.map(c));
        let raw = mskey_switch_preset_refusal(
            config.as_ptr(),
            preset.as_ref().map_or(ptr::null(), |preset| preset.as_ptr()),
            shown.as_ref().map_or(ptr::null(), |shown| shown.as_ptr()),
        );
        if raw.is_null() {
            return None;
        }
        let reason = CStr::from_ptr(raw).to_str().unwrap().to_owned();
        mskey_free_string(raw);
        Some(reason)
    };
    assert_eq!(
        refusal(Some("AltZ"), Some("⌥Z")).unwrap(),
        "Tổ hợp ⌥Z đang được dùng cho “Hoàn tác từ vừa gõ”. Hãy chọn tổ hợp khác."
    );
    assert_eq!(
        refusal(None, None).unwrap(),
        "Tổ hợp này đang được dùng cho “Chuyển đổi vùng chọn”. Hãy chọn tổ hợp khác."
    );
    assert_eq!(refusal(Some("Custom"), Some("x")), None);
    assert_eq!(refusal(Some("CtrlShift"), Some("x")), None);
    assert_eq!(refusal(Some("ShiftShift"), Some("x")), None);
    assert_eq!(refusal(Some("Unknown"), Some("x")), None);
    unsafe {
        assert!(mskey_switch_preset_refusal(ptr::null(), ptr::null(), ptr::null()).is_null());
    }
}

#[test]
fn ffi_config_writes_share_one_lock_and_never_hang() {
    let dir = TempDir::new("lock");
    let path = dir.file("config.json");
    assert!(save_enabled(&path, None, true));
    let c_path = c(path.to_str().unwrap());
    unsafe {
        mskey_config_lock_release(ptr::null_mut());
        assert!(mskey_config_lock_acquire(ptr::null()).is_null());

        let lock = mskey_config_lock_acquire(c_path.as_ptr());
        assert!(!lock.is_null());
        let started = Instant::now();
        assert!(save_enabled(&path, None, false));
        assert!(started.elapsed() < ConfigLock::WAIT);
        let waiting = {
            let path = path.clone();
            std::thread::spawn(move || ConfigLock::acquire_within(&path, Duration::from_millis(40)).is_held())
        };
        assert!(!waiting.join().unwrap());
        mskey_config_lock_release(lock);
    }
    assert!(ConfigLock::acquire(&path).is_held());

    let foreign = fs::File::options()
        .read(true)
        .write(true)
        .open(config_lock_path(&path))
        .unwrap();
    foreign.lock().unwrap();
    let started = Instant::now();
    assert!(save_enabled(&path, None, true));
    let waited = started.elapsed();
    assert!(waited >= ConfigLock::WAIT && waited < ConfigLock::WAIT + Duration::from_secs(5), "{waited:?}");
    assert_eq!(read_json(&path)["vietnamese_enabled"], true);
    let started = Instant::now();
    assert!(save_synced(&path, None, "{\"modern_tone\":false}"));
    assert!(started.elapsed() >= ConfigLock::WAIT);
    let shared = dir.file("shared.json");
    let synced = serde_json::json!({ "sync_config_path": shared }).to_string();
    assert!(save_synced(&path, Some(&shared), &synced));
    assert!(shared.exists());
    let started = Instant::now();
    assert!(save_enabled(&path, Some(&shared), false));
    let waited = started.elapsed();
    assert!(waited >= ConfigLock::WAIT && waited < ConfigLock::WAIT * 3, "{waited:?}");
    foreign.unlock().unwrap();
}

#[test]
fn ffi_a_full_save_lets_a_later_change_from_another_machine_win() {
    let dir = TempDir::new("sync-save");
    let (path, shared) = (dir.file("nested/config.json"), dir.file("shared.json"));
    let config = |method: &str| {
        format!(r#"{{"input_method":"{method}","sync_config_path":"~/shared.json"}}"#)
    };
    assert!(save_synced(&path, Some(&shared), &config("Telex")));
    assert_eq!(read_json(&shared)["input_method"], "Telex");

    assert!(save_synced(&path, Some(&shared), &config("Vni")));
    assert_eq!(read_json(&path)["input_method"], "Vni");
    assert_eq!(read_json(&shared)["input_method"], "Vni");

    let mut remote = read_json(&shared);
    remote["input_method"] = "Viqr".into();
    remote["future_option"] = 7.into();
    let earlier = SystemTime::now() - Duration::from_secs(60);
    write_at(&shared, &remote.to_string(), earlier);
    let mut unaware = read_json(&path);
    unaware["beep_on_switch"] = true.into();
    assert!(save_synced(&path, Some(&shared), &unaware.to_string()));
    assert_eq!(read_json(&shared)["input_method"], "Viqr");
    assert_eq!(read_json(&shared)["beep_on_switch"], true);
    assert_eq!(read_json(&shared)["future_option"], 7);
    let merged = load_synced(&path, &shared).unwrap();
    assert_eq!(merged["input_method"], "Viqr");
    assert_eq!(merged["beep_on_switch"], true);
}

#[test]
fn ffi_a_full_save_keeps_newer_fields_and_refuses_bad_input() {
    let dir = TempDir::new("save-local");
    let (path, shared) = (dir.file("config.json"), dir.file("shared.json"));
    fs::write(&path, r#"{"future_option":7,"input_method":"Telex"}"#).unwrap();
    assert!(save_synced(&path, Some(&shared), r#"{"input_method":"Vni"}"#));
    assert_eq!(read_json(&path)["input_method"], "Vni");
    assert_eq!(read_json(&path)["future_option"], 7);
    assert!(!shared.exists());

    let before = fs::read_to_string(&path).unwrap();
    assert!(!save_synced(&path, None, "{"));
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    unsafe {
        assert!(!mskey_save_synced_config_json(ptr::null(), ptr::null(), c("{}").as_ptr()));
        assert!(!mskey_save_synced_config_json(c("x").as_ptr(), ptr::null(), ptr::null()));
    }

    fs::write(&path, "{\"macros\":[").unwrap();
    assert!(save_synced(&path, None, r#"{"input_method":"Viqr"}"#));
    assert_eq!(read_json(&path)["input_method"], "Viqr");

    fs::write(&shared, "{\"input_method\":").unwrap();
    assert!(save_synced(&path, Some(&shared), LOCAL));
    assert_eq!(read_json(&path)["input_method"], "Telex");
    assert_eq!(fs::read_to_string(&shared).unwrap(), "{\"input_method\":");
}

#[test]
fn ffi_a_config_without_a_sync_path_is_never_shared() {
    let dir = TempDir::new("sync-off");
    let (path, shared) = (dir.file("config.json"), dir.file("shared.json"));
    fs::write(&path, r#"{"input_method":"Telex"}"#).unwrap();
    fs::write(&shared, REMOTE).unwrap();
    assert!(save_enabled(&path, Some(&shared), false));
    assert_eq!(read_json(&path)["input_method"], "Telex");
    assert_eq!(fs::read_to_string(&shared).unwrap(), REMOTE);
    assert_eq!(load_synced(&path, &shared).unwrap()["input_method"], "Telex");
    unsafe {
        assert!(mskey_load_synced_config_json(ptr::null(), ptr::null()).is_null());
    }
}

#[test]
fn ffi_stepping_back_over_delimiters_keeps_the_sentence_state() {
    unsafe {
        for (typed, steps, after, is_capital) in
            [("abc.", 1, " x", false), ("abc.  ", 2, " x", true), ("abc. ", 2, " x", false)]
        {
            let handle = mskey_create(c(r#"{"auto_capitalize_sentence":true}"#).as_ptr());
            type_keys(handle, typed);
            for _ in 0..steps {
                mskey_step_back_delimiter(handle);
            }
            type_keys(handle, after);
            let word = mskey_current_word(handle);
            let expected = if is_capital { "X" } else { "x" };
            assert_eq!(CStr::from_ptr(word).to_str().unwrap(), expected, "{typed:?} {steps}");
            mskey_free_string(word);
            mskey_destroy(handle);
        }
        mskey_step_back_delimiter(ptr::null_mut());
    }
}

#[test]
fn ffi_engine_keeps_a_hydrated_word_editable_after_backspace() {
    unsafe {
        let handle = mskey_create(c(r#"{"modern_tone":false}"#).as_ptr());
        mskey_hydrate_word(handle, c("hoàn").as_ptr());
        let erased = mskey_process_backspace(handle);
        assert_eq!((erased.kind, erased.backspaces), (1, 3));
        assert_eq!(CStr::from_ptr(erased.text).to_str().unwrap(), "òa");
        mskey_free_action(erased);
        let word = mskey_current_word(handle);
        assert_eq!(CStr::from_ptr(word).to_str().unwrap(), "hòa");
        mskey_free_string(word);
        let toned = mskey_process_key(handle, 'j' as u32);
        assert_eq!((toned.kind, toned.backspaces), (1, 2));
        assert_eq!(CStr::from_ptr(toned.text).to_str().unwrap(), "ọa");
        mskey_free_action(toned);
        mskey_destroy(handle);
    }
}

#[test]
fn ffi_charset_detection_round_trips_through_the_converter() {
    let plain = "Tiếng Việt có dấu";
    unsafe {
        for encoding in [0u8, 1, 2, 3] {
            let legacy = mskey_convert_with_encoding(c(plain).as_ptr(), 0, encoding, 0);
            let detected = mskey_detect_charset(legacy);
            let back = mskey_convert_with_encoding(legacy, detected, 0, 0);
            assert_eq!(CStr::from_ptr(back).to_str().unwrap(), plain, "encoding {encoding}");
            mskey_free_string(back);
            mskey_free_string(legacy);
        }
    }
}
