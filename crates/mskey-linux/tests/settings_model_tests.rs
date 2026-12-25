use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use mskey_core::update::ReleaseInfo;
use mskey_core::{
    Config, HoldEnglishKey, HotkeyAction, HotkeyCombo, InputMethod, MacroEntry, SwitchPreset, ThemeMode,
};
use mskey_linux::config_store::{load_config_at, save_config_at};
use mskey_linux::linux_extra::{NO_MACROS_IN_FILE, import_macro_text};
use mskey_linux::keyval::format_hotkey_linux;
use mskey_linux::settings_model::{
    Choice, HOLD_KEYS, Os, Page, System, Toggle, choice_options, delay_choices, fold, hold_key_choices,
    switch_shortcut_text,
};
use mskey_linux::settings_pages::{
    Action, Control, GroupView, MACRO_OFF, ONE_LINE_CHARS, RowId, UpdateView, ViewInput, chip_name, one_line,
    page_groups, same_shape, search_groups,
};
use mskey_linux::settings_state::{
    MacroAdd, SettingsState, checked_view, dialog_size, keep_preset_if_taken, macro_add_plan, profile_to_update,
    restored_defaults, window_size,
};

const OLD_WINDOW_FIELDS: &[&str] = &[
    "input_method",
    "charset",
    "active_profile",
    "profiles",
    "custom_keymap",
    "modern_tone",
    "free_tone",
    "auto_capitalize_sentence",
    "spelling_check",
    "auto_restore_wrong_word",
    "esc_restore",
    "smart_code_bypass",
    "allow_fjwz",
    "reedit_surrounding_word",
    "user_dict_words",
    "quick_w_to_u_horn",
    "quick_brackets",
    "quick_telex",
    "quick_start_consonant",
    "quick_end_consonant",
    "macros",
    "macro_enabled",
    "macro_when_english",
    "macro_trigger_tab_only",
    "switch_preset",
    "custom_switch_hotkey",
    "hold_english_key",
    "quick_capslock_switch",
    "clipboard_convert_hotkey",
    "convert_selection_hotkey",
    "undo_last_word_hotkey",
    "mechanism",
    "send_delay_ms",
    "use_clipboard_send",
    "paste_via_shift_insert",
    "standard_key_send",
    "fix_browser_suggest_1",
    "fix_browser_suggest_2",
    "disable_on_non_us_layout",
    "theme",
    "sync_config_path",
    "check_updates_on_start",
];

