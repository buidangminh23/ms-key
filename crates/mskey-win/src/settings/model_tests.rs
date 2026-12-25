use mskey_core::{Config, HotkeyAction, HotkeyCombo, MacroEntry, SwitchPreset};
use serde_json::Value;

use super::model::*;

fn row_index(kind: Kind) -> Option<usize> {
    ROWS.iter().position(|row| row.kind == kind)
}

fn facts<'a>(cfg: &'a Config, update: &'a UpdateUi) -> Facts<'a> {
    Facts { cfg, elevated: false, save_error: None, deleted_macro: None, update }
}

fn changed_fields(before: &Config, after: &Config) -> Vec<String> {
    let (Value::Object(before), Value::Object(after)) =
        (serde_json::to_value(before).unwrap(), serde_json::to_value(after).unwrap())
    else {
        panic!("a config is an object");
    };
    before.iter().filter(|(name, value)| after.get(*name) != Some(value)).map(|(name, _)| name.clone()).collect()
}

fn reachable_fields() -> Vec<String> {
    let mut fields = vec!["vietnamese_enabled".to_string(), "sync_config_path".to_string()];
    let base = Config::default();
    for row in ROWS.iter().filter(|row| row.systems & THIS_SYSTEM != 0) {
        let mut next = base.clone();
        match row.kind {
            Kind::Toggle(toggle) => toggle.set(&mut next, !toggle.get(&base)),
            Kind::Choice(choice) => {
                let other = (choice.selected(&base) + 1) % choice.options(&base).len();
                assert!(choice.select(&mut next, other), "{choice:?}");
            }
            Kind::Segments => assert!(Choice::Method.select(&mut next, 1)),
            Kind::Keys(action) => {
                let combo = HotkeyCombo { key_code: 0x4D, ..hotkey_of(&base, action) };
                set_hotkey(&mut next, action, combo);
                next.switch_preset = base.switch_preset;
            }
            _ => continue,
        }
        let changed = changed_fields(&base, &next);
        let whole_profile = row.kind == Kind::Choice(Choice::Profile) && changed.iter().any(|name| name == "active_profile");
        assert!(changed.len() == 1 || whole_profile, "{:?} changed {changed:?}", row.kind);
        fields.extend(changed);
    }
    fields
}

#[test]
fn every_setting_of_the_old_window_is_still_reachable() {
    let reachable = reachable_fields();
    for field in [
        "vietnamese_enabled", "charset", "input_method", "mechanism", "modern_tone", "free_tone", "allow_fjwz",
        "auto_capitalize_sentence", "use_clipboard_send", "standard_key_send", "spelling_check",
        "auto_restore_wrong_word", "disable_on_non_us_layout", "fix_browser_suggest_1", "fix_browser_suggest_2",
        "smart_code_bypass", "macro_enabled", "macro_when_english", "macro_trigger_tab_only", "quick_w_to_u_horn",
        "quick_brackets", "quick_telex", "quick_start_consonant", "quick_end_consonant", "esc_restore",
        "switch_preset", "custom_switch_hotkey", "clipboard_convert_hotkey", "undo_last_word_hotkey",
        "convert_selection_hotkey", "beep_on_switch", "show_switch_osd", "show_caret_osd", "paste_via_shift_insert",
        "send_delay_ms", "auto_start", "run_as_admin", "show_on_startup", "theme", "hold_english_key",
        "quick_capslock_switch", "check_updates_on_start", "active_profile", "sync_config_path",
    ] {
        assert!(reachable.iter().any(|name| name == field), "{field} has no control");
    }
    let commands: Vec<Cmd> = ROWS.iter().flat_map(|row| row.buttons.iter().copied()).collect();
    for cmd in [
        Cmd::SaveProfile, Cmd::EditCustomKeys, Cmd::OpenDictionary, Cmd::OpenMacros, Cmd::ImportMacros,
        Cmd::ExportMacros, Cmd::OpenConverter, Cmd::RelaunchAdmin, Cmd::PickSyncFile, Cmd::ImportBackup,
        Cmd::ExportBackup, Cmd::ImportEvkey, Cmd::OpenConfigDir, Cmd::RestoreDefaults, Cmd::CheckUpdate, Cmd::Quit,
    ] {
        assert!(commands.contains(&cmd), "{cmd:?} has no button");
    }
}

