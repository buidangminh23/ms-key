use std::fs;
use std::time::Duration;

use mskey_core::update::{ReleaseAsset, ReleaseInfo};
use mskey_core::{
    Config, HoldEnglishKey, HotkeyCombo, InputMethod, MacroEntry, Mechanism,
    SwitchPreset,
};
use mskey_linux::config_store::{
    adopt_sync_file, load_config_at, parse_ibus_bus_file, preferred_autostart_exe, render_autostart_desktop_entry,
    sync_linux_autostart_at, parse_tz_offset, parse_x11_wm_class,
    render_ibus_component_xml, resolve_sync_config_path, save_config_at,
};
use mskey_linux::ibus_logic::{
    IBUS_CAP_PREEDIT_TEXT, IBUS_CAP_SURROUNDING_TEXT, IbusOp, IbusSession,
};
use mskey_linux::keyval::{
    HotkeySignal, HotkeyTracker, IBUS_CONTROL_MASK, IBUS_MOD1_MASK, IBUS_RELEASE_MASK,
    IBUS_SHIFT_MASK, KEY_BACKSPACE, KEY_CAPS_LOCK, KEY_CONTROL_L, KEY_ESCAPE, KEY_KP_SPACE,
    KEY_LEFT, KEY_RETURN, KEY_RIGHT, KEY_SHIFT_L, KEY_TAB, format_hotkey_linux,
    gdk_keyval_matches_vk, gdk_keyval_to_vk, keyval_to_char,
};
use mskey_linux::linux_extra::{
    format_update_check_message, is_browser_app, is_terminal_app,
    is_us_xkb_layout, linux_downloads_dir, parse_gnome_eval_class, parse_gnome_mru_xkb,
    parse_hypr_active_class, parse_setxkbmap_layout,
    parse_sway_focused_app, select_linux_update_asset,
};