const OLD_WINDOW_SWITCHES: &[&str] =
    &["show_switch_osd", "show_caret_osd", "beep_on_switch", "auto_start", "show_on_startup"];

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("mskey-settings-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn config(&self) -> PathBuf {
        self.0.join("config.json")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn linux(wayland: bool) -> System {
    System { os: Os::Linux, wayland }
}

fn views(cfg: &Config, system: System) -> Vec<GroupView> {
    let update = UpdateView::default();
    let input = ViewInput { cfg, system, version: "1.2.3", update: &update, removed_macro: None, save_error: None };
    Page::ALL.into_iter().flat_map(|page| page_groups(page, &input)).collect()
}

fn row_ids(cfg: &Config, system: System) -> Vec<RowId> {
    views(cfg, system).iter().flat_map(|group| group.rows.iter().map(|row| row.id)).collect()
}

fn found(query: &str, cfg: &Config) -> Vec<GroupView> {
    let update = UpdateView::default();
    let input =
        ViewInput { cfg, system: linux(false), version: "1.2.3", update: &update, removed_macro: None, save_error: None };
    search_groups(query, &input)
}

fn sample_macros(count: usize) -> Vec<MacroEntry> {
    (0..count)
        .map(|index| MacroEntry { shortcut: format!("m{index}"), expansion: format!("Mục {index}"), enabled: true })
        .collect()
}

#[test]
fn every_field_of_the_old_window_has_a_row() {
    let reached: BTreeSet<&str> =
        row_ids(&Config::default(), linux(false)).into_iter().flat_map(RowId::fields).collect();
    for field in OLD_WINDOW_FIELDS.iter().chain(OLD_WINDOW_SWITCHES).copied() {
        assert!(reached.contains(field), "{field} has no row in the new window");
    }
    let actions: Vec<Action> = views(&Config::default(), linux(false))
        .iter()
        .flat_map(|group| group.rows.iter().flat_map(|row| row.buttons.iter().map(|button| button.action)))
        .collect();
    for action in [
        Action::SaveProfile,
        Action::EditKeys,
        Action::OpenDict,
        Action::MacroOpen,
        Action::MacroAdd,
        Action::MacroImport,
        Action::MacroExport,
        Action::OpenConverter,
        Action::SyncPick,
        Action::BackupImport,
        Action::BackupExport,
        Action::EvkeyImport,
        Action::OpenConfigDir,
        Action::RestoreDefaults,
        Action::Update,
    ] {
        assert!(actions.contains(&action), "{action:?} has no button");
    }
    assert!(row_ids(&Config::default(), linux(false)).contains(&RowId::Try));
}

#[test]
fn every_switch_choice_and_hotkey_round_trips_through_the_file() {
    let dir = TempDir::new("round-trip");
    assert!(save_config_at(&dir.config(), &Config::default()));
    let mut state = SettingsState::load(dir.config(), linux(false));
    for toggle in Toggle::ALL.iter().copied().filter(|toggle| toggle.is_shown(linux(false))) {
        let flipped = !toggle.get(&state.cfg);
        state.set_toggle(toggle, flipped);
        assert_eq!(toggle.get(&load_config_at(&dir.config())), flipped, "{}", toggle.field());
        assert_eq!(state.save_error, None);
    }
    for choice in Choice::ALL {
        let (labels, _) = choice_options(choice, &state.cfg, state.system);
        for label in labels.iter().rev() {
            let (options, _) = choice_options(choice, &state.cfg, state.system);
            let Some(index) = options.iter().position(|option| option == label) else {
                continue;
            };
            if state.choose(choice, index).is_err() {
                continue;
            }
            let (stored, active) = choice_options(choice, &load_config_at(&dir.config()), state.system);
            assert_eq!(&stored[active], label, "{}", choice.field());
        }
    }
    let combo = HotkeyCombo { ctrl: true, alt: true, shift: false, win_cmd: false, key_code: 0x4B };
    for (action, key_code) in [
        (HotkeyAction::SwitchLanguage, 0x4B),
        (HotkeyAction::ClipboardConvert, 0x4C),
        (HotkeyAction::ConvertSelection, 0x4D),
        (HotkeyAction::UndoLastWord, 0x4E),
    ] {
        let wanted = HotkeyCombo { key_code, ..combo };
        state.set_hotkey(action, wanted).unwrap();
        let stored = load_config_at(&dir.config());
        assert_eq!(mskey_linux::settings_model::hotkey_of(&stored, action), wanted);
    }
    assert_eq!(load_config_at(&dir.config()).switch_preset, SwitchPreset::Custom);

    let was_vietnamese = state.cfg.vietnamese_enabled;
    state.toggle_mode();
    assert_eq!(load_config_at(&dir.config()).vietnamese_enabled, !was_vietnamese);
    state.set_dark(true);
    assert_eq!(load_config_at(&dir.config()).theme, ThemeMode::Dark);
}

#[test]
fn profiles_macros_sync_and_defaults_are_stored_at_once() {
    let dir = TempDir::new("data");
    let start = Config { macros: sample_macros(3), sync_config_path: String::new(), ..Config::default() };
    assert!(save_config_at(&dir.config(), &start));
    let mut state = SettingsState::load(dir.config(), linux(false));

    state.save_profile("Công việc");
    assert!(load_config_at(&dir.config()).all_profile_names().iter().any(|name| name == "Công việc"));
    assert!(state.view().iter().flat_map(|group| &group.rows).any(|row| {
        row.id == RowId::Choice(Choice::Profile)
            && row.buttons.iter().map(|button| button.action).eq([Action::SaveProfile, Action::DeleteProfile])
    }));
    state.delete_profile();
    let stored = load_config_at(&dir.config());
    assert!(stored.profiles.is_empty());
    assert_eq!(stored.active_profile, Config::builtin_profile_names()[0]);

    state.go(Page::Macros);
    assert!(state.delete_macro(1));
    assert_eq!(load_config_at(&dir.config()).macros.len(), 2);
    let rows: Vec<RowId> = state.view().iter().flat_map(|group| group.rows.iter().map(|row| row.id)).collect();
    assert!(rows.contains(&RowId::MacroUndo));
    assert!(state.undo_macro());
    assert_eq!(load_config_at(&dir.config()).macros, sample_macros(3));
    assert!(!state.undo_macro());
    state.delete_macro(0);
    state.go(Page::Tone);
    assert!(state.removed_macros.is_empty());

    state.set_toggle(Toggle::ModernTone, !Config::default().modern_tone);
    state.restore_defaults();
    let stored = load_config_at(&dir.config());
    assert_eq!(stored.modern_tone, Config::default().modern_tone);
    assert_eq!(stored.macros.len(), 2);
}

#[test]
fn a_failed_save_keeps_the_value_and_a_retry_stores_it() {
    let dir = TempDir::new("save-failure");
    let blocker = dir.0.join("blocked");
    fs::write(&blocker, "not a folder").unwrap();
    let path = blocker.join("config.json");
    let mut state = SettingsState::new(path.clone(), Config::default(), 0, linux(false));
    let flipped = !Config::default().free_tone;

    state.set_toggle(Toggle::FreeTone, flipped);
    assert_eq!(state.cfg.free_tone, flipped);
    let reason = state.save_error.clone().expect("the failure is reported");
    assert!(reason.contains("blocked"), "{reason}");
    let view = state.view();
    assert_eq!((view[0].title.as_str(), view[0].rows.len()), ("", 1));
    assert_eq!(view[0].rows[0].id, RowId::SaveError);
    assert_eq!((view[0].rows[0].label.as_str(), &view[0].rows[0].sub), ("Chưa lưu được thay đổi", &reason));
    assert_eq!(view[0].rows[0].buttons[0].action, Action::RetrySave);
    assert_eq!(view[0].rows[0].buttons[0].label, "Thử lại");

    state.set_toggle(Toggle::MacroTab, true);
    assert!(!state.retry_save());
    assert_eq!((state.cfg.free_tone, state.cfg.macro_trigger_tab_only), (flipped, true));
    assert_eq!(state.reload(), None);

    fs::remove_file(&blocker).unwrap();
    fs::create_dir_all(&blocker).unwrap();
    let other = Config { beep_on_switch: true, ..Config::default() };
    assert!(save_config_at(&path, &other));
    assert!(state.retry_save());
    assert_eq!(state.save_error, None);
    let stored = load_config_at(&path);
    assert_eq!((stored.free_tone, stored.macro_trigger_tab_only, stored.beep_on_switch), (flipped, true, true));
    assert!(state.view().iter().all(|group| group.rows.iter().all(|row| row.id != RowId::SaveError)));
}

#[test]
fn a_change_made_elsewhere_is_shown_and_merged() {
    let dir = TempDir::new("external");
    assert!(save_config_at(&dir.config(), &Config::default()));
    let mut state = SettingsState::load(dir.config(), linux(false));
    assert_eq!(state.reload(), None);

    std::thread::sleep(std::time::Duration::from_millis(20));
    let outside = Config { vietnamese_enabled: false, input_method: InputMethod::Vni, ..Config::default() };
    assert!(save_config_at(&dir.config(), &outside));
    state.seen_mtime = 1;
    state.set_toggle(Toggle::Beep, true);
    let stored = load_config_at(&dir.config());
    assert_eq!((stored.input_method, stored.vietnamese_enabled, stored.beep_on_switch), (InputMethod::Vni, false, true));
    assert_eq!(state.cfg, stored);

    let later = Config { charset: mskey_core::Charset::Tcvn3, ..stored.clone() };
    assert!(save_config_at(&dir.config(), &later));
    state.seen_mtime = 1;
    assert_eq!(state.reload(), Some(stored));
    assert_eq!(state.cfg, later);
}

#[test]
fn search_ignores_case_and_tone_marks() {
    assert_eq!(fold("Đặt DẤU Tự Do"), "dat dau tu do");
    assert_eq!(fold("chi\u{0301}nh ta\u{0309}"), "chinh ta");
    let cfg = Config::default();
    let has = |query: &str, id: RowId| found(query, &cfg).iter().any(|group| group.rows.iter().any(|row| row.id == id));

    assert!(has("KIEM TRA CHINH TA", RowId::Toggle(Toggle::SpellingCheck)));
    assert!(has("kiểm tra", RowId::Toggle(Toggle::SpellingCheck)));
    assert!(has("oa, uy", RowId::Toggle(Toggle::ModernTone)));
    assert!(has("bo dau", RowId::Toggle(Toggle::FreeTone)));
    assert!(has("go tat", RowId::Toggle(Toggle::MacroTab)));
    assert!(has("dong bo", RowId::Sync));
    assert!(has("ibus", RowId::Toggle(Toggle::ClipboardSend)));
    assert!(!has("kiem tra", RowId::Toggle(Toggle::Beep)));

    let groups = found("chinh ta", &cfg);
    assert!(groups.iter().any(|group| group.title == "Dấu và chính tả · Chính tả"), "{groups:?}");
    let switches = groups.iter().flat_map(|group| &group.rows).filter(|row| matches!(row.control, Control::Switch(_)));
    assert!(switches.count() >= 6);

    let nothing = found("khong co gi nhu the", &cfg);
    assert_eq!(nothing.len(), 1);
    assert_eq!((nothing[0].rows[0].id, nothing[0].rows[0].label.as_str()), (RowId::NoMatch, "Không có cài đặt nào khớp"));
}

#[test]
fn search_returns_to_the_last_page_when_it_is_cleared() {
    let mut state = SettingsState::new(PathBuf::from("unused.json"), Config::default(), 0, linux(false));
    state.go(Page::Hotkeys);
    let page = state.view();
    state.set_query("go tat");
    assert!(state.is_searching());
    assert_ne!(state.view(), page);
    state.set_query("  ");
    assert!(!state.is_searching());
    assert_eq!((state.page, state.view()), (Page::Hotkeys, page));
}

#[test]
fn rows_without_effect_on_a_system_are_hidden_there() {
    let cfg = Config::default();
    let on_linux = row_ids(&cfg, linux(false));
    let on_windows = row_ids(&cfg, System { os: Os::Windows, wayland: false });
    let on_mac = row_ids(&cfg, System { os: Os::MacOs, wayland: false });
    let admin = RowId::Toggle(Toggle::RunAsAdmin);
    let reedit = RowId::Toggle(Toggle::Reedit);

    assert!(!on_linux.contains(&admin) && !on_linux.contains(&RowId::Quit) && !on_linux.contains(&RowId::Access));
    assert!(on_linux.contains(&reedit));
    assert!(on_windows.contains(&admin) && on_windows.contains(&RowId::Quit));
    assert!(!on_windows.contains(&reedit) && !on_windows.contains(&RowId::Access));
    assert!(on_mac.contains(&RowId::Access) && on_mac.contains(&RowId::Quit) && on_mac.contains(&reedit));
    assert!(!on_mac.contains(&admin));

    let notes = |system: System| -> Vec<String> {
        views(&cfg, system)
            .iter()
            .flat_map(|group| &group.rows)
            .filter(|row| row.sub.to_lowercase().contains("chỉ dùng với ibus"))
            .map(|row| row.id.name())
            .collect()
    };
    assert_eq!(
        notes(linux(false)),
        ["send_delay_ms", "use_clipboard_send", "paste_via_shift_insert", "fix_browser_suggest_1", "fix_browser_suggest_2"]
    );
    assert!(notes(System { os: Os::Windows, wayland: false }).is_empty());
}

#[test]
fn caps_lock_is_offered_on_wayland_only_when_it_is_already_chosen() {
    let keys = |wayland, current| -> Vec<HoldEnglishKey> {
        hold_key_choices(wayland, current).into_iter().map(|(key, _)| key).collect()
    };
    let all: Vec<HoldEnglishKey> = HOLD_KEYS.into_iter().map(|(key, _)| key).collect();
    assert_eq!(keys(false, HoldEnglishKey::None), all);
    assert_eq!(keys(true, HoldEnglishKey::CapsLock), all);
    for (current, _) in &HOLD_KEYS[..5] {
        assert_eq!(keys(true, *current), all[..5]);
    }
    let chosen = Config { hold_english_key: HoldEnglishKey::CapsLock, ..Config::default() };
    assert_eq!(choice_options(Choice::HoldKey, &chosen, linux(true)), (HOLD_KEYS.map(|(_, label)| label.to_string()).to_vec(), 5));
    assert_eq!(choice_options(Choice::HoldKey, &Config::default(), linux(true)).0.len(), 5);
}

#[test]
fn a_preset_used_by_another_hotkey_is_not_taken() {
    let base = Config { undo_last_word_hotkey: HotkeyCombo::ALT_Z, ..Config::default() };
    let mut edited = Config { switch_preset: SwitchPreset::AltZ, beep_on_switch: true, ..base.clone() };
    let reason = keep_preset_if_taken(&base, &mut edited).expect("the preset is refused");
    assert!(reason.contains(&format_hotkey_linux(HotkeyCombo::ALT_Z)), "{reason}");
    assert_eq!(edited, Config { beep_on_switch: true, ..base.clone() });

    let mut free = Config { switch_preset: SwitchPreset::CtrlSpace, ..base.clone() };
    assert_eq!(keep_preset_if_taken(&base, &mut free), None);
    assert_eq!(free.switch_preset, SwitchPreset::CtrlSpace);

    let stored = Config { switch_preset: SwitchPreset::AltZ, ..base.clone() };
    let mut same = Config { beep_on_switch: true, ..stored.clone() };
    assert_eq!(keep_preset_if_taken(&stored, &mut same), None);
    assert_eq!(same.switch_preset, SwitchPreset::AltZ);

    let dir = TempDir::new("preset");
    assert!(save_config_at(&dir.config(), &base));
    let mut state = SettingsState::load(dir.config(), linux(false));
    let alt_z = choice_options(Choice::SwitchPreset, &base, linux(false)).0.iter().position(|label| label == "Alt + Z");
    assert!(state.choose(Choice::SwitchPreset, alt_z.unwrap()).is_err());
    assert_eq!(state.cfg.switch_preset, base.switch_preset);
    assert_eq!(load_config_at(&dir.config()).switch_preset, base.switch_preset);
    let taken = state.set_hotkey(HotkeyAction::ClipboardConvert, HotkeyCombo::ALT_Z);
    assert!(taken.is_err());
    assert_eq!(state.cfg.clipboard_convert_hotkey, base.clipboard_convert_hotkey);
}

#[test]
fn restoring_defaults_keeps_the_sync_file_and_user_data() {
    let base = Config {
        sync_config_path: "/home/minh/sync.json".into(),
        modern_tone: !Config::default().modern_tone,
        macros: vec![MacroEntry { shortcut: "vn".into(), expansion: "Việt Nam".into(), enabled: true }],
        ..Config::default()
    };
    let next = restored_defaults(&base);
    assert_eq!(next.sync_config_path, base.sync_config_path);
    assert_eq!(next.macros, base.macros);
    assert_eq!(next.modern_tone, Config::default().modern_tone);
}

#[test]
fn the_macro_page_lists_five_entries_and_the_total() {
    let update = UpdateView::default();
    let rows = |cfg: &Config, removed: Option<&str>| {
        let input = ViewInput {
            cfg,
            system: linux(false),
            version: "1.2.3",
            update: &update,
            removed_macro: removed,
            save_error: None,
        };
        page_groups(Page::Macros, &input).remove(0).rows
    };
    let many = Config { macros: sample_macros(8), ..Config::default() };
    let shown = rows(&many, None);
    assert_eq!(shown.len(), 6);
    assert_eq!(shown[0].control, Control::Chip("m0".into()));
    assert_eq!((shown[0].label.as_str(), shown[0].buttons[0].action), ("Mục 0", Action::MacroDelete(0)));
    assert_eq!(shown[5].label, "8 mục");
    let labels: Vec<&str> = shown[5].buttons.iter().map(|button| button.label.as_str()).collect();
    assert_eq!(labels, ["Mở bảng", "Thêm", "Nhập", "Xuất"]);

    let none = rows(&Config::default(), Some("vn"));
    assert_eq!(none[0].buttons[0].label, "Hoàn tác");
    assert_eq!(none[1].label, "Chưa có mục nào");
    assert_eq!(none[1].buttons.len(), 4);

    let wrapped = Config {
        macros: vec![MacroEntry { shortcut: "dc".into(), expansion: "Số 1\nPhố  Huế".into(), enabled: true }],
        ..Config::default()
    };
    assert_eq!(rows(&wrapped, None)[0].label, "Số 1 Phố Huế");
}

#[test]
fn the_page_is_updated_in_place_only_while_its_rows_stay_the_same() {
    let base = Config { macros: sample_macros(2), ..Config::default() };
    let flipped = Config { macro_enabled: !base.macro_enabled, vietnamese_enabled: false, ..base.clone() };
    let fewer = Config { macros: sample_macros(1), ..base.clone() };
    assert!(same_shape(&views(&base, linux(false)), &views(&flipped, linux(false))));
    assert!(!same_shape(&views(&base, linux(false)), &views(&fewer, linux(false))));
    let odd_delay = Config { send_delay_ms: 7, ..base.clone() };
    assert_eq!(delay_choices(7), [0, 5, 7, 10]);
    assert!(!same_shape(&views(&base, linux(false)), &views(&odd_delay, linux(false))));
}

#[test]
fn the_mode_key_shows_the_shortcut_in_use() {
    assert_eq!(switch_shortcut_text(&Config::default()), "Ctrl + Shift");
    let custom = Config {
        switch_preset: SwitchPreset::Custom,
        custom_switch_hotkey: HotkeyCombo::ALT_Z,
        ..Config::default()
    };
    assert_eq!(switch_shortcut_text(&custom), format_hotkey_linux(HotkeyCombo::ALT_Z));
}

#[test]
fn the_window_starts_at_720_by_640_and_stays_on_the_screen() {
    assert_eq!(window_size(1.0, None), ((720, 640), (640, 480)));
    assert_eq!(window_size(1.5, Some((3840, 2160))), ((1080, 960), (960, 720)));
    assert_eq!(window_size(2.0, Some((1366, 768))), ((1366, 768), (1280, 768)));
    assert_eq!(window_size(1.0, Some((600, 400))), ((600, 400), (600, 400)));
}

#[test]
fn the_update_row_offers_the_install_once_a_newer_release_is_found() {
    let release = |version: &str| ReleaseInfo {
        tag_name: format!("v{version}"),
        version: version.to_string(),
        html_url: String::new(),
        body: String::new(),
        assets: Vec::new(),
    };
    let newer = checked_view("1.0.0", &Ok(release("1.2.0")));
    assert_eq!((newer.button.as_str(), newer.enabled), ("Cài bản 1.2.0", true));
    let same = checked_view("1.2.0", &Ok(release("1.2.0")));
    assert_eq!((same.button.as_str(), same.status.as_str()), ("Kiểm tra bản mới", "Đang dùng bản mới nhất"));
    let failed = checked_view("1.2.0", &Err("mất mạng".to_string()));
    assert!(failed.status.contains("mất mạng") && failed.enabled);
}

#[test]
fn a_huge_expansion_is_shown_as_one_short_line() {
    let huge = format!("Kính gửi  Quý khách\n{}", "nội dung dài ".repeat(90_000));
    assert!(huge.len() > 1_000_000);
    let started = std::time::Instant::now();
    for _ in 0..200 {
        assert!(one_line(&huge).chars().count() <= ONE_LINE_CHARS + 1);
    }
    let cfg = Config {
        macros: vec![MacroEntry { shortcut: "kg".into(), expansion: huge.clone(), enabled: true }],
        ..Config::default()
    };
    let mut state = SettingsState::new(PathBuf::from("unused.json"), cfg, 0, linux(false));
    state.go(Page::Macros);
    for _ in 0..50 {
        state.view();
    }
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "took {:?}", started.elapsed());
    let shown = one_line(&huge);
    assert!(shown.starts_with("Kính gửi Quý khách nội dung dài") && shown.ends_with('…'), "{shown}");
    assert_eq!(shown.chars().count(), ONE_LINE_CHARS + 1);
    assert_eq!(state.view()[0].rows[0].label, shown);
    assert_eq!(one_line("  Số 1\n\tPhố  Huế  "), "Số 1 Phố Huế");
    assert_eq!(one_line(&"a".repeat(ONE_LINE_CHARS)), "a".repeat(ONE_LINE_CHARS));
    assert_eq!(one_line(&"a".repeat(ONE_LINE_CHARS + 1)), format!("{}…", "a".repeat(ONE_LINE_CHARS)));
}