#[test]
fn every_switch_and_choice_round_trips() {
    let base = Config { send_delay_ms: 7, ..Config::default() };
    for row in ROWS {
        match row.kind {
            Kind::Toggle(toggle) => {
                let mut cfg = base.clone();
                toggle.set(&mut cfg, !toggle.get(&base));
                assert_eq!(toggle.get(&cfg), !toggle.get(&base), "{toggle:?}");
                toggle.set(&mut cfg, toggle.get(&base));
                assert_eq!(cfg, base, "{toggle:?}");
            }
            Kind::Choice(choice) => round_trip(choice, &base),
            Kind::Segments => round_trip(Choice::Method, &base),
            _ => {}
        }
    }
}

fn round_trip(choice: Choice, base: &Config) {
    let start = choice.selected(base);
    for idx in 0..choice.options(base).len() {
        let mut cfg = base.clone();
        let changed = choice.select(&mut cfg, idx);
        assert!(changed == (idx != start) || choice == Choice::Profile, "{choice:?} {idx}");
        if choice == Choice::Delay {
            assert_eq!(cfg.send_delay_ms, [0, 5, 7, 10][idx]);
        } else {
            assert_eq!(choice.selected(&cfg), idx, "{choice:?} {idx}");
        }
    }
    let mut cfg = base.clone();
    assert!(!choice.select(&mut cfg, 99), "{choice:?}");
    assert_eq!(&cfg, base);
}

#[test]
fn a_delay_outside_the_presets_is_listed_as_it_is() {
    for (idx, preset) in [0, 5, 10].into_iter().enumerate() {
        assert_eq!(delay_choices(preset), (vec![0, 5, 10], idx));
    }
    assert_eq!(delay_choices(3), (vec![0, 3, 5, 10], 1));
    assert_eq!(delay_choices(40), (vec![0, 5, 10, 40], 3));
    let cfg = Config { send_delay_ms: 3, ..Config::default() };
    assert_eq!(Choice::Delay.options(&cfg), ["0 ms", "3 ms", "5 ms", "10 ms"]);
}

#[test]
fn search_ignores_case_and_accents() {
    assert_eq!(fold("Chính tả"), "chinh ta");
    assert_eq!(fold("ĐẶT DẤU"), "dat dau");
    assert_eq!(fold("Đưa về mặc định"), "dua ve mac dinh");
    assert_eq!(fold("o\u{0302}\u{0301}"), "o");
    assert_eq!(fold("Ctrl + Shift"), "ctrl + shift");
    let (cfg, update) = (Config::default(), UpdateUi::default());
    let facts = facts(&cfg, &update);
    let titles = |typed: &str| -> Vec<String> {
        sections(&scope_of(Page::Typing, typed), &facts).into_iter().map(|section| section.title).collect()
    };
    assert_eq!(titles("chinh ta"), ["Dấu và chính tả · Bỏ dấu", "Dấu và chính tả · Chính tả", "Dấu và chính tả · Gõ nhanh"]);
    assert_eq!(titles("  CHÍNH TẢ "), titles("chinh ta"));
    assert_eq!(titles("dong bo"), ["Hệ thống · Dữ liệu"]);
    assert_eq!(titles("edge"), ["Tương thích · Trình duyệt và ứng dụng"]);
    assert!(titles("zzz").is_empty());
    assert_eq!(scope_of(Page::Macros, "   "), Scope::Page(Page::Macros));
    let found = sections(&scope_of(Page::Typing, "cuoi tu"), &facts);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].rows.iter().map(|idx| ROWS[*idx].label).collect::<Vec<_>>(), ["Đặt dấu tự do"]);
}

#[test]
fn rows_without_effect_on_windows_are_hidden() {
    let (cfg, update) = (Config { run_as_admin: true, ..Config::default() }, UpdateUi::default());
    let facts = facts(&cfg, &update);
    let mut shown = Vec::new();
    for page in Page::ALL {
        shown.extend(sections(&Scope::Page(page), &facts).into_iter().flat_map(|section| section.rows));
    }
    let kinds: Vec<Kind> = shown.iter().map(|idx| ROWS[*idx].kind).collect();
    assert!(!kinds.contains(&Kind::Toggle(Toggle::ReeditWord)));
    assert!(!kinds.contains(&Kind::Plain(Info::Accessibility)));
    for kind in [Kind::Toggle(Toggle::RunAsAdmin), Kind::Plain(Info::Relaunch), Kind::Plain(Info::Quit)] {
        assert!(kinds.contains(&kind), "{kind:?}");
    }
    for typed in ["con tro", "tro nang", "sua tiep"] {
        let found = sections(&scope_of(Page::Typing, typed), &facts);
        let kinds: Vec<Kind> = found.iter().flat_map(|section| &section.rows).map(|idx| ROWS[*idx].kind).collect();
        assert!(!kinds.contains(&Kind::Toggle(Toggle::ReeditWord)), "{typed}");
        assert!(!kinds.contains(&Kind::Plain(Info::Accessibility)), "{typed}");
    }
    let elevated = Facts { elevated: true, ..facts };
    assert!(!elevated.shows(&ROWS[row_index(Kind::Plain(Info::Relaunch)).unwrap()]));
}

