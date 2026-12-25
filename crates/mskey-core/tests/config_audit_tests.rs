use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use mskey_core::update::{
    ReleaseAsset, preferred_cli_asset, preferred_linux_asset, preferred_windows_asset,
};
use mskey_core::{
    Config, HotkeyAction, HotkeyCombo, MacroEntry, SwitchPreset, sync_base_path,
};
use serde_json::{Value, json};

fn entry(shortcut: &str, expansion: &str, enabled: bool) -> MacroEntry {
    MacroEntry { shortcut: shortcut.into(), expansion: expansion.into(), enabled }
}

fn with_macros(macros: Vec<MacroEntry>) -> Config {
    Config { macros, sync_config_path: "shared.json".into(), ..Config::default() }
}

fn text(config: &Config) -> String {
    config.to_json_pretty().unwrap()
}

struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("mskey_config_audit_{name}_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn local(&self) -> PathBuf {
        self.dir.join("config.json")
    }

    fn shared(&self) -> PathBuf {
        self.dir.join("shared.json")
    }

    fn config(&self) -> Config {
        Config {
            sync_config_path: self.shared().to_string_lossy().into_owned(),
            ..Config::default()
        }
    }

    fn save(&self, config: &Config) -> std::io::Result<()> {
        let previous = fs::read_to_string(self.local()).ok();
        fs::write(self.local(), text(config)).unwrap();
        config.push_to_sync_file(&self.local(), previous.as_deref(), &self.shared())
    }

    fn start(&self) -> Config {
        let local = read(&self.local());
        local
            .pull_from_sync_file(&self.local(), &self.shared())
            .unwrap()
            .unwrap_or(local)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if let Ok(files) = fs::read_dir(&self.dir) {
            for file in files.flatten() {
                let _ = fs::remove_file(file.path());
            }
        }
        let _ = fs::remove_dir(&self.dir);
    }
}

fn read(path: &Path) -> Config {
    Config::load_json(&fs::read_to_string(path).unwrap()).unwrap().0
}