#[test]
fn a_macro_that_is_switched_off_says_so() {
    let cfg = Config {
        macros: vec![
            MacroEntry { shortcut: "vn".into(), expansion: "Việt Nam".into(), enabled: true },
            MacroEntry { shortcut: "ck".into(), expansion: "Chuyển khoản".into(), enabled: false },
        ],
        ..Config::default()
    };
    let mut state = SettingsState::new(PathBuf::from("unused.json"), cfg, 0, linux(false));
    state.go(Page::Macros);
    let rows = state.view().remove(0).rows;
    assert_eq!((rows[0].sub.as_str(), rows[1].sub.as_str()), ("", MACRO_OFF));
    assert_eq!(MACRO_OFF, "Đang tắt");
    assert_eq!(chip_name("ck", &rows[1].sub), "Từ viết tắt ck, đang tắt");
    assert_eq!(chip_name("vn", &rows[0].sub), "Từ viết tắt vn");
}

#[test]
fn searching_for_the_test_field_finds_it() {
    let cfg = Config::default();
    for query in ["gõ thử", "go thu", "GÕ THỬ"] {
        let rows: Vec<RowId> = found(query, &cfg).iter().flat_map(|group| group.rows.iter().map(|row| row.id)).collect();
        assert!(rows.contains(&RowId::Try), "{query} found {rows:?}");
    }
}