#[test]
fn rows_that_depend_on_the_state_come_and_go() {
    let update = UpdateUi::default();
    let entry = |shortcut: &str, expansion: &str| MacroEntry {
        shortcut: shortcut.into(),
        expansion: expansion.into(),
        enabled: true,
    };
    let mut cfg = Config { macros: vec![entry("vn", "Việt Nam"), entry("dc", "Địa\nchỉ")], ..Config::default() };
    let shown = |cfg: &Config, facts: &dyn Fn(&Config) -> Vec<Kind>| facts(cfg);
    let macro_rows = |cfg: &Config| -> Vec<Kind> {
        let facts = facts(cfg, &update);
        sections(&Scope::Page(Page::Macros), &facts)[0].rows.iter().map(|idx| ROWS[*idx].kind).collect()
    };
    assert_eq!(shown(&cfg, &macro_rows), [Kind::Macro(0), Kind::Macro(1), Kind::Plain(Info::MacroFooter)]);
    let footer = &ROWS[row_index(Kind::Plain(Info::MacroFooter)).unwrap()];
    assert_eq!(facts(&cfg, &update).label(footer), "2 mục");
    assert_eq!(facts(&cfg, &update).label(&ROWS[row_index(Kind::Macro(1)).unwrap()]), "Địa chỉ");
    cfg.macros = (0..9).map(|n| entry(&format!("m{n}"), "x")).collect();
    assert_eq!(macro_rows(&cfg).len(), QUICK_MACROS + 1);
    cfg.macros.clear();
    assert_eq!(macro_rows(&cfg), [Kind::Plain(Info::MacroFooter)]);
    assert_eq!(facts(&cfg, &update).label(footer), "Chưa có mục nào");

    let failing = Facts { save_error: Some("đĩa đầy"), deleted_macro: Some("vn"), ..facts(&cfg, &update) };
    for page in Page::ALL {
        let first = &sections(&Scope::Page(page), &failing)[0];
        assert_eq!(first.rows, [0], "{page:?}");
        assert_eq!((first.title.as_str(), ROWS[0].label), ("", "Chưa lưu được thay đổi"));
        assert_eq!(failing.sub(&ROWS[0]), "đĩa đầy");
        assert_eq!(failing.button_label(Cmd::RetrySave), "Thử lại");
        assert_eq!(failing.button_name(Cmd::RetrySave, &ROWS[0]), "Thử lại lưu thay đổi");
    }
    assert!(failing.shows(&ROWS[row_index(Kind::Plain(Info::MacroUndo)).unwrap()]));
    assert!(!facts(&cfg, &update).shows_button(Cmd::DeleteProfile));
    assert!(!facts(&cfg, &update).shows_button(Cmd::StopSync));
    cfg.save_current_as_profile("Riêng");
    cfg.sync_config_path = "D:\\mskey.json".into();
    assert!(facts(&cfg, &update).shows_button(Cmd::DeleteProfile));
    assert!(facts(&cfg, &update).shows_button(Cmd::StopSync));
    assert!(delete_active_profile(&mut cfg));
    assert_eq!((cfg.profiles.len(), cfg.active_profile.as_str()), (0, "Mặc định"));
    assert!(!delete_active_profile(&mut cfg));
}

#[test]
fn the_switch_shortcut_under_the_mode_key_follows_the_config() {
    let mut cfg = Config::default();
    assert_eq!(switch_shortcut(&cfg), "Ctrl + Shift");
    cfg.switch_preset = SwitchPreset::ShiftShift;
    assert_eq!(switch_shortcut(&cfg), "Shift + Shift");
    set_hotkey(&mut cfg, HotkeyAction::SwitchLanguage, HotkeyCombo { key_code: 0x56, ..HotkeyCombo::ALT_Z });
    assert_eq!(cfg.switch_preset, SwitchPreset::Custom);
    assert_eq!(switch_shortcut(&cfg), "Alt + V");
}