fn stored_config(path: &std::path::Path) -> Config {
    Config::from_json_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn type_preedit_string(sess: &mut IbusSession, s: &str) -> Vec<String> {
    let mut committed = Vec::new();
    for ch in s.chars() {
        let res = sess.process_key(ch as u32, 0, 0);
        for op in res.ops {
            if let IbusOp::CommitText(t) = op {
                committed.push(t);
            }
        }
    }
    committed
}

#[test]
fn preedit_typing_tieng_viet_and_english_restore() {
    let cfg = Config {
        auto_restore_wrong_word: true,
        ..Config::default()
    };
    let mut sess = IbusSession::new(cfg);
    sess.set_capabilities(IBUS_CAP_PREEDIT_TEXT);

    let committed = type_preedit_string(&mut sess, "tieengs Vieejt ");
    assert_eq!(committed.concat(), "tiếng Việt ");

    let res_w = sess.process_key('w' as u32, 0, 0);
    assert!(res_w.handled);
    assert_eq!(res_w.ops, vec![IbusOp::UpdatePreedit("ư".to_string())]);

    let eng = type_preedit_string(&mut sess, "indow ");
    assert_eq!(eng.concat(), "window ");
}

#[test]
fn preedit_backspace_and_escape_restore() {
    let mut sess = IbusSession::new(Config::default());
    sess.set_capabilities(IBUS_CAP_PREEDIT_TEXT);
    for ch in "vieejt".chars() {
        let _ = sess.process_key(ch as u32, 0, 0);
    }
    assert_eq!(sess.preedit, "việt");

    let bs = sess.process_key(KEY_BACKSPACE, 14, 0);
    assert!(bs.handled);
    assert_eq!(sess.preedit, "việ");
    assert_eq!(bs.ops, vec![IbusOp::UpdatePreedit("việ".to_string())]);

    let esc = sess.process_key(KEY_ESCAPE, 1, 0);
    assert!(esc.handled);
    assert!(sess.preedit.is_empty());
    assert!(esc.ops.contains(&IbusOp::HidePreedit));
    assert!(esc.ops.iter().any(|op| matches!(op, IbusOp::CommitText(s) if s == "vieej")));
}

#[test]
fn direct_surrounding_and_forward_key_fallback() {
    let cfg = Config {
        mechanism: Mechanism::CompatibleHook,
        send_delay_ms: 0,
        ..Config::default()
    };
    let mut sess = IbusSession::new(cfg.clone());
    sess.set_capabilities(IBUS_CAP_SURROUNDING_TEXT);

    assert!(!sess.process_key('a' as u32, 0, 0).handled);
    let r = sess.process_key('s' as u32, 0, 0);
    assert!(r.handled);
    assert_eq!(
        r.ops,
        vec![IbusOp::DeleteSurrounding(-1, 1), IbusOp::CommitText("á".to_string())]
    );

    let mut fallback = IbusSession::new(cfg);
    fallback.set_capabilities(0);
    assert!(!fallback.process_key('a' as u32, 0, 0).handled);
    let r2 = fallback.process_key('s' as u32, 0, 0);
    assert!(r2.handled);
    assert_eq!(
        r2.ops,
        vec![IbusOp::ForwardKey(KEY_BACKSPACE, 14, 0), IbusOp::CommitText("á".to_string())]
    );
}

#[test]
fn hotkey_tracker_ctrl_shift_alt_z_and_convert() {
    let mut tracker = HotkeyTracker::default();
    let conv = HotkeyCombo { ctrl: true, shift: true, alt: false, win_cmd: false, key_code: 0x75 };
    let custom = HotkeyCombo::default();

    assert_eq!(
        tracker.process_key(SwitchPreset::CtrlShift, custom, conv, KEY_CONTROL_L, 0),
        HotkeySignal::None
    );
    assert_eq!(
        tracker.process_key(SwitchPreset::CtrlShift, custom, conv, KEY_SHIFT_L, IBUS_CONTROL_MASK),
        HotkeySignal::None
    );
    assert_eq!(
        tracker.process_key(
            SwitchPreset::CtrlShift,
            custom,
            conv,
            KEY_SHIFT_L,
            IBUS_CONTROL_MASK | IBUS_SHIFT_MASK | IBUS_RELEASE_MASK,
        ),
        HotkeySignal::ToggleVe
    );

    assert_eq!(
        tracker.process_key(SwitchPreset::AltZ, custom, conv, b'z' as u32, IBUS_MOD1_MASK),
        HotkeySignal::ToggleVe
    );
    assert_eq!(
        tracker.process_key(
            SwitchPreset::CtrlShift,
            custom,
            conv,
            0xffc3,
            IBUS_CONTROL_MASK | IBUS_SHIFT_MASK,
        ),
        HotkeySignal::ConvertClipboard
    );
    assert_eq!(format_hotkey_linux(conv), "Ctrl + Shift + F6");
    assert!(gdk_keyval_matches_vk(0x0D, KEY_RETURN));
    assert_eq!(gdk_keyval_to_vk(b'a' as u32), 0x41);
    assert_eq!(keyval_to_char(0xffb5), Some('5'));
}

#[test]
fn focus_in_keeps_ve_and_bus_xml_parsing() {
    let mut sess = IbusSession::new(Config::default());

    let ops_kitty = sess.focus_in("kitty");
    assert!(!ops_kitty.contains(&IbusOp::SyncProperties));
    assert!(sess.engine.config().vietnamese_enabled);

    sess.set_user_vietnamese(false);
    let ops_gedit = sess.focus_in("gedit");
    assert!(!ops_gedit.contains(&IbusOp::SyncProperties));
    assert!(!sess.engine.config().vietnamese_enabled);

    sess.set_user_vietnamese(true);
    let _ = sess.focus_in("obs");
    assert!(sess.engine.config().vietnamese_enabled);
    assert!(sess.process_key('a' as u32, 0, 0).handled);

    let sample = "# IBus bus info\nIBUS_ADDRESS='unix:path=/run/user/1000/ibus.sock'\nIBUS_PID=42\n";
    assert_eq!(parse_ibus_bus_file(sample).as_deref(), Some("unix:path=/run/user/1000/ibus.sock"));
    let xml = render_ibus_component_xml("/usr/local/bin/mskey-linux", "/usr/local/bin/mskey-linux");
    assert!(xml.contains("<exec>/usr/local/bin/mskey-linux --ibus</exec>"));
    assert!(xml.contains("<name>mskey</name>"));
    assert!(xml.contains("<rank>99</rank>"));
    assert!(!xml.contains("AppData"));
    assert_eq!(
        xml,
        include_str!("../../../data/mskey.xml").replace("@VERSION@", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn hotkey_tracker_ctrl_space_shift_shift_and_punctuation() {
    let mut tracker = HotkeyTracker::default();
    let custom = HotkeyCombo::default();
    let conv = HotkeyCombo::default();

    assert_eq!(
        tracker.process_key(SwitchPreset::CtrlSpace, custom, conv, b' ' as u32, IBUS_CONTROL_MASK),
        HotkeySignal::ToggleVe
    );
    tracker.process_key(
        SwitchPreset::CtrlSpace,
        custom,
        conv,
        b' ' as u32,
        IBUS_CONTROL_MASK | IBUS_RELEASE_MASK,
    );
    assert_eq!(
        tracker.process_key(SwitchPreset::CtrlSpace, custom, conv, KEY_KP_SPACE, IBUS_CONTROL_MASK),
        HotkeySignal::ToggleVe
    );
    tracker.process_key(
        SwitchPreset::CtrlSpace,
        custom,
        conv,
        KEY_KP_SPACE,
        IBUS_CONTROL_MASK | IBUS_RELEASE_MASK,
    );
    assert_eq!(
        tracker.process_key(
            SwitchPreset::CtrlSpace,
            custom,
            conv,
            b' ' as u32,
            IBUS_CONTROL_MASK | IBUS_MOD1_MASK
        ),
        HotkeySignal::None
    );

    assert_eq!(tracker.process_key(SwitchPreset::ShiftShift, custom, conv, KEY_SHIFT_L, 0), HotkeySignal::None);
    assert_eq!(
        tracker.process_key(
            SwitchPreset::ShiftShift,
            custom,
            conv,
            KEY_SHIFT_L,
            IBUS_SHIFT_MASK | IBUS_RELEASE_MASK
        ),
        HotkeySignal::None
    );
    assert_eq!(tracker.process_key(SwitchPreset::ShiftShift, custom, conv, KEY_SHIFT_L, 0), HotkeySignal::None);
    assert_eq!(
        tracker.process_key(
            SwitchPreset::ShiftShift,
            custom,
            conv,
            KEY_SHIFT_L,
            IBUS_SHIFT_MASK | IBUS_RELEASE_MASK
        ),
        HotkeySignal::ToggleVe
    );

    assert_eq!(tracker.process_key(SwitchPreset::ShiftShift, custom, conv, KEY_SHIFT_L, 0), HotkeySignal::None);
    assert_eq!(
        tracker.process_key(SwitchPreset::ShiftShift, custom, conv, b'A' as u32, IBUS_SHIFT_MASK),
        HotkeySignal::None
    );
    assert_eq!(
        tracker.process_key(
            SwitchPreset::ShiftShift,
            custom,
            conv,
            KEY_SHIFT_L,
            IBUS_SHIFT_MASK | IBUS_RELEASE_MASK
        ),
        HotkeySignal::None
    );

    assert_eq!(gdk_keyval_to_vk(b'[' as u32), 0xDB);
    assert!(gdk_keyval_matches_vk(0xBA, b';' as u32));
    assert_eq!(keyval_to_char(KEY_KP_SPACE), Some(' '));
    let semi = HotkeyCombo { ctrl: true, shift: false, alt: false, win_cmd: false, key_code: 0xBA };
    assert_eq!(format_hotkey_linux(semi), "Ctrl + ;");
}

#[test]
fn config_store_tz_and_wayland_parsers() {
    assert_eq!(parse_tz_offset("+0700"), Some(25_200));
    assert_eq!(parse_tz_offset("-05:30"), Some(-19_800));
    assert_eq!(parse_tz_offset("bad"), None);

    assert_eq!(parse_hypr_active_class(r#"{"class":"firefox","title":"Docs"}"#).as_deref(), Some("firefox"));
    assert_eq!(
        parse_sway_focused_app(r#"{"nodes":[{"focused":false,"nodes":[{"focused":true,"app_id":"foot"}]}]}"#).as_deref(),
        Some("foot")
    );
    assert_eq!(parse_gnome_eval_class(r#"(true, '"Alacritty"')"#).as_deref(), Some("Alacritty"));
    assert_eq!(parse_setxkbmap_layout("rules: evdev\nlayout: us,vn\n").as_deref(), Some("us"));
    assert_eq!(parse_gnome_mru_xkb("[('xkb', 'vn'), ('ibus', 'mskey')]").as_deref(), Some("vn"));
    assert!(is_us_xkb_layout("us"));
    assert!(!is_us_xkb_layout("vn"));
    assert!(is_browser_app("firefox"));
    assert!(is_terminal_app("Alacritty"));
}

#[test]
fn preedit_active_delimiter_and_direct_ops() {
    let mut cfg = Config {
        quick_brackets: true,
        ..Config::default()
    };
    let mut pre = IbusSession::new(cfg.clone());
    pre.set_capabilities(IBUS_CAP_PREEDIT_TEXT);
    assert!(pre.process_key('[' as u32, 0, 0).ops.contains(&IbusOp::UpdatePreedit("ơ".to_string())));

    cfg.input_method = InputMethod::Viqr;
    cfg.quick_brackets = false;
    let mut viqr = IbusSession::new(cfg.clone());
    viqr.set_capabilities(IBUS_CAP_PREEDIT_TEXT);
    let _ = viqr.process_key('a' as u32, 0, 0);
    assert!(viqr.process_key('^' as u32, 0, 0).ops.contains(&IbusOp::UpdatePreedit("â".to_string())));

    let dcfg = Config {
        mechanism: Mechanism::CompatibleHook,
        disable_on_non_us_layout: true,
        fix_browser_suggest_1: true,
        fix_browser_suggest_2: true,
        use_clipboard_send: true,
        show_switch_osd: true,
        ..Config::default()
    };

    let mut sess = IbusSession::new(dcfg);
    sess.set_capabilities(IBUS_CAP_SURROUNDING_TEXT);
    sess.set_us_layout(false);
    let _ = sess.process_key('a' as u32, 0, 0);
    assert!(!sess.process_key('s' as u32, 0, 0).handled);

    sess.set_us_layout(true);
    let _ = sess.focus_in("firefox");
    sess.set_content_purpose(5);
    let _ = sess.process_key('a' as u32, 0, 0);
    let r = sess.process_key('s' as u32, 0, 0);
    assert!(r.handled);
    assert!(r.ops.contains(&IbusOp::CommitText("\u{200B}".to_string())));
    assert!(r.ops.contains(&IbusOp::ForwardKey(KEY_RIGHT, 106, 0)));
    assert!(r.ops.contains(&IbusOp::PasteViaClipboard("á".to_string(), false)));
    assert!(r.ops.contains(&IbusOp::Delay(2)));

    let osd_cfg = Config {
        switch_preset: SwitchPreset::AltZ,
        show_switch_osd: true,
        ..Config::default()
    };
    let mut osd_sess = IbusSession::new(osd_cfg);
    let t2 = osd_sess.process_key(b'z' as u32, 0, IBUS_MOD1_MASK);
    assert!(t2.ops.contains(&IbusOp::ShowOsd(false)));
}

#[test]
fn config_sync_path_load_and_save() {
    assert_eq!(resolve_sync_config_path("   "), None);
    let base = std::env::temp_dir().join(format!("mskey_sync_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    let primary = base.join("primary.json");
    let sync_file = base.join("nested").join("sync.json");

    let cfg = Config {
        modern_tone: true,
        sync_config_path: sync_file.to_string_lossy().into_owned(),
        user_dict_words: vec!["alpha".to_string()],
        ..Config::default()
    };
    save_config_at(&primary, &cfg);
    assert!(primary.exists());
    assert!(sync_file.exists());

    std::thread::sleep(Duration::from_millis(30));
    let newer = Config {
        modern_tone: false,
        user_dict_words: vec!["synced".to_string()],
        ..Config::default()
    };
    fs::write(&sync_file, newer.to_json_pretty().unwrap()).unwrap();

    let loaded = load_config_at(&primary);
    assert!(!loaded.modern_tone);
    assert_eq!(loaded.user_dict_words, vec!["synced".to_string()]);
    assert_eq!(loaded.sync_config_path, cfg.sync_config_path);

    let reloaded_primary = Config::from_json_str(&fs::read_to_string(&primary).unwrap()).unwrap();
    assert!(!reloaded_primary.modern_tone);
    assert_eq!(reloaded_primary.user_dict_words, vec!["synced".to_string()]);

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn window_class_parsing_and_focus_keeps_ve() {
    assert_eq!(
        parse_hypr_active_class(r#"{"class":"","initialClass":"firefox","title":"Docs - MS Key"}"#).as_deref(),
        Some("firefox")
    );
    assert_eq!(
        parse_sway_focused_app(
            r#"{"nodes":[{"focused":true,"app_id":"code","name":"main.rs - Visual Studio Code"}]}"#
        )
        .as_deref(),
        Some("code")
    );
    assert_eq!(
        parse_sway_focused_app(
            r#"{"nodes":[{"focused":true,"window_properties":{"class":"XTerm","title":"vim"}}]}"#
        )
        .as_deref(),
        Some("XTerm")
    );
    assert_eq!(parse_sway_focused_app(r#"{"nodes":[{"focused":true,"name":"workspace 1"}]}"#), None);
    assert_eq!(
        parse_x11_wm_class("WM_CLASS(STRING) = \"Navigator\", \"firefox\"\n").as_deref(),
        Some("firefox")
    );

    let cfg = Config {
        show_caret_osd: true,
        ..Config::default()
    };
    let mut sess = IbusSession::new(cfg);
    let ops_firefox = sess.focus_in("firefox");
    assert!(sess.engine.config().vietnamese_enabled);
    assert!(!ops_firefox.contains(&IbusOp::SyncProperties));
    assert!(ops_firefox.contains(&IbusOp::ShowCaretHud(true)));

    sess.set_user_vietnamese(false);
    let ops_obs = sess.focus_in("obs");
    assert!(!sess.engine.config().vietnamese_enabled);
    assert!(!ops_obs.contains(&IbusOp::SyncProperties));
    assert!(ops_obs.contains(&IbusOp::ShowCaretHud(false)));
}

#[test]
fn surrounding_text_hydration_and_self_edit_guard() {
    let cfg = Config {
        mechanism: Mechanism::KeyboardHook,
        reedit_surrounding_word: true,
        ..Config::default()
    };
    let mut sess = IbusSession::new(cfg);
    sess.set_capabilities(IBUS_CAP_PREEDIT_TEXT | IBUS_CAP_SURROUNDING_TEXT);

    sess.set_surrounding_text("xin chao to".to_string(), 11);
    assert_eq!(sess.engine.current_word(), "to");
    assert_eq!(sess.hydrated_surrounding_len, 2);

    let step1 = sess.process_key('i' as u32, 0, 0);
    assert!(step1.handled);
    assert!(step1.ops.contains(&IbusOp::DeleteSurrounding(-2, 2)));
    assert_eq!(sess.preedit, "toi");
    assert!(sess.suppress_surrounding_count > 0);

    sess.set_surrounding_text("xin chao ".to_string(), 9);
    assert_eq!(sess.preedit, "toi");

    let step2 = sess.process_key('s' as u32, 0, 0);
    assert!(step2.handled);
    assert_eq!(sess.preedit, "tói");

    let committed = type_preedit_string(&mut sess, " ");
    assert_eq!(committed.concat(), "tói ");

    sess.set_surrounding_text("tói ".to_string(), 4);
    assert_eq!(sess.engine.current_word(), "");

    let disabled_cfg = Config {
        reedit_surrounding_word: false,
        ..Config::default()
    };
    let mut disabled = IbusSession::new(disabled_cfg);
    disabled.set_capabilities(IBUS_CAP_PREEDIT_TEXT | IBUS_CAP_SURROUNDING_TEXT);
    disabled.set_surrounding_text("hello to".to_string(), 8);
    assert_eq!(disabled.engine.current_word(), "");
    assert_eq!(disabled.hydrated_surrounding_len, 0);
}

fn direct_session() -> IbusSession {
    let cfg = Config {
        mechanism: Mechanism::CompatibleHook,
        reedit_surrounding_word: true,
        send_delay_ms: 0,
        ..Config::default()
    };
    let mut sess = IbusSession::new(cfg);
    sess.set_capabilities(IBUS_CAP_SURROUNDING_TEXT);
    sess
}

fn apply_to_screen(screen: &mut Vec<char>, keyval: u32, handled: bool, ops: &[IbusOp]) {
    for op in ops {
        match op {
            IbusOp::DeleteSurrounding(_, count) => {
                let keep = screen.len().saturating_sub(*count as usize);
                screen.truncate(keep);
            }
            IbusOp::CommitText(text) => screen.extend(text.chars()),
            IbusOp::ForwardKey(kv, _, _) if *kv == KEY_BACKSPACE => {
                screen.pop();
            }
            _ => {}
        }
    }
    if handled {
        return;
    }
    if keyval == KEY_BACKSPACE {
        screen.pop();
    } else if let Some(ch) = keyval_to_char(keyval) {
        screen.push(ch);
    }
}

fn report_screen(sess: &mut IbusSession, screen: &[char]) {
    sess.set_surrounding_text(screen.iter().collect(), screen.len() as u32);
}

fn type_with_late_reports(keys: &str, lag: usize) -> String {
    let mut sess = direct_session();
    let mut screen: Vec<char> = Vec::new();
    let mut snapshots: Vec<Vec<char>> = vec![Vec::new()];
    for (index, ch) in keys.chars().enumerate() {
        let res = sess.process_key(ch as u32, 0, 0);
        apply_to_screen(&mut screen, ch as u32, res.handled, &res.ops);
        snapshots.push(screen.clone());
        let seen = (index + 1).saturating_sub(lag);
        report_screen(&mut sess, &snapshots[seen]);
    }
    report_screen(&mut sess, &screen);
    screen.into_iter().collect()
}

#[test]
fn late_surrounding_reports_do_not_rewind_fast_typing() {
    let phrases = [
        ("khoong cos gif ", "không có gì "),
        ("dduwowcj rooif nhes ", "được rồi nhé "),
        ("nguowif vieejt nam ", "người việt nam "),
        ("tooi ddang gox raast nhanh ", "tôi đang gõ rất nhanh "),
    ];
    for (keys, want) in phrases {
        for lag in 0..=3 {
            assert_eq!(type_with_late_reports(keys, lag), want, "keys {keys:?} lag {lag}");
        }
    }
}

#[test]
fn late_report_after_a_space_does_not_reopen_the_finished_word() {
    let mut sess = direct_session();
    let mut screen: Vec<char> = Vec::new();
    for ch in "khoong".chars() {
        let res = sess.process_key(ch as u32, 0, 0);
        apply_to_screen(&mut screen, ch as u32, res.handled, &res.ops);
        report_screen(&mut sess, &screen);
    }
    let before_space = screen.clone();
    let res = sess.process_key(' ' as u32, 0, 0);
    apply_to_screen(&mut screen, ' ' as u32, res.handled, &res.ops);
    report_screen(&mut sess, &before_space);
    assert_eq!(sess.engine.current_word(), "");
    for ch in "tooi ".chars() {
        let res = sess.process_key(ch as u32, 0, 0);
        apply_to_screen(&mut screen, ch as u32, res.handled, &res.ops);
    }
    assert_eq!(screen.iter().collect::<String>(), "không tôi ");
}

#[test]
fn backspace_keeps_the_word_through_the_reset_the_app_sends() {
    for report_before_next_key in [true, false] {
        let mut sess = direct_session();
        let mut screen: Vec<char> = Vec::new();
        for ch in "nguowil".chars() {
            let res = sess.process_key(ch as u32, 0, 0);
            apply_to_screen(&mut screen, ch as u32, res.handled, &res.ops);
            report_screen(&mut sess, &screen);
        }
        assert_eq!(screen.iter().collect::<String>(), "ngươil");
        let res = sess.process_key(KEY_BACKSPACE, 14, 0);
        apply_to_screen(&mut screen, KEY_BACKSPACE, res.handled, &res.ops);
        assert!(sess.reset().is_empty());
        if report_before_next_key {
            report_screen(&mut sess, &screen);
        }
        let res = sess.process_key('f' as u32, 0, 0);
        apply_to_screen(&mut screen, 'f' as u32, res.handled, &res.ops);
        assert_eq!(
            screen.iter().collect::<String>(),
            "người",
            "report before next key: {report_before_next_key}"
        );
    }
}

#[test]
fn a_word_waiting_to_be_loaded_still_gets_the_clipboard_for_its_macro() {
    let mut sess = direct_session();
    sess.engine.update_config(Config {
        macros: vec![MacroEntry {
            shortcut: "cb".into(),
            expansion: "[{clipboard}]".into(),
            enabled: true,
        }],
        ..sess.engine.config().clone()
    });
    for ch in "cbx".chars() {
        let _ = sess.process_key(ch as u32, 0, 0);
    }
    assert!(!sess.needs_clipboard_for_key(b' ' as u32, 0));
    sess.set_surrounding_text("cbx".to_string(), 2);
    assert!(sess.surrounding_pending);
    sess.recent_words.clear();
    sess.last_typing_key_at = None;
    assert!(sess.needs_clipboard_for_key(b' ' as u32, 0));
    assert_eq!(sess.engine.current_word(), "cb");
}

#[test]
fn caret_moves_still_load_the_word_under_the_cursor() {
    let mut sess = direct_session();
    let mut screen: Vec<char> = Vec::new();
    for ch in "xin chao".chars() {
        let res = sess.process_key(ch as u32, 0, 0);
        apply_to_screen(&mut screen, ch as u32, res.handled, &res.ops);
        report_screen(&mut sess, &screen);
    }
    assert_eq!(sess.engine.current_word(), "chao");

    sess.set_surrounding_text("xin to".to_string(), 6);
    assert_eq!(sess.engine.current_word(), "to");

    let mut inside = direct_session();
    for ch in "toi".chars() {
        let _ = inside.process_key(ch as u32, 0, 0);
    }
    inside.set_surrounding_text("toi".to_string(), 2);
    assert_eq!(inside.engine.current_word(), "toi");
    assert!(inside.surrounding_pending);
    inside.recent_words.clear();
    inside.last_typing_key_at = None;
    let res = inside.process_key('s' as u32, 0, 0);
    assert!(res.handled);
    assert_eq!(
        res.ops,
        vec![IbusOp::DeleteSurrounding(-1, 1), IbusOp::CommitText("ó".to_string())]
    );

    let mut clicked = direct_session();
    for ch in "abc".chars() {
        let _ = clicked.process_key(ch as u32, 0, 0);
    }
    assert!(clicked.process_key(KEY_LEFT, 113, 0).ops.is_empty());
    assert_eq!(clicked.engine.current_word(), "");
    clicked.set_surrounding_text("abc".to_string(), 2);
    assert_eq!(clicked.engine.current_word(), "ab");
}

#[test]
fn undo_last_word_cursor_clipboard_hold_and_capslock() {
    let undo_hotkey = HotkeyCombo {
        ctrl: true,
        shift: true,
        alt: false,
        win_cmd: false,
        key_code: 0x55,
    };
    let sel_hotkey = HotkeyCombo {
        ctrl: true,
        shift: true,
        alt: false,
        win_cmd: false,
        key_code: 0x76,
    };
    let mut cfg = Config {
        undo_last_word_hotkey: undo_hotkey,
        convert_selection_hotkey: sel_hotkey,
        macro_enabled: true,
        macro_trigger_tab_only: false,
        hold_english_key: HoldEnglishKey::LeftShift,
        quick_capslock_switch: true,
        show_caret_osd: true,
        ..Config::default()
    };
    cfg.macros.push(MacroEntry {
        shortcut: "sig".to_string(),
        expansion: "Hi {clipboard} [{cursor}]".to_string(),
        enabled: true,
    });

    let mut sess = IbusSession::new(cfg.clone());
    sess.set_capabilities(IBUS_CAP_PREEDIT_TEXT);

    let no_undo = sess.process_key(b'u' as u32, 0, IBUS_CONTROL_MASK | IBUS_SHIFT_MASK);
    assert!(!no_undo.handled);

    assert_eq!(type_preedit_string(&mut sess, "vieejt ").concat(), "việt ");
    let undo1 = sess.process_key(b'u' as u32, 0, IBUS_CONTROL_MASK | IBUS_SHIFT_MASK);
    assert!(undo1.handled);
    assert!(undo1.ops.contains(&IbusOp::CommitText("vieejt ".to_string())));

    sess.process_key(b'u' as u32, 0, IBUS_CONTROL_MASK | IBUS_SHIFT_MASK | IBUS_RELEASE_MASK);
    let undo2 = sess.process_key(b'u' as u32, 0, IBUS_CONTROL_MASK | IBUS_SHIFT_MASK);
    assert!(undo2.handled);
    assert!(undo2.ops.contains(&IbusOp::CommitText("việt ".to_string())));

    for ch in "sig".chars() {
        let _ = sess.process_key(ch as u32, 0, 0);
    }
    assert!(sess.needs_clipboard_for_key(b' ' as u32, 0));
    assert!(!sess.needs_clipboard_for_key(b' ' as u32, IBUS_CONTROL_MASK));
    sess.set_clipboard_text(Some("Minh".to_string()));
    let exp = sess.process_key(b' ' as u32, 0, 0);
    assert!(exp.handled);
    assert!(exp.ops.contains(&IbusOp::CommitText("Hi Minh [] ".to_string())));
    let left_count = exp
        .ops
        .iter()
        .filter(|op| matches!(op, IbusOp::ForwardKey(kv, _, _) if *kv == KEY_LEFT))
        .count();
    assert_eq!(left_count, 2);

    let hold_down = sess.process_key(KEY_SHIFT_L, 50, 0);
    assert!(!hold_down.handled);
    assert!(sess.engine.is_temporary_english());
    assert!(hold_down.ops.contains(&IbusOp::ShowCaretHud(false)));

    let hold_up = sess.process_key(KEY_SHIFT_L, 50, IBUS_RELEASE_MASK);
    assert!(!hold_up.handled);
    assert!(!sess.engine.is_temporary_english());
    assert!(hold_up.ops.contains(&IbusOp::ShowCaretHud(true)));

    let caps = sess.process_key(KEY_CAPS_LOCK, 66, 0);
    assert!(caps.handled);
    assert!(!sess.engine.config().vietnamese_enabled);
    assert!(caps.ops.contains(&IbusOp::ShowCaretHud(false)));

    let sel = sess.process_key(0xffc4, 0, IBUS_CONTROL_MASK | IBUS_SHIFT_MASK);
    assert!(sel.handled);
    assert_eq!(sel.ops, vec![IbusOp::TriggerSelectionConvert]);

    let mut tracker = HotkeyTracker::default();
    let disabled = HotkeyCombo::default();
    assert_eq!(
        tracker.process_key_full(
            SwitchPreset::CtrlShift,
            disabled,
            disabled,
            sel_hotkey,
            undo_hotkey,
            true,
            HoldEnglishKey::None,
            KEY_CAPS_LOCK,
            0,
        ),
        HotkeySignal::ToggleVe
    );

    let tab_cfg = Config {
        macro_enabled: true,
        macro_trigger_tab_only: true,
        macros: vec![MacroEntry {
            shortcut: "kr".to_string(),
            expansion: "({cursor})".to_string(),
            enabled: true,
        }],
        ..Config::default()
    };
    let mut tab_sess = IbusSession::new(tab_cfg);
    tab_sess.set_capabilities(IBUS_CAP_PREEDIT_TEXT);
    for ch in "kr".chars() {
        let _ = tab_sess.process_key(ch as u32, 0, 0);
    }
    let space_no_macro = tab_sess.process_key(b' ' as u32, 0, 0);
    assert_eq!(
        space_no_macro.ops.iter().filter_map(|o| match o {
            IbusOp::CommitText(s) => Some(s.as_str()),
            _ => None,
        }).collect::<String>(),
        "kr "
    );
    for ch in "kr".chars() {
        let _ = tab_sess.process_key(ch as u32, 0, 0);
    }
    let tab_macro = tab_sess.process_key(KEY_TAB, 23, 0);
    assert!(tab_macro.handled);
    assert!(tab_macro.ops.contains(&IbusOp::CommitText("()".to_string())));
    assert!(tab_macro.ops.contains(&IbusOp::ForwardKey(KEY_LEFT, 105, 0)));

    let (has_new, msg_new) = format_update_check_message(
        "1.0.0",
        Ok(ReleaseInfo {
            tag_name: "v9.9.9".to_string(),
            version: "9.9.9".to_string(),
            html_url: "https://example.invalid/release".to_string(),
            body: String::new(),
            assets: Vec::new(),
        }),
    );
    assert!(has_new);
    assert!(msg_new.contains("9.9.9"));

    let (has_same, msg_same) = format_update_check_message(
        "1.0.0",
        Ok(ReleaseInfo {
            tag_name: "v1.0.0".to_string(),
            version: "1.0.0".to_string(),
            html_url: String::new(),
            body: String::new(),
            assets: Vec::new(),
        }),
    );
    assert!(!has_same);
    assert!(msg_same.contains("1.0.0"));

    let arch = if std::env::consts::ARCH == "aarch64" { "arm64" } else { "amd64" };
    let release_with_assets = ReleaseInfo {
        tag_name: "v0.2.0".to_string(),
        version: "0.2.0".to_string(),
        html_url: "https://github.com/buidangminh23/ms-key/releases/tag/v0.2.0".to_string(),
        body: String::new(),
        assets: vec![
            ReleaseAsset {
                name: "SHA256SUMS".to_string(),
                download_url: "https://example.invalid/SHA256SUMS".to_string(),
                size: 512,
            },
            ReleaseAsset {
                name: format!("mskey_0.2.0_{arch}.deb"),
                download_url: format!("https://example.invalid/mskey_0.2.0_{arch}.deb"),
                size: 2048,
            },
            ReleaseAsset {
                name: format!("MSKey-0.2.0-linux-{arch}.tar.gz"),
                download_url: format!("https://example.invalid/MSKey-0.2.0-linux-{arch}.tar.gz"),
                size: 4096,
            },
            ReleaseAsset {
                name: format!("mskey-cli-0.2.0-linux-{arch}.tar.gz"),
                download_url: format!("https://example.invalid/mskey-cli-0.2.0-linux-{arch}.tar.gz"),
                size: 1024,
            },
        ],
    };
    let selected = select_linux_update_asset(&release_with_assets);
    assert!(selected.is_some());
    let (pkg, sums) = selected.unwrap();
    assert!(!pkg.name.starts_with("mskey-cli-"));
    assert!(pkg.name.contains(arch));
    assert_eq!(sums.name, "SHA256SUMS");
    assert!(!linux_downloads_dir().as_os_str().is_empty());
}

#[test]
fn autostart_entry_is_created_updated_and_removed() {
    let dir = std::env::temp_dir().join(format!("mskey-autostart-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let file = dir.join("autostart").join("mskey.desktop");

    sync_linux_autostart_at(&file, true, "/usr/bin/mskey-linux");
    let body = fs::read_to_string(&file).expect("entry written when missing");
    assert_eq!(body, render_autostart_desktop_entry("/usr/bin/mskey-linux"));
    assert!(body.contains("Exec=\"/usr/bin/mskey-linux\" --autostart\n"));
    assert!(body.contains("X-GNOME-Autostart-enabled=true"));

    sync_linux_autostart_at(&file, true, "/usr/local/bin/mskey-linux");
    assert!(fs::read_to_string(&file).unwrap().contains("/usr/local/bin/mskey-linux"));

    sync_linux_autostart_at(&file, false, "/usr/bin/mskey-linux");
    assert!(!file.exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn autostart_exe_prefers_installed_binary_over_cargo_output() {
    let dir = std::env::temp_dir().join(format!("mskey-exe-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let installed = dir.join("mskey-linux");
    fs::write(&installed, b"").unwrap();
    let missing = dir.join("missing-mskey-linux");
    let dev = std::path::Path::new("/home/u/MS Key/target/release/mskey-linux");
    let usr = std::path::Path::new("/usr/bin/mskey-linux");

    assert_eq!(preferred_autostart_exe(Some(usr), &[installed.as_path()]), "/usr/bin/mskey-linux");
    assert_eq!(
        preferred_autostart_exe(Some(dev), &[missing.as_path(), installed.as_path()]),
        installed.to_str().unwrap()
    );
    assert_eq!(preferred_autostart_exe(Some(dev), &[missing.as_path()]), dev.to_str().unwrap());
    assert_eq!(preferred_autostart_exe(None, &[missing.as_path()]), "mskey-linux");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_word_being_typed_is_left_for_ibus_to_commit() {
    for leave in [IbusSession::focus_out, IbusSession::reset, |s: &mut IbusSession| s.focus_in("editor")] {
        let mut sess = IbusSession::new(Config::default());
        for ch in "vieetj".chars() {
            sess.process_key(ch as u32, 0, 0);
        }
        assert_eq!(sess.preedit, "việt");
        assert!(!leave(&mut sess).iter().any(|op| matches!(op, IbusOp::CommitText(_))));
        assert!(sess.preedit.is_empty());
        assert_eq!(sess.engine.current_word(), "");
    }
}

#[test]
fn a_held_switch_hotkey_toggles_once() {
    let mut sess = IbusSession::new(Config {
        switch_preset: SwitchPreset::CtrlSpace,
        ..Config::default()
    });
    let ctrl = 1 << 2;
    let release = 1 << 30;
    for _ in 0..4 {
        assert!(sess.process_key(0x20, 57, ctrl).handled);
        assert!(!sess.engine.config().vietnamese_enabled);
    }
    sess.process_key(0x20, 57, ctrl | release);
    sess.process_key(0x20, 57, ctrl);
    assert!(sess.engine.config().vietnamese_enabled);
}

#[test]
fn edits_saved_while_the_shared_config_is_unreachable_survive_the_next_start() {
    let dir = std::env::temp_dir().join(format!("mskey-offline-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let (primary, shared, parked) =
        (dir.join("config.json"), dir.join("shared.json"), dir.join("parked.json"));
    let with_words = |words: &[&str]| Config {
        user_dict_words: words.iter().map(|w| w.to_string()).collect(),
        sync_config_path: shared.to_string_lossy().into_owned(),
        ..Config::default()
    };
    save_config_at(&primary, &with_words(&["a", "old"]));

    fs::rename(&shared, &parked).unwrap();
    fs::create_dir(&shared).unwrap();
    save_config_at(&primary, &with_words(&["a", "old", "mine"]));
    fs::remove_dir(&shared).unwrap();
    fs::remove_file(&parked).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    fs::write(&shared, with_words(&["a", "theirs"]).to_json_pretty().unwrap()).unwrap();

    let started = load_config_at(&primary);
    assert_eq!(started.user_dict_words, ["a", "theirs", "mine"]);
    save_config_at(&primary, &started);
    assert_eq!(stored_config(&shared).user_dict_words, ["a", "theirs", "mine"]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn choosing_a_shared_config_never_loses_either_side() {
    let dir = std::env::temp_dir().join(format!("mskey-shared-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (primary, shared) = (dir.join("config.json"), dir.join("shared.json"));
    let entry = |s: &str| MacroEntry { shortcut: s.into(), expansion: "x".into(), enabled: true };
    let names = |cfg: &Config| cfg.macros.iter().map(|m| m.shortcut.clone()).collect::<Vec<_>>();
    let other = Config { macros: vec![entry("vn")], ..Config::default() };
    std::fs::write(&shared, other.to_json_pretty().unwrap()).unwrap();
    let local = Config { macros: vec![entry("hn")], ..Config::default() };
    save_config_at(&primary, &local);

    let adopted = adopt_sync_file(&local, &shared.to_string_lossy()).unwrap();
    assert_eq!(names(&adopted), ["vn", "hn"]);
    let machine = Config {
        vietnamese_enabled: !other.vietnamese_enabled,
        run_as_admin: !other.run_as_admin,
        auto_start: !other.auto_start,
        ..local.clone()
    };
    let kept = adopt_sync_file(&machine, &shared.to_string_lossy()).unwrap();
    assert_eq!(kept.vietnamese_enabled, machine.vietnamese_enabled);
    assert_eq!(kept.run_as_admin, machine.run_as_admin);
    assert_eq!(kept.auto_start, machine.auto_start);
    save_config_at(&primary, &adopted);
    assert_eq!(names(&stored_config(&shared)), ["vn", "hn"]);

    std::fs::write(&shared, "not a config").unwrap();
    assert!(adopt_sync_file(&local, &shared.to_string_lossy()).is_err());
    save_config_at(&primary, &adopted);
    assert_eq!(std::fs::read_to_string(&shared).unwrap(), "not a config");

    std::fs::write(&primary, r#"{"charset":"Future","macros":[{"shortcut":"vn","expansion":"x"}]}"#).unwrap();
    assert_eq!(names(&load_config_at(&primary)), ["vn"]);
    let copies = std::fs::read_dir(&dir)
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().contains(".unreadable-"))
        .count();
    assert_eq!(copies, 1);
    std::fs::remove_dir_all(&dir).unwrap();
}