#[test]
fn choosing_the_value_already_in_use_writes_nothing() {
    let dir = TempDir::new("no-op");
    assert!(save_config_at(&dir.config(), &Config::default()));
    let mut state = SettingsState::load(dir.config(), linux(false));
    fs::remove_file(dir.config()).unwrap();
    let (_, active) = choice_options(Choice::Charset, &state.cfg, linux(false));
    state.choose(Choice::Charset, active).unwrap();
    state.set_toggle(Toggle::FreeTone, Config::default().free_tone);
    let same = state.cfg.clone();
    state.commit(&same, &same);
    assert!(!dir.config().exists(), "an unchanged value was written to the file");
    assert_eq!(state.save_error, None);

    state.set_toggle(Toggle::FreeTone, !Config::default().free_tone);
    assert_eq!(load_config_at(&dir.config()).free_tone, !Config::default().free_tone);
    fs::remove_file(dir.config()).unwrap();
    assert!(state.retry_save());
    assert!(dir.config().exists(), "a retry must always write");
}

#[test]
fn an_outside_change_still_shows_while_a_save_is_failing() {
    let dir = TempDir::new("unsaved-reload");
    let path = dir.0.join("cfg").join("config.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    assert!(save_config_at(&path, &Config::default()));
    let mut state = SettingsState::load(path.clone(), linux(false));
    let stored = fs::read(&path).unwrap();

    fs::remove_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path.parent().unwrap(), "not a folder").unwrap();
    state.set_toggle(Toggle::Beep, true);
    assert!(state.save_error.is_some() && state.has_unsaved_changes());

    fs::remove_file(path.parent().unwrap()).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, &stored).unwrap();
    let outside = Config { input_method: InputMethod::Vni, ..Config::default() };
    assert!(save_config_at(&path, &outside));
    state.seen_mtime = 1;
    let before = state.reload().expect("the outside change is shown");
    assert_eq!(before.input_method, Config::default().input_method);
    assert_eq!((state.cfg.input_method, state.cfg.beep_on_switch), (InputMethod::Vni, true));
    assert!(state.has_unsaved_changes(), "the unsaved change was dropped");
    assert_eq!(load_config_at(&path).beep_on_switch, Config::default().beep_on_switch);

    assert_eq!(state.close_blocker(), None);
    let saved = load_config_at(&path);
    assert_eq!((saved.input_method, saved.beep_on_switch), (InputMethod::Vni, true));
    assert!(!state.has_unsaved_changes());
}