fn age(path: &Path, seconds: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn default_hotkeys_are_all_different() {
    let config = Config { switch_preset: SwitchPreset::Custom, ..Config::default() };
    assert_eq!(
        config.custom_switch_hotkey,
        HotkeyCombo { ctrl: true, alt: true, shift: false, win_cmd: false, key_code: 0x56 }
    );
    for action in [
        HotkeyAction::SwitchLanguage,
        HotkeyAction::ClipboardConvert,
        HotkeyAction::ConvertSelection,
        HotkeyAction::UndoLastWord,
    ] {
        let combo = config.hotkey_for(action).unwrap();
        assert_eq!(config.hotkey_conflict(action, combo), None, "{action:?}");
    }
}

#[test]
fn hotkey_conflict_reports_the_owner_of_a_combination() {
    let mut config = Config::default();
    let alt_z = HotkeyCombo { ctrl: false, alt: true, shift: false, win_cmd: false, key_code: 0x5A };
    assert_eq!(config.hotkey_conflict(HotkeyAction::UndoLastWord, alt_z), None);
    config.switch_preset = SwitchPreset::AltZ;
    assert_eq!(
        config.hotkey_conflict(HotkeyAction::UndoLastWord, alt_z),
        Some(HotkeyAction::SwitchLanguage)
    );
    assert_eq!(
        config.hotkey_conflict(HotkeyAction::SwitchLanguage, config.clipboard_convert_hotkey),
        Some(HotkeyAction::ClipboardConvert)
    );
    config.undo_last_word_hotkey.key_code = 0;
    assert_eq!(
        config.hotkey_conflict(HotkeyAction::ClipboardConvert, config.undo_last_word_hotkey),
        None
    );
}

#[test]
fn a_stored_default_collision_is_repaired_only_while_unused() {
    let clash = HotkeyCombo::DEFAULT_CLIPBOARD_CONVERT;
    let stored = Config { custom_switch_hotkey: clash, ..Config::default() };
    let loaded = Config::from_json_str(&text(&stored)).unwrap();
    assert_eq!(loaded.custom_switch_hotkey, HotkeyCombo::DEFAULT_CUSTOM_SWITCH);
    assert_eq!(loaded.clipboard_convert_hotkey, clash);

    let in_use = Config { switch_preset: SwitchPreset::Custom, ..stored };
    assert_eq!(Config::from_json_str(&text(&in_use)).unwrap(), in_use);
}

#[test]
fn a_refused_hotkey_names_the_action_that_owns_it() {
    let config = Config::default();
    let taken = config.convert_selection_hotkey;
    assert_eq!(
        config.hotkey_refusal(HotkeyAction::UndoLastWord, taken, "Ctrl + Shift + F7").unwrap(),
        "Tổ hợp Ctrl + Shift + F7 đang được dùng cho “Chuyển đổi vùng chọn”. Hãy chọn tổ hợp khác."
    );
    assert_eq!(config.hotkey_refusal(HotkeyAction::ConvertSelection, taken, ""), None);
}

#[test]
fn stored_hotkeys_without_a_modifier_are_repaired() {
    let bare = |shift, key_code| HotkeyCombo { ctrl: false, alt: false, shift, win_cmd: false, key_code };
    let stored = Config {
        switch_preset: SwitchPreset::Custom,
        custom_switch_hotkey: bare(false, 0x41),
        clipboard_convert_hotkey: bare(true, 0x42),
        convert_selection_hotkey: bare(false, 0x71),
        undo_last_word_hotkey: bare(false, 0),
        ..Config::default()
    };
    let loaded = Config::from_json_str(&text(&stored)).unwrap();
    assert_eq!(loaded.custom_switch_hotkey, HotkeyCombo::DEFAULT_CUSTOM_SWITCH);
    assert_eq!(loaded.clipboard_convert_hotkey, HotkeyCombo::DEFAULT_CLIPBOARD_CONVERT);
    assert_eq!(loaded.convert_selection_hotkey, stored.convert_selection_hotkey);
    assert_eq!(loaded.undo_last_word_hotkey, stored.undo_last_word_hotkey);

    let default_is_taken = Config {
        clipboard_convert_hotkey: bare(false, 0x42),
        undo_last_word_hotkey: HotkeyCombo::DEFAULT_CLIPBOARD_CONVERT,
        ..Config::default()
    };
    let loaded = Config::from_json_str(&text(&default_is_taken)).unwrap();
    assert_eq!(loaded.hotkey_for(HotkeyAction::ClipboardConvert), None);
    assert_eq!(loaded.clipboard_convert_hotkey, bare(false, 0));
    assert_eq!(loaded.undo_last_word_hotkey, HotkeyCombo::DEFAULT_CLIPBOARD_CONVERT);
}

#[test]
fn typed_shortcuts_prefer_the_exact_entry_and_stored_ones_keep_vietnamese_case() {
    let macros = [entry("đn", "x", true), entry("Đn", "y", true), entry("Vn", "z", false)];
    let find = |typed: &str| MacroEntry::find_typed(&macros, typed, |_| true);
    assert_eq!((find("đn"), find("Đn"), find("ĐN")), (Some(0), Some(1), Some(0)));
    assert_eq!(find("VN"), Some(2));
    assert_eq!(MacroEntry::find_typed(&macros, "vn", |m| m.enabled), None);
    assert_ne!(MacroEntry::key("đn"), MacroEntry::key("Đn"));
    assert_eq!(MacroEntry::key(" VN "), MacroEntry::key("vn"));

    let mut engine = mskey_core::Engine::new(with_macros(macros.to_vec()));
    for (typed, expansion) in [("ddn", "x"), ("DDn", "y")] {
        for ch in typed.chars() {
            engine.process_key(ch);
        }
        let action = engine.process_delimiter(' ');
        assert!(format!("{action:?}").contains(expansion), "{typed}: {action:?}");
    }
}

#[test]
fn dictionary_import_ignores_a_byte_order_mark() {
    assert_eq!(
        Config::parse_user_dict_text("\u{FEFF}# MS Key User Dictionary\r\ndeskflow\r\n"),
        ["deskflow"]
    );
    assert_eq!(Config::parse_user_dict_text("\u{FEFF}deskflow\nabc\n"), ["deskflow", "abc"]);
}

#[test]
fn evkey_macros_split_at_the_first_separator() {
    let config =
        Config::import_evkey_tree("[macro]\nweb=https://a.vn\nhn:Hà Nội\neq:a=b\nurl:https://b.vn\n");
    assert_eq!(
        config.macros,
        [
            entry("web", "https://a.vn", true),
            entry("hn", "Hà Nội", true),
            entry("eq", "a=b", true),
            entry("url", "https://b.vn", true),
        ]
    );
}

#[test]
fn evkey_shortcuts_may_contain_an_equals_sign() {
    let import = |body: &str| Config::import_evkey_tree(&format!("[macro]\n{body}")).macros;
    let colon_lines = [("=>:⇒", "=>", "⇒"), ("!=:≠", "!=", "≠"), (">=:≥", ">=", "≥")];
    for (line, shortcut, expansion) in colon_lines {
        assert_eq!(import(line), [entry(shortcut, expansion, true)], "{line}");
    }
    assert_eq!(
        import("a=b:c\nvn:Việt Nam\nweb=https://a.vn\nl=k:https://b.vn"),
        [
            entry("a=b", "c", true),
            entry("vn", "Việt Nam", true),
            entry("web", "https://a.vn", true),
            entry("l=k", "https://b.vn", true),
        ]
    );
    assert_eq!(
        import("gio=8:30\nweb=https://a.vn\nvui=:)\n:)=cười"),
        [
            entry("gio", "8:30", true),
            entry("web", "https://a.vn", true),
            entry("vui", ":)", true),
            entry(":)", "cười", true),
        ]
    );
}

#[test]
fn macro_text_keeps_the_disabled_state() {
    let config = with_macros(vec![entry("on", "a", true), entry("off", "b:c\nd", false)]);
    let exported = config.format_macro_text();
    assert_eq!(exported, "# MS Key Macros v2\non:a\n#off off:b:c\\nd\n");
    assert_eq!(Config::parse_macro_text(&exported), config.macros);
    assert_eq!(
        Config::parse_macro_text("#off old comment: text\nvn:Việt Nam\n"),
        [entry("vn", "Việt Nam", true)]
    );
}

#[test]
fn macro_text_keeps_every_shortcut() {
    let config = with_macros(
        [
            "vn", ":)", "#1", ";mail", "a:b", r"\alpha", r"\:", r"end\", r"\nu", "#off x", " pad ",
            "two\nlines", "\u{FEFF}bom", "#", ":",
        ]
        .iter()
        .enumerate()
        .map(|(i, shortcut)| entry(shortcut, &format!("value:{i} "), i % 3 != 0))
        .collect(),
    );
    let exported = config.format_macro_text();
    assert_eq!(Config::parse_macro_text(&exported), config.macros);
    let windows_copy = format!("\u{FEFF}{}", exported.replace('\n', "\r\n"));
    assert_eq!(Config::parse_macro_text(&windows_copy), config.macros);
}

#[test]
fn macro_text_from_0_2_24_with_backslash_shortcuts_reads_the_same() {
    assert_eq!(
        Config::parse_macro_text("# MS Key Macros v2\n\\nu:ν\n\\\\x:a\\nb\n"),
        [entry(r"\nu", "ν", true), entry(r"\\x", "a\nb", true)]
    );
}

#[test]
fn rewriting_an_unversioned_sync_file_keeps_the_popups_off() {
    let mut old = serde_json::to_value(with_macros(Vec::new())).unwrap();
    let fields = old.as_object_mut().unwrap();
    fields.remove("config_version");
    fields.insert("show_switch_osd".into(), json!(true));
    fields.insert("show_caret_osd".into(), json!(true));
    let raw = old.to_string();
    let (base, _) = Config::load_json(&raw).unwrap();
    let changed = Config { modern_tone: false, ..base.clone() };
    let updated = changed.sync_file_update(Some(&text(&base)), Some(&raw)).unwrap();
    let reloaded = Config::from_json_str(&updated).unwrap();
    assert!(!reloaded.show_switch_osd);
    assert!(!reloaded.show_caret_osd);
    assert!(!reloaded.modern_tone);

    let turned_on = Config { show_switch_osd: true, ..base.clone() };
    let updated = turned_on.sync_file_update(Some(&text(&base)), Some(&raw)).unwrap();
    assert!(Config::from_json_str(&updated).unwrap().show_switch_osd);
}

#[test]
fn a_repaired_switch_hotkey_reaches_the_sync_file() {
    let clash = serde_json::to_value(HotkeyCombo::DEFAULT_CLIPBOARD_CONVERT).unwrap();
    for (name, stored) in [("clash", clash), ("clash_partial", json!({"ctrl": true, "shift": true}))] {
        let disk = Sandbox::new(name);
        let mut old = serde_json::to_value(disk.config()).unwrap();
        old["custom_switch_hotkey"] = stored;
        fs::write(disk.local(), old.to_string()).unwrap();
        fs::write(disk.shared(), old.to_string()).unwrap();

        let mut config = read(&disk.local());
        assert_eq!(config.custom_switch_hotkey, HotkeyCombo::DEFAULT_CUSTOM_SWITCH);
        config.switch_preset = SwitchPreset::Custom;
        disk.save(&config).unwrap();
        assert_eq!(read(&disk.shared()).custom_switch_hotkey, HotkeyCombo::DEFAULT_CUSTOM_SWITCH);

        let started = disk.start();
        assert_eq!(started, config);
        assert_eq!(
            started.hotkey_conflict(HotkeyAction::SwitchLanguage, started.custom_switch_hotkey),
            None
        );
    }
}

#[test]
fn a_switch_hotkey_in_use_in_the_sync_file_is_not_rewritten() {
    let shared = Config {
        switch_preset: SwitchPreset::Custom,
        custom_switch_hotkey: HotkeyCombo::DEFAULT_CLIPBOARD_CONVERT,
        ..with_macros(Vec::new())
    };
    let ours = Config { modern_tone: false, ..shared.clone() };
    let updated = ours.sync_file_update(Some(&text(&shared)), Some(&text(&shared))).unwrap();
    assert_eq!(Config::from_json_str(&updated).unwrap(), ours);
}

#[test]
fn sync_merge_keeps_shortcuts_that_differ_in_vietnamese_case() {
    let base = with_macros(vec![entry("đn", "x", true), entry("Đn", "y", true)]);
    let mut ours = base.clone();
    ours.macros[1].expansion = "z".into();
    let updated = ours.sync_file_update(Some(&text(&base)), Some(&text(&base))).unwrap();
    assert_eq!(Config::from_json_str(&updated).unwrap().macros, ours.macros);

    let mut fresh = with_macros(vec![entry("đn", "x", true)]);
    fresh.keep_user_data_from(&base);
    assert_eq!(fresh.macros, base.macros);
}

#[test]
fn deleting_an_item_works_when_the_sync_entry_omits_defaults() {
    let raw = json!({
        "sync_config_path": "shared.json",
        "config_version": 1,
        "macros": [
            {"shortcut": "vn", "expansion": "Việt Nam"},
            {"shortcut": "hn", "expansion": "Hà Nội", "future": 1},
            {"shortcut": 5}
        ],
        "profiles": [{"name": "Riêng"}],
    })
    .to_string();
    let (base, _) = Config::load_json(&raw).unwrap();
    assert_eq!((base.macros.len(), base.profiles.len()), (2, 1));
    let mut ours = base.clone();
    ours.macros.remove(0);
    ours.profiles.clear();
    let updated = ours.sync_file_update(Some(&text(&base)), Some(&raw)).unwrap();
    let value: Value = serde_json::from_str(&updated).unwrap();
    assert_eq!(
        value["macros"],
        json!([{"shortcut": "hn", "expansion": "Hà Nội", "future": 1}, {"shortcut": 5}])
    );
    assert_eq!(value["profiles"], json!([]));
}

#[test]
fn changes_saved_while_the_sync_file_is_unreachable_arrive_later() {
    let disk = Sandbox::new("offline");
    let mut config = disk.config();
    config.user_dict_words = vec!["a".into()];
    disk.save(&config).unwrap();
    assert_eq!(read(&disk.shared()).user_dict_words, ["a"]);

    let parked = disk.dir.join("parked.json");
    fs::rename(disk.shared(), &parked).unwrap();
    fs::create_dir(disk.shared()).unwrap();
    config.user_dict_words.push("b".into());
    config.modern_tone = false;
    assert!(disk.save(&config).is_err());
    fs::remove_dir(disk.shared()).unwrap();
    fs::rename(&parked, disk.shared()).unwrap();

    config.beep_on_switch = true;
    disk.save(&config).unwrap();
    let shared = read(&disk.shared());
    assert_eq!(shared.user_dict_words, ["a", "b"]);
    assert!(!shared.modern_tone);
    assert!(shared.beep_on_switch);
    assert_eq!(disk.start(), config);
}

#[test]
fn changes_that_cannot_be_written_to_the_sync_file_arrive_later() {
    let disk = Sandbox::new("readonly");
    let mut config = disk.config();
    config.user_dict_words = vec!["a".into(), "gone".into()];
    disk.save(&config).unwrap();
    let base_path = sync_base_path(&disk.local());
    let base = fs::read_to_string(&base_path).unwrap();

    let staged = disk.dir.join(format!("shared.json.{}.tmp", std::process::id()));
    fs::create_dir(&staged).unwrap();
    let writable = fs::metadata(disk.shared()).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(disk.shared(), read_only).unwrap();
    if fs::OpenOptions::new().write(true).open(disk.shared()).is_ok() {
        fs::set_permissions(disk.shared(), writable).unwrap();
        fs::remove_dir(&staged).unwrap();
        eprintln!("skipped: this user can write to read-only files");
        return;
    }
    config.user_dict_words = vec!["a".into(), "b".into()];
    let blocked = disk.save(&config);
    fs::set_permissions(disk.shared(), writable).unwrap();
    fs::remove_dir(&staged).unwrap();
    assert!(blocked.is_err());
    assert_eq!(fs::read_to_string(&base_path).unwrap(), base);
    assert_eq!(read(&disk.shared()).user_dict_words, ["a", "gone"]);

    disk.save(&config).unwrap();
    assert_eq!(read(&disk.shared()).user_dict_words, ["a", "b"]);
}

#[test]
fn an_item_received_from_the_sync_file_can_be_deleted_everywhere() {
    let disk = Sandbox::new("pullbase");
    disk.save(&Config { user_dict_words: vec!["a".into()], ..disk.config() }).unwrap();
    let shared = Config { user_dict_words: vec!["a".into(), "b".into()], ..disk.config() };
    fs::write(disk.shared(), text(&shared)).unwrap();

    let mut config = disk.start();
    assert_eq!(config.user_dict_words, ["a", "b"]);
    config.user_dict_words.pop();
    disk.save(&config).unwrap();
    assert_eq!(read(&disk.shared()).user_dict_words, ["a"]);
    assert_eq!(disk.start().user_dict_words, ["a"]);
}

#[test]
fn a_first_push_that_fails_is_still_remembered() {
    let disk = Sandbox::new("first");
    let unsynced = Config { sync_config_path: String::new(), ..Config::default() };
    fs::write(disk.local(), text(&unsynced)).unwrap();
    fs::create_dir(disk.shared()).unwrap();
    let mut config = disk.config();
    config.user_dict_words = vec!["a".into()];
    assert!(disk.save(&config).is_err());
    fs::remove_dir(disk.shared()).unwrap();
    fs::write(disk.shared(), text(&Config { user_dict_words: vec!["c".into()], ..disk.config() }))
        .unwrap();
    disk.save(&config).unwrap();
    assert_eq!(read(&disk.shared()).user_dict_words, ["c", "a"]);
}

#[test]
fn items_never_pushed_before_the_first_merge_base_reach_both_files() {
    let disk = Sandbox::new("upgrade");
    let shared = Config {
        user_dict_words: vec!["a".into(), "theirs".into(), "old".into()],
        ..disk.config()
    };
    fs::write(disk.shared(), text(&shared)).unwrap();
    age(&disk.shared(), 60);
    let mut config = disk.config();
    config.user_dict_words = vec!["a".into(), "old".into(), "mine".into()];
    config.macros = vec![entry("dc", "địa chỉ", true)];
    config.save_current_as_profile("Riêng");
    fs::write(disk.local(), text(&config)).unwrap();

    let mut started = disk.start();
    assert_eq!(started, config);
    started.modern_tone = !started.modern_tone;
    started.user_dict_words.remove(1);
    disk.save(&started).unwrap();
    let pushed = read(&disk.shared());
    assert_eq!(pushed.user_dict_words, ["a", "theirs", "mine"]);
    assert_eq!(pushed.macros, config.macros);
    assert_eq!(pushed.profiles, config.profiles);
    assert_eq!(pushed.modern_tone, started.modern_tone);

    let restarted = disk.start();
    assert_eq!(restarted.user_dict_words, ["a", "theirs", "mine"]);
    assert_eq!(restarted.macros, config.macros);
    assert_eq!(read(&disk.shared()), restarted);
}

#[test]
fn a_first_push_to_an_unreachable_file_keeps_unsent_items_and_deletions() {
    for restart_first in [false, true] {
        let disk = Sandbox::new(&format!("firstaway{restart_first}"));
        let mut config = disk.config();
        config.user_dict_words = vec!["a".into(), "old".into(), "mine".into()];
        fs::write(disk.local(), text(&config)).unwrap();
        fs::create_dir(disk.shared()).unwrap();
        config.user_dict_words.remove(1);
        assert!(disk.save(&config).is_err());
        fs::remove_dir(disk.shared()).unwrap();
        let other = Config {
            user_dict_words: vec!["a".into(), "old".into(), "theirs".into()],
            ..disk.config()
        };
        fs::write(disk.shared(), text(&other)).unwrap();

        if restart_first {
            config = disk.start();
            assert_eq!(config.user_dict_words, ["a", "theirs", "mine"]);
        }
        disk.save(&config).unwrap();
        assert_eq!(read(&disk.shared()).user_dict_words, ["a", "theirs", "mine"]);
        assert_eq!(disk.start().user_dict_words, ["a", "theirs", "mine"]);
    }
}

#[test]
fn starting_with_a_newer_sync_file_merges_unsent_changes() {
    let disk = Sandbox::new("start");
    let mut config = disk.config();
    config.user_dict_words = vec!["a".into(), "old".into()];
    disk.save(&config).unwrap();

    config.user_dict_words = vec!["a".into(), "old".into(), "mine".into()];
    fs::write(disk.local(), text(&config)).unwrap();
    age(&disk.local(), 60);
    let mut other = disk.config();
    other.user_dict_words = vec!["a".into(), "theirs".into()];
    other.modern_tone = false;
    fs::write(disk.shared(), text(&other)).unwrap();

    let started = disk.start();
    assert_eq!(started.user_dict_words, ["a", "theirs", "mine"]);
    assert!(!started.modern_tone);
    assert_eq!(read(&disk.local()), started);
    assert_eq!(disk.start(), started);

    disk.save(&started).unwrap();
    let shared = read(&disk.shared());
    assert_eq!(shared.user_dict_words, ["a", "theirs", "mine"]);
    assert!(!shared.modern_tone);
}

#[test]
fn starting_without_a_merge_base_follows_file_times_and_loses_no_user_data() {
    let disk = Sandbox::new("nobase");
    let local = Config { user_dict_words: vec!["mine".into()], ..disk.config() };
    let other = Config {
        user_dict_words: vec!["theirs".into()],
        modern_tone: false,
        ..disk.config()
    };
    fs::write(disk.local(), text(&local)).unwrap();
    fs::write(disk.shared(), text(&other)).unwrap();
    age(&disk.shared(), 60);
    assert_eq!(disk.start(), local);
    assert!(!sync_base_path(&disk.local()).exists());

    age(&disk.local(), 120);
    let started = disk.start();
    assert_eq!(started.user_dict_words, ["theirs", "mine"]);
    assert!(!started.modern_tone);
}

#[test]
fn a_missing_local_file_is_restored_from_the_sync_file() {
    let disk = Sandbox::new("nolocal");
    let shared = Config { user_dict_words: vec!["theirs".into()], ..disk.config() };
    fs::write(disk.shared(), text(&shared)).unwrap();
    let started = disk
        .config()
        .pull_from_sync_file(&disk.local(), &disk.shared())
        .unwrap()
        .unwrap();
    assert_eq!(started, shared);
    assert_eq!(read(&disk.local()), shared);
}

#[test]
fn a_damaged_sync_file_is_reported_and_left_alone() {
    let disk = Sandbox::new("damaged");
    let config = disk.config();
    fs::write(disk.shared(), "not json").unwrap();
    assert!(disk.save(&config).is_err());
    assert!(config.pull_from_sync_file(&disk.local(), &disk.shared()).is_err());
    assert_eq!(fs::read_to_string(disk.shared()).unwrap(), "not json");
    assert_eq!(read(&disk.local()), config);
}

#[test]
fn updates_are_not_offered_for_an_unsupported_platform() {
    let assets: Vec<ReleaseAsset> = [
        "MSKey-Setup-0.2.24-windows-x64.exe",
        "MSKey-0.2.24-windows-x64-portable.zip",
        "mskey_0.2.24_amd64.deb",
        "MSKey-0.2.24-linux-amd64.tar.gz",
        "mskey-cli-0.2.24-windows-x64.zip",
        "mskey-cli-0.2.24-linux-amd64.tar.gz",
        "mskey-cli-0.2.24-macos-universal.tar.gz",
    ]
    .iter()
    .map(|name| ReleaseAsset { name: (*name).into(), download_url: String::new(), size: 1 })
    .collect();
    for arch in ["arm", "x86", "riscv64", "aarch64"] {
        assert_eq!(preferred_windows_asset(&assets, arch, true), None, "{arch}");
        assert_eq!(preferred_windows_asset(&assets, arch, false), None, "{arch}");
        assert_eq!(preferred_linux_asset(&assets, arch, true), None, "{arch}");
        assert_eq!(preferred_linux_asset(&assets, arch, false), None, "{arch}");
        assert_eq!(preferred_cli_asset(&assets, "linux", arch), None, "{arch}");
    }
    assert_eq!(preferred_cli_asset(&assets, "freebsd", "x86_64"), None);
    for arch in ["x86_64", "AMD64", "x64"] {
        assert!(preferred_windows_asset(&assets, arch, true).is_some());
        assert!(preferred_linux_asset(&assets, arch, false).is_some());
        assert!(preferred_cli_asset(&assets, "linux", arch).is_some());
    }
    assert!(preferred_cli_asset(&assets, "macos", "aarch64").is_some());
}