#[test]
fn closing_with_a_change_that_cannot_be_saved_is_reported() {
    let dir = TempDir::new("close-blocked");
    let blocker = dir.0.join("blocked");
    fs::write(&blocker, "not a folder").unwrap();
    let mut state = SettingsState::new(blocker.join("config.json"), Config::default(), 0, linux(false));
    assert_eq!(state.close_blocker(), None);
    state.set_toggle(Toggle::Beep, true);
    let reason = state.close_blocker().expect("the window must not close silently");
    assert!(reason.contains("blocked"), "{reason}");
    assert!(state.has_unsaved_changes());
}

#[test]
fn every_deleted_macro_can_be_brought_back_in_turn() {
    let dir = TempDir::new("undo-stack");
    let start = Config { macros: sample_macros(4), ..Config::default() };
    assert!(save_config_at(&dir.config(), &start));
    let mut state = SettingsState::load(dir.config(), linux(false));
    state.go(Page::Macros);
    assert!(state.delete_macro(1));
    assert!(state.delete_macro(1));
    assert!(state.delete_macro(0));
    assert_eq!(state.cfg.macros, vec![sample_macros(4)[3].clone()]);
    let undo_label = |state: &SettingsState| {
        state.view().iter().flat_map(|group| &group.rows).find(|row| row.id == RowId::MacroUndo).map(|row| row.label.clone())
    };
    assert!(undo_label(&state).is_some_and(|label| label.contains("m0")));
    assert!(state.undo_macro());
    assert!(undo_label(&state).is_some_and(|label| label.contains("m2")));
    assert!(state.undo_macro());
    assert!(state.undo_macro());
    assert_eq!(load_config_at(&dir.config()).macros, sample_macros(4));
    assert_eq!(undo_label(&state), None);
    assert!(!state.undo_macro());
}

#[test]
fn dialogs_follow_the_scale_and_stay_inside_the_work_area() {
    assert_eq!(dialog_size(520, 480, 1.0, None), (520, 480));
    assert_eq!(dialog_size(520, 480, 1.5, Some((1920, 1080))), (780, 720));
    assert_eq!(dialog_size(520, 480, 2.0, Some((1280, 720))), (1040, 720));
    assert_eq!(dialog_size(600, 420, 2.0, Some((1024, 700))), (1024, 700));
    assert_eq!(dialog_size(400, 0, 1.5, Some((1920, 1080))), (600, -1));
}

#[test]
fn adding_a_macro_is_checked_before_anything_is_stored() {
    let macros = vec![MacroEntry { shortcut: "VN".into(), expansion: "Việt Nam".into(), enabled: false }];
    assert_eq!(macro_add_plan(&macros, "brb", "quay lại ngay"), MacroAdd::Adds);
    assert_eq!(
        macro_add_plan(&macros, " vn ", "Vietnam"),
        MacroAdd::Replaces { shortcut: "VN".into(), current: "Việt Nam".into() }
    );
    assert!(matches!(macro_add_plan(&macros, "  ", "x"), MacroAdd::Refused { field: 0, .. }));
    assert!(matches!(macro_add_plan(&macros, "brb", ""), MacroAdd::Refused { field: 1, .. }));
    let MacroAdd::Refused { field, reason } = macro_add_plan(&macros, "xin chao", "Xin chào") else {
        panic!("a shortcut with a space was accepted");
    };
    assert_eq!(field, 0);
    assert!(reason.contains("khoảng trắng"), "{reason}");
}

#[test]
fn saving_a_profile_offers_the_profile_in_use() {
    let mut cfg = Config::default();
    assert_eq!(profile_to_update(&cfg), "");
    cfg.save_current_as_profile("Công việc");
    assert_eq!(profile_to_update(&cfg), "Công việc");
    cfg.active_profile = Config::builtin_profile_names()[0].to_string();
    assert_eq!(profile_to_update(&cfg), "");
}

#[test]
fn a_file_without_macros_changes_nothing_wherever_it_is_imported() {
    let mut macros = sample_macros(2);
    for raw in ["", "\n\n", "# chỉ có ghi chú\n"] {
        assert_eq!(import_macro_text(&mut macros, raw), (false, NO_MACROS_IN_FILE.to_string()), "{raw:?}");
    }
    assert_eq!(macros, sample_macros(2));
    let text = Config { macros: sample_macros(3), ..Config::default() }.format_macro_text();
    let (has_entries, message) = import_macro_text(&mut macros, &text);
    assert!(has_entries);
    assert_eq!(message, "Đã nhập 3 mục gõ tắt.");
    assert_eq!(macros.len(), 3);
}

#[test]
fn the_window_uses_one_spelling_and_plain_button_labels() {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut checked = 0;
    for entry in fs::read_dir(&src).unwrap() {
        let file = entry.unwrap().path();
        let name = file.file_name().unwrap().to_string_lossy().to_string();
        if !(name.starts_with("gtk_") || name.starts_with("settings_") || name == "linux_extra.rs") {
            continue;
        }
        checked += 1;
        for (index, line) in fs::read_to_string(&file).unwrap().lines().enumerate() {
            let lower = line.to_lowercase();
            for old in ["xóa", "hủy", "chuẩn hóa"] {
                assert!(!lower.contains(old), "{name}:{} still spells “{old}”: {line}", index + 1);
            }
            assert!(!(line.contains("make_button(") && line.contains("...")), "{name}:{} has a label ending in dots", index + 1);
            assert!(!line.contains("  ->  "), "{name}:{} draws an arrow with ASCII", index + 1);
        }
    }
    assert!(checked > 15, "only {checked} files were checked");
}
