use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use mskey_core::converter::convert_text;
use mskey_core::{CaseTransform, Charset, Config, ConfigLock, HoldEnglishKey, HotkeyCombo, MacroEntry, Mechanism, SwitchPreset};
use mskey_linux::config_store::{
    LoginTask, NEVER_READ, effective_mtime_at, load_config_and_mtime_at, load_config_at,
    load_readable_config_at, login_task, read_saved_config_at, save_change_at, save_config_at,
    strip_deleted_marker, unreadable_config_notice,
};
use mskey_linux::ibus_logic::{
    ContextTable, IBUS_CAP_PREEDIT_TEXT, IBUS_CAP_SURROUNDING_TEXT, IbusOp, IbusSession,
    PASTE_ECHO_AFTER_SEND, SELECTION_COPY_LIMIT, SelectionCopy, SelectionCopyWatch, SelectionPaste, forwarded_key_events,
    plan_selection_paste,
};
use mskey_linux::keyval::{
    HotkeySignal, HotkeyTracker, IBUS_CONTROL_MASK, IBUS_LOCK_MASK, IBUS_MOD1_MASK, IBUS_MOD4_MASK,
    IBUS_RELEASE_MASK, IBUS_SHIFT_MASK, KEY_BACKSPACE, KEY_CAPS_LOCK, KEY_CONTROL_L, KEY_ESCAPE,
    KEY_INSERT, KEY_LEFT, KEY_RETURN, KEY_RIGHT, KEY_SHIFT_L, format_hotkey_linux,
    gdk_keyval_matches_vk, gdk_keyval_to_vk, is_modifier_keyval, matches_combo,
};

const KEY_CONTROL_R: u32 = 0xffe4;
const NUM_LOCK: u32 = 0xff7f;
const REAL_MOD4: u32 = 1 << 6;
const PURPOSE_URL: u32 = 5;
const PURPOSE_PASSWORD: u32 = 8;
const PURPOSE_PIN: u32 = 9;

fn ctrl_shift(key_code: u32) -> HotkeyCombo {
    HotkeyCombo { ctrl: true, shift: true, alt: false, win_cmd: false, key_code }
}

struct Client {
    sess: IbusSession,
    reports: bool,
    doc: Vec<char>,
    preedit: String,
}

impl Client {
    fn new(cfg: Config, caps: u32, doc: &str) -> Self {
        let mut sess = IbusSession::new(cfg);
        sess.set_capabilities(caps);
        let reports = (caps & IBUS_CAP_SURROUNDING_TEXT) != 0;
        let mut client = Self { sess, reports, doc: doc.chars().collect(), preedit: String::new() };
        client.report();
        client
    }

    fn preedit(cfg: Config, doc: &str) -> Self {
        Self::new(cfg, IBUS_CAP_PREEDIT_TEXT | IBUS_CAP_SURROUNDING_TEXT, doc)
    }

    fn direct(cfg: Config, doc: &str) -> Self {
        let cfg = Config { mechanism: Mechanism::CompatibleHook, ..cfg };
        Self::new(cfg, IBUS_CAP_SURROUNDING_TEXT, doc)
    }

    fn report(&mut self) {
        if !self.reports {
            return;
        }
        let text: String = self.doc.iter().collect();
        self.sess.set_surrounding_text(text, self.doc.len() as u32);
    }

    fn apply(&mut self, ops: Vec<IbusOp>) {
        for op in ops {
            match op {
                IbusOp::DeleteSurrounding(offset, count) => {
                    assert_eq!(offset, -(count as i32));
                    let keep = self.doc.len().checked_sub(count as usize).expect("delete past the start");
                    self.doc.truncate(keep);
                }
                IbusOp::CommitText(text) => self.doc.extend(text.chars()),
                IbusOp::ForwardKey(KEY_BACKSPACE, ..) => {
                    self.doc.pop();
                }
                IbusOp::UpdatePreedit(text) => self.preedit = text,
                IbusOp::HidePreedit => self.preedit.clear(),
                _ => {}
            }
        }
    }

    fn press(&mut self, keyval: u32) -> bool {
        let res = self.sess.process_key(keyval, 0, 0);
        self.apply(res.ops);
        if !res.handled {
            match keyval {
                KEY_BACKSPACE => {
                    self.doc.pop();
                }
                KEY_RETURN => self.doc.push('\n'),
                0x20..=0x7e => self.doc.extend(char::from_u32(keyval)),
                _ => {}
            }
        }
        self.report();
        res.handled
    }

    fn type_keys(&mut self, keys: &str) -> &mut Self {
        for ch in keys.chars() {
            self.press(ch as u32);
        }
        self
    }

    fn screen(&self) -> String {
        self.doc.iter().chain(self.preedit.chars().collect::<Vec<_>>().iter()).collect()
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mskey-audit-{}-{name}", std::process::id()));
    fs::create_dir_all(&dir).expect("create the test directory");
    dir
}

fn remove_temp_dir(dir: &PathBuf) {
    for entry in fs::read_dir(dir).expect("list the test directory").flatten() {
        let _ = fs::remove_file(entry.path());
    }
    let _ = fs::remove_dir(dir);
}

#[test]
fn a_reloaded_word_is_edited_without_being_typed_twice() {
    for (doc, keys, expected) in [
        ("ca", "snh ", "cánh "),
        ("viet", "jn ", "viẹtn "),
        ("vie", "et ", "viêt "),
        ("xin tie", "engs ", "xin tiếng "),
        ("to", "is ", "tói "),
    ] {
        let mut client = Client::preedit(Config { auto_restore_wrong_word: false, ..Config::default() }, doc);
        client.type_keys(keys);
        assert_eq!(client.screen(), expected, "{doc} + {keys}");
    }
}

#[test]
fn typing_after_escape_does_not_repeat_the_word() {
    for caps in [IBUS_CAP_PREEDIT_TEXT, IBUS_CAP_PREEDIT_TEXT | IBUS_CAP_SURROUNDING_TEXT] {
        let mut client = Client::new(Config::default(), caps, "");
        client.type_keys("vieejt");
        assert!(client.press(KEY_ESCAPE));
        assert_eq!(client.screen(), "vieejt");
        assert_eq!(client.sess.engine.last_esc_word(), Some("vieejt"));
        client.type_keys("ab ");
        assert_eq!(client.screen(), "vieejtab ");
    }
}

#[test]
fn escape_ends_the_word_in_direct_mode() {
    let mut client = Client::new(
        Config { mechanism: Mechanism::CompatibleHook, ..Config::default() },
        0,
        "",
    );
    client.type_keys("a");
    assert!(!client.press(KEY_ESCAPE));
    client.type_keys("s");
    assert_eq!(client.screen(), "as");
}

#[test]
fn preedit_text_follows_the_selected_charset() {
    for charset in [Charset::Tcvn3, Charset::VniWindows, Charset::UnicodeComposite] {
        let expected = convert_text("tiếng Việt ", Charset::Unicode, charset, CaseTransform::None);
        let cfg = Config { charset, ..Config::default() };
        let mut client = Client::new(cfg, IBUS_CAP_PREEDIT_TEXT, "");
        client.type_keys("tieengs");
        assert_eq!(client.preedit, convert_text("tiếng", Charset::Unicode, charset, CaseTransform::None));
        client.type_keys(" Vieejt ");
        assert_eq!(client.screen(), expected, "{charset:?}");
    }
}

#[test]
fn undo_removes_exactly_the_encoded_word() {
    for charset in [Charset::Unicode, Charset::Tcvn3, Charset::VniWindows, Charset::UnicodeComposite] {
        let combo = HotkeyCombo { ctrl: true, shift: true, alt: false, win_cmd: false, key_code: 0x5A };
        let cfg = Config { charset, undo_last_word_hotkey: combo, ..Config::default() };
        let mut client = Client::new(cfg, IBUS_CAP_PREEDIT_TEXT, "xin ");
        client.type_keys("vieejt ");
        let res = client.sess.process_key(b'Z' as u32, 0, IBUS_CONTROL_MASK | IBUS_SHIFT_MASK);
        client.apply(res.ops);
        assert_eq!(client.screen(), "xin vieejt ", "{charset:?}");
    }
}

#[test]
fn undo_and_backspace_inside_the_preedit_follow_the_charset() {
    for charset in [Charset::Unicode, Charset::Tcvn3, Charset::VniWindows, Charset::UnicodeComposite] {
        let cfg = Config { charset, undo_last_word_hotkey: ctrl_shift(0x5A), ..Config::default() };
        let mut client = Client::new(cfg.clone(), IBUS_CAP_PREEDIT_TEXT, "xin ");
        client.type_keys("vieejt");
        let res = client.sess.process_key(b'Z' as u32, 0, IBUS_CONTROL_MASK | IBUS_SHIFT_MASK);
        assert!(res.handled);
        client.apply(res.ops);
        assert_eq!(client.preedit, "vieejt", "{charset:?}");
        assert_eq!(client.screen(), "xin vieejt", "{charset:?}");

        let mut client = Client::new(cfg, IBUS_CAP_PREEDIT_TEXT, "");
        client.type_keys("vieejt");
        assert!(client.press(KEY_BACKSPACE));
        let expected = convert_text("việ", Charset::Unicode, charset, CaseTransform::None);
        assert_eq!(client.screen(), expected, "{charset:?}");
    }
}

#[test]
fn a_selection_is_replaced_instead_of_edited() {
    for direct in [false, true] {
        let mut client = if direct {
            Client::direct(Config::default(), "xin ca")
        } else {
            Client::preedit(Config::default(), "xin ca")
        };
        client.sess.set_surrounding_text_at("xin ca".to_string(), 6, 4);
        assert_eq!(client.sess.engine.current_word(), "");
        let res = client.sess.process_key('s' as u32, 0, 0);
        assert!(!res.ops.iter().any(|op| matches!(op, IbusOp::DeleteSurrounding(..))), "{:?}", res.ops);
        client.doc.truncate(4);
        client.apply(res.ops);
        if !res.handled {
            client.doc.push('s');
        }
        assert_eq!(client.screen(), "xin s", "direct={direct}");
    }
}

#[test]
fn selecting_after_a_word_read_from_the_document_ends_that_word() {
    for direct in [false, true] {
        for erase_first in [false, true] {
            let mut client = if direct {
                Client::direct(Config::default(), "")
            } else {
                Client::preedit(Config::default(), "")
            };
            if erase_first {
                client.sess.set_surrounding_text_at("camfe".to_string(), 3, 3);
                client.sess.process_key(KEY_BACKSPACE, 14, 0);
                client.sess.set_surrounding_text_at("cafe".to_string(), 2, 2);
            } else {
                client.sess.set_surrounding_text_at("cafe".to_string(), 2, 2);
            }
            assert_eq!(client.sess.engine.current_word(), "ca");
            client.sess.set_surrounding_text_at("cafe".to_string(), 4, 2);
            assert_eq!(client.sess.engine.current_word(), "", "direct={direct} erase={erase_first}");
            let res = client.sess.process_key('s' as u32, 0, 0);
            assert!(!res.ops.iter().any(|op| matches!(op, IbusOp::DeleteSurrounding(..))), "{:?}", res.ops);
        }
    }
}

#[test]
fn an_inline_completion_keeps_the_typed_word() {
    let mut client = Client::direct(Config::default(), "");
    client.type_keys("ca");
    client.sess.set_surrounding_text_at("cafe".to_string(), 4, 2);
    assert_eq!(client.sess.engine.current_word(), "ca");

    let mut client = Client::direct(Config::default(), "c");
    client.type_keys("a");
    client.sess.set_surrounding_text_at("cafe".to_string(), 4, 2);
    assert_eq!(client.sess.engine.current_word(), "ca");
}

#[test]
fn enter_still_starts_a_sentence_for_auto_capitalize() {
    let cfg = Config { auto_capitalize_sentence: true, ..Config::default() };
    let mut client = Client::new(cfg, IBUS_CAP_PREEDIT_TEXT, "");
    client.type_keys("xong. ");
    client.type_keys("a ");
    client.press(KEY_RETURN);
    client.type_keys("b ");
    let last = client.screen();
    assert!(last.ends_with("\nB "), "{last}");
}

#[test]
fn deleting_the_full_stop_cancels_the_sentence_capital() {
    let cfg = Config { auto_capitalize_sentence: true, ..Config::default() };
    let mut client = Client::new(cfg.clone(), IBUS_CAP_PREEDIT_TEXT, "");
    client.type_keys("abc.");
    client.press(KEY_BACKSPACE);
    client.type_keys(" xin ");
    assert_eq!(client.screen(), "abc xin ");

    let mut kept = Client::new(cfg, IBUS_CAP_PREEDIT_TEXT, "");
    kept.type_keys("abc. ");
    kept.press(KEY_BACKSPACE);
    kept.type_keys(" xin ");
    assert_eq!(kept.screen(), "abc. Xin ");
}

#[test]
fn password_fields_get_raw_keys_and_hide_everything() {
    for purpose in [PURPOSE_PASSWORD, PURPOSE_PIN] {
        for direct in [false, true] {
            let mut client = if direct {
                Client::direct(Config::default(), "")
            } else {
                Client::preedit(Config::default(), "")
            };
            client.sess.set_content_purpose(purpose);
            for ch in "vieejt".chars() {
                assert!(!client.press(ch as u32));
            }
            assert!(!client.press(KEY_ESCAPE));
            assert_eq!(client.screen(), "vieejt");
            assert_eq!(client.sess.engine.last_esc_word(), None);
            assert_eq!(client.sess.engine.current_word(), "");
            client.sess.set_content_purpose(0);
            client.type_keys(" as ");
            assert!(client.screen().ends_with(" á "), "{}", client.screen());
        }
    }
}

#[test]
fn password_fields_ignore_the_undo_and_selection_hotkeys() {
    let cfg = Config {
        undo_last_word_hotkey: ctrl_shift(0x5A),
        convert_selection_hotkey: ctrl_shift(0x76),
        ..Config::default()
    };
    for direct in [false, true] {
        for key in [b'Z' as u32, 0xffc4] {
            let mut client =
                if direct { Client::direct(cfg.clone(), "") } else { Client::preedit(cfg.clone(), "") };
            client.type_keys("vieejt ");
            client.sess.set_content_purpose(PURPOSE_PASSWORD);
            let res = client.sess.process_key(key, 0, IBUS_CONTROL_MASK | IBUS_SHIFT_MASK);
            assert!(!res.handled && res.ops.is_empty(), "{key:#x} direct={direct}: {:?}", res.ops);
        }
    }
}

#[test]
fn capabilities_belong_to_each_input_context() {
    let mut sess = IbusSession::new(Config::default());
    let mut table = ContextTable::default();
    table.activate("/a", &mut sess);
    table.set_capabilities("/a", IBUS_CAP_SURROUNDING_TEXT, &mut sess);
    table.set_capabilities("/b", IBUS_CAP_PREEDIT_TEXT, &mut sess);
    table.set_content_purpose("/b", PURPOSE_PASSWORD, &mut sess);
    assert_eq!(table.active(), "/a");
    assert!(!sess.secure_input);
    let r = sess.process_key('a' as u32, 0, 0);
    assert!(!r.handled);
    table.activate("/b", &mut sess);
    assert!(sess.secure_input);
    table.activate("/a", &mut sess);
    assert!(!sess.secure_input);
    assert!(!sess.process_key('a' as u32, 0, 0).ops.iter().any(|op| matches!(op, IbusOp::UpdatePreedit(_))));
    table.activate("/new", &mut sess);
    let r = sess.process_key('b' as u32, 0, 0);
    assert!(r.ops.iter().any(|op| matches!(op, IbusOp::UpdatePreedit(_))), "{:?}", r.ops);
}

#[test]
fn switching_from_the_panel_commits_the_word() {
    let mut client = Client::new(Config::default(), IBUS_CAP_PREEDIT_TEXT, "");
    client.type_keys("vieejt");
    let ops = client.sess.set_user_vietnamese(false);
    client.apply(ops);
    assert_eq!(client.screen(), "việt");
    assert!(client.preedit.is_empty());
}

#[test]
fn unknown_window_clears_the_previous_app() {
    let mut sess = IbusSession::new(Config::default());
    sess.focus_in("Firefox");
    assert_eq!(sess.active_app, "firefox");
    sess.focus_in("");
    assert_eq!(sess.active_app, "");
}

#[test]
fn edit_keys_are_forwarded_with_a_release() {
    for key in [KEY_BACKSPACE, KEY_LEFT, KEY_RIGHT] {
        assert_eq!(forwarded_key_events(key, 7, 0), vec![(key, 7, 0), (key, 7, IBUS_RELEASE_MASK)]);
    }
    assert_eq!(forwarded_key_events(KEY_RETURN, 28, 0), vec![(KEY_RETURN, 28, 0)]);
}

#[test]
fn right_arrow_fix_stays_in_the_address_bar() {
    let cfg = Config {
        mechanism: Mechanism::CompatibleHook,
        fix_browser_suggest_2: true,
        ..Config::default()
    };
    for (purpose, expected) in [(PURPOSE_URL, true), (0, false)] {
        let mut sess = IbusSession::new(cfg.clone());
        sess.set_capabilities(IBUS_CAP_SURROUNDING_TEXT);
        sess.focus_in("firefox");
        sess.set_content_purpose(purpose);
        let _ = sess.process_key('a' as u32, 0, 0);
        let res = sess.process_key('s' as u32, 0, 0);
        let sent = res.ops.iter().any(|op| matches!(op, IbusOp::ForwardKey(KEY_RIGHT, ..)));
        assert_eq!(sent, expected, "purpose {purpose}");
    }
}

#[test]
fn switch_and_convert_releases_reach_the_application() {
    let mut sess = IbusSession::new(Config { switch_preset: SwitchPreset::CtrlShift, ..Config::default() });
    sess.set_capabilities(IBUS_CAP_PREEDIT_TEXT);
    assert!(!sess.process_key(KEY_CONTROL_L, 29, 0).handled);
    assert!(!sess.process_key(KEY_SHIFT_L, 42, IBUS_CONTROL_MASK).handled);
    let up = IBUS_CONTROL_MASK | IBUS_SHIFT_MASK | IBUS_RELEASE_MASK;
    let res = sess.process_key(KEY_SHIFT_L, 42, up);
    assert!(res.ops.contains(&IbusOp::SyncProperties));
    assert!(!res.handled);
}

#[test]
fn converting_a_selection_ends_the_word() {
    let combo = HotkeyCombo { ctrl: true, shift: true, alt: false, win_cmd: false, key_code: 0x76 };
    let cfg = Config { convert_selection_hotkey: combo, ..Config::default() };
    let mut client = Client::new(cfg, IBUS_CAP_PREEDIT_TEXT, "");
    client.type_keys("vieejt");
    let res = client.sess.process_key(0xffc4, 65, IBUS_CONTROL_MASK | IBUS_SHIFT_MASK);
    assert!(res.ops.contains(&IbusOp::TriggerSelectionConvert), "{:?}", res.ops);
    client.apply(res.ops);
    client.type_keys("a ");
    assert_eq!(client.screen(), "việta ");
}

fn paste_session(shift_insert: bool) -> IbusSession {
    let mut sess = IbusSession::new(Config {
        mechanism: Mechanism::CompatibleHook,
        use_clipboard_send: true,
        paste_via_shift_insert: shift_insert,
        ..Config::default()
    });
    sess.set_capabilities(IBUS_CAP_SURROUNDING_TEXT);
    sess
}

#[test]
fn own_paste_keystroke_keeps_the_word() {
    for shift_insert in [false, true] {
        let (modifier, key, mask) = if shift_insert {
            (KEY_SHIFT_L, KEY_INSERT, IBUS_SHIFT_MASK)
        } else {
            (KEY_CONTROL_L, 'v' as u32, IBUS_CONTROL_MASK)
        };
        let mut sess = paste_session(shift_insert);
        for ch in "vie".chars() {
            let _ = sess.process_key(ch as u32, 0, 0);
        }
        let res = sess.process_key('e' as u32, 0, 0);
        assert!(res.ops.iter().any(|op| matches!(op, IbusOp::PasteViaClipboard(..))), "{:?}", res.ops);
        for (kv, st) in [
            (modifier, 0),
            (key, mask),
            (key, mask | IBUS_RELEASE_MASK),
            (modifier, mask | IBUS_RELEASE_MASK),
        ] {
            let echo = sess.process_key(kv, 0, st);
            assert!(!echo.handled && echo.ops.is_empty());
        }
        assert_eq!(sess.engine.current_word(), "viê");
        let _ = sess.process_key('t' as u32, 0, 0);
        let _ = sess.process_key('j' as u32, 0, 0);
        assert_eq!(sess.engine.current_word(), "việt");
        let mut user = paste_session(shift_insert);
        let _ = user.process_key('a' as u32, 0, 0);
        let _ = user.process_key(key, 0, mask | IBUS_CONTROL_MASK);
        assert_eq!(user.engine.current_word(), "");
    }
}

fn send_own_paste(sess: &mut IbusSession) {
    for (kv, st) in [(KEY_CONTROL_L, 0), ('v' as u32, IBUS_CONTROL_MASK)] {
        assert!(sess.process_key(kv, 0, st).ops.is_empty());
    }
}

fn type_a_pasted_word(sess: &mut IbusSession) {
    let _ = sess.process_key('a' as u32, 0, 0);
    let res = sess.process_key('s' as u32, 0, 0);
    assert!(res.ops.iter().any(|op| matches!(op, IbusOp::PasteViaClipboard(..))), "{:?}", res.ops);
}

#[test]
fn a_refused_paste_leaves_no_echo_to_wait_for() {
    let mut sess = paste_session(false);
    type_a_pasted_word(&mut sess);
    sess.cancel_paste_echo();
    let _ = sess.process_key('v' as u32, 0, IBUS_CONTROL_MASK);
    assert_eq!(sess.engine.current_word(), "");

    let mut sess = paste_session(false);
    type_a_pasted_word(&mut sess);
    let res = sess.process_key('s' as u32, 0, 0);
    assert!(res.ops.iter().any(|op| matches!(op, IbusOp::PasteViaClipboard(..))), "{:?}", res.ops);
    let word = sess.engine.current_word();
    sess.cancel_paste_echo();
    send_own_paste(&mut sess);
    assert_eq!(sess.engine.current_word(), word);
    let _ = sess.process_key('v' as u32, 0, IBUS_CONTROL_MASK);
    assert_eq!(sess.engine.current_word(), "");
}

#[test]
fn the_switch_tap_works_right_after_an_own_paste() {
    let both = IBUS_CONTROL_MASK | IBUS_SHIFT_MASK;
    let echo_release = (KEY_CONTROL_L, IBUS_CONTROL_MASK | IBUS_RELEASE_MASK);
    let control_first =
        [(KEY_CONTROL_L, 0), (KEY_SHIFT_L, IBUS_CONTROL_MASK), (KEY_SHIFT_L, both | IBUS_RELEASE_MASK)];
    let shift_first =
        [(KEY_SHIFT_L, 0), (KEY_CONTROL_L, IBUS_SHIFT_MASK), (KEY_CONTROL_L, both | IBUS_RELEASE_MASK)];
    for tap in [control_first, shift_first] {
        for echo_is_complete in [true, false] {
            let mut sess = paste_session(false);
            let cfg = Config { switch_preset: SwitchPreset::CtrlShift, ..sess.engine.config().clone() };
            sess.update_config(cfg);
            type_a_pasted_word(&mut sess);
            send_own_paste(&mut sess);
            let mut ops = Vec::new();
            for (kv, st) in echo_is_complete.then_some(echo_release).into_iter().chain(tap) {
                ops.extend(sess.process_key(kv, 0, st).ops);
            }
            assert!(ops.contains(&IbusOp::SyncProperties), "{tap:?} {echo_is_complete}: {ops:?}");
        }
    }
}

#[test]
fn a_paste_that_never_comes_back_is_not_awaited_for_long() {
    let mut sess = paste_session(false);
    type_a_pasted_word(&mut sess);
    sess.paste_sent(0);
    thread::sleep(PASTE_ECHO_AFTER_SEND + Duration::from_millis(20));
    let _ = sess.process_key('v' as u32, 0, IBUS_CONTROL_MASK);
    assert_eq!(sess.engine.current_word(), "");
}

#[test]
fn a_shared_hotkey_runs_the_same_action_as_on_windows() {
    let signal = |preset, switch, convert, selection, undo| {
        HotkeyTracker::default().process_key_full(
            preset,
            switch,
            convert,
            selection,
            undo,
            false,
            HoldEnglishKey::None,
            b'Z' as u32,
            IBUS_CONTROL_MASK | IBUS_SHIFT_MASK,
        )
    };
    let (same, unset) = (ctrl_shift(0x5A), ctrl_shift(0));
    let custom = SwitchPreset::Custom;
    assert_eq!(signal(custom, same, same, same, same), HotkeySignal::ToggleVe);
    assert_eq!(signal(custom, unset, same, same, same), HotkeySignal::ConvertClipboard);
    assert_eq!(signal(custom, unset, unset, same, same), HotkeySignal::UndoLastWord);
    assert_eq!(signal(custom, unset, unset, same, unset), HotkeySignal::ConvertSelection);

    let alt_z = |state| {
        HotkeyTracker::default().process_key(SwitchPreset::AltZ, unset, unset, b'Z' as u32, state)
    };
    assert_eq!(alt_z(IBUS_MOD1_MASK | IBUS_LOCK_MASK), HotkeySignal::ToggleVe);
    for other in [IBUS_SHIFT_MASK, IBUS_CONTROL_MASK, REAL_MOD4] {
        assert_eq!(alt_z(IBUS_MOD1_MASK | other), HotkeySignal::None, "{other:#x}");
    }
}

#[test]
fn super_and_lock_modifiers_are_recognised() {
    assert_ne!(IBUS_MOD4_MASK & REAL_MOD4, 0);
    let mut sess = IbusSession::new(Config::default());
    sess.set_capabilities(IBUS_CAP_PREEDIT_TEXT);
    let res = sess.process_key('a' as u32, 0, REAL_MOD4);
    assert!(!res.handled && res.ops.is_empty());

    for key in [NUM_LOCK, 0xff14, 0xffe6, 0xfe03] {
        assert!(is_modifier_keyval(key), "{key:#x}");
    }
    let mut client = Client::new(Config::default(), IBUS_CAP_PREEDIT_TEXT, "");
    client.type_keys("vie");
    assert!(!client.press(NUM_LOCK));
    client.type_keys("ejt ");
    assert_eq!(client.screen(), "việt ");
}

#[test]
fn hotkey_codes_are_virtual_keys_in_both_directions() {
    for (i, sym) in ")!@#$%^&*(".bytes().enumerate() {
        let vk = 0x30 + i as u32;
        assert!(gdk_keyval_matches_vk(vk, sym as u32), "{}", sym as char);
        assert_eq!(gdk_keyval_to_vk(sym as u32), vk);
        assert_eq!(gdk_keyval_to_vk(vk), vk);
    }
    for (sym, vk) in [
        (0xff50, 0x24), (0xff51, 0x25), (0xff52, 0x26), (0xff53, 0x27), (0xff54, 0x28),
        (0xff55, 0x21), (0xff56, 0x22), (0xff57, 0x23), (0xff63, 0x2D), (0xffff, 0x2E),
        (0xff61, 0x2C), (0xff13, 0x13), (0xff67, 0x5D), (0xff1b, 0x1B), (0xff08, 0x08),
        (0xffb0, 0x60), (0xffb9, 0x69), (0xffab, 0x6B), (0xff95, 0x24), (0xffca, 0x7C),
    ] {
        assert_eq!(gdk_keyval_to_vk(sym), vk, "{sym:#x}");
        assert!(gdk_keyval_matches_vk(vk, sym), "{sym:#x}");
    }
    assert_eq!(gdk_keyval_to_vk(0x01a1), 0x01a1);
    assert!(!gdk_keyval_matches_vk(0, 0x01a1));
    assert!(!gdk_keyval_matches_vk(0x28, '(' as u32));
    assert!(gdk_keyval_matches_vk(0xff50, 0xff50));
    let combo = HotkeyCombo { ctrl: true, shift: false, alt: false, win_cmd: false, key_code: 0x24 };
    assert!(format_hotkey_linux(combo).contains("Home"));
}

#[test]
fn keys_without_a_virtual_key_still_make_working_hotkeys() {
    for keysym in [0xe9, 0xc9, 0xbb, 0xf7, 0x01a1, 0x1008_ff13, 0x0100_1ea1] {
        let key_code = gdk_keyval_to_vk(keysym);
        assert_ne!(key_code, 0, "{keysym:#x}");
        let combo = HotkeyCombo { ctrl: true, shift: false, alt: false, win_cmd: false, key_code };
        assert!(matches_combo(combo, keysym, IBUS_CONTROL_MASK), "{keysym:#x}");
        assert!(!matches_combo(combo, 'k' as u32, IBUS_CONTROL_MASK), "{keysym:#x}");
    }
    let accented = HotkeyCombo {
        ctrl: true,
        shift: false,
        alt: false,
        win_cmd: false,
        key_code: gdk_keyval_to_vk(0xe9),
    };
    assert_eq!(format_hotkey_linux(accented), "Ctrl + É");
    assert_eq!(accented.key_code, 0xe9);
    assert!(!gdk_keyval_matches_vk(0xbb, 0xbb));
    assert!(gdk_keyval_matches_vk(0xbb, '=' as u32));
    assert_eq!(gdk_keyval_to_vk(0), 0);
    assert_eq!(gdk_keyval_to_vk(0x00ff_ffff), 0);
}

#[test]
fn ctrl_shift_must_be_a_short_clean_tap() {
    let press = |tracker: &mut HotkeyTracker, key: u32, state: u32| {
        tracker.process_key(
            SwitchPreset::CtrlShift,
            HotkeyCombo::default(),
            HotkeyCombo::default(),
            key,
            state,
        )
    };
    let both = IBUS_CONTROL_MASK | IBUS_SHIFT_MASK;

    let mut tracker = HotkeyTracker::default();
    press(&mut tracker, KEY_CONTROL_L, 0);
    press(&mut tracker, KEY_SHIFT_L, IBUS_CONTROL_MASK);
    thread::sleep(Duration::from_millis(560));
    assert_eq!(press(&mut tracker, KEY_SHIFT_L, both | IBUS_RELEASE_MASK), HotkeySignal::None);
    press(&mut tracker, KEY_CONTROL_L, IBUS_CONTROL_MASK | IBUS_RELEASE_MASK);

    press(&mut tracker, KEY_CONTROL_L, 0);
    press(&mut tracker, KEY_SHIFT_L, IBUS_CONTROL_MASK);
    assert_eq!(press(&mut tracker, KEY_SHIFT_L, both | IBUS_RELEASE_MASK), HotkeySignal::ToggleVe);
    press(&mut tracker, KEY_CONTROL_L, IBUS_CONTROL_MASK | IBUS_RELEASE_MASK);

    for foreign in [IBUS_MOD1_MASK, REAL_MOD4] {
        press(&mut tracker, KEY_CONTROL_L, foreign);
        press(&mut tracker, KEY_SHIFT_L, IBUS_CONTROL_MASK | foreign);
        let up = press(&mut tracker, KEY_SHIFT_L, both | foreign | IBUS_RELEASE_MASK);
        assert_eq!(up, HotkeySignal::None);
        press(&mut tracker, KEY_CONTROL_L, IBUS_CONTROL_MASK | IBUS_RELEASE_MASK);
    }
}

#[test]
fn hold_and_quick_switch_keys_do_not_leak() {
    let mut sess = IbusSession::new(Config { hold_english_key: HoldEnglishKey::CapsLock, ..Config::default() });
    sess.set_capabilities(IBUS_CAP_PREEDIT_TEXT);
    let down = sess.process_key(KEY_CAPS_LOCK, 58, 0);
    assert!(down.handled && down.ops.contains(&IbusOp::ReleaseCapsLock));
    assert_eq!(
        sess.process_key('A' as u32, 30, IBUS_LOCK_MASK).ops,
        vec![IbusOp::CommitText("a".to_string())]
    );
    assert!(sess.process_key(KEY_CAPS_LOCK, 58, IBUS_LOCK_MASK | IBUS_RELEASE_MASK).handled);
    assert!(!sess.hold_english_active);

    let mut sess = IbusSession::new(Config { hold_english_key: HoldEnglishKey::RightCtrl, ..Config::default() });
    sess.set_capabilities(IBUS_CAP_PREEDIT_TEXT);
    assert!(sess.process_key(KEY_CONTROL_R, 97, 0).handled);
    let typed = sess.process_key('w' as u32, 17, IBUS_CONTROL_MASK);
    assert!(typed.handled);
    assert_eq!(typed.ops, vec![IbusOp::CommitText("w".to_string())]);
    assert!(sess.process_key(KEY_CONTROL_R, 97, IBUS_CONTROL_MASK | IBUS_RELEASE_MASK).handled);

    let mut sess = IbusSession::new(Config { quick_capslock_switch: true, ..Config::default() });
    sess.set_capabilities(IBUS_CAP_PREEDIT_TEXT);
    let mut ops = sess.process_key(KEY_CAPS_LOCK, 58, 0).ops;
    ops.extend(sess.process_key(KEY_CAPS_LOCK, 58, IBUS_LOCK_MASK | IBUS_RELEASE_MASK).ops);
    assert!(ops.contains(&IbusOp::ReleaseCapsLock), "{ops:?}");
}

#[test]
fn selection_copy_needs_a_new_clipboard_value() {
    let start = Instant::now();
    let late = start + SELECTION_COPY_LIMIT + Duration::from_millis(1);
    let watch = SelectionCopyWatch::new(Some("marker".to_string()), start);
    let marker = Some("marker".to_string());
    assert_eq!(watch.check(marker.clone(), start), SelectionCopy::Waiting);
    assert_eq!(watch.check(None, start), SelectionCopy::Waiting);
    assert_eq!(watch.check(marker, late), SelectionCopy::NothingCopied);
    assert_eq!(watch.check(Some(String::new()), late), SelectionCopy::NothingCopied);
    let copied = watch.check(Some("old".to_string()), start);
    assert_eq!(copied, SelectionCopy::Copied("old".to_string()));
}

#[test]
fn wayland_pastes_the_converted_selection_before_restoring_the_clipboard() {
    let unicode = "Việt Nam đất nước mến yêu";
    let copied = SelectionCopy::Copied(convert_text(unicode, Charset::Unicode, Charset::Tcvn3, CaseTransform::None));
    let text = unicode.to_string();
    assert_eq!(plan_selection_paste(&copied, true, true), SelectionPaste::PasteThenRestore(text.clone()));
    assert_eq!(plan_selection_paste(&copied, true, false), SelectionPaste::RestoreThenPaste(text.clone()));
    for wayland in [false, true] {
        let unchanged = SelectionCopy::Copied(text.clone());
        assert_eq!(plan_selection_paste(&copied, false, wayland), SelectionPaste::RestoreOnly);
        assert_eq!(plan_selection_paste(&unchanged, true, wayland), SelectionPaste::RestoreOnly);
        assert_eq!(plan_selection_paste(&SelectionCopy::NothingCopied, true, wayland), SelectionPaste::RestoreOnly);
    }
}

#[test]
fn replaced_binary_marker_is_removed() {
    let strip = |raw: &str| strip_deleted_marker(PathBuf::from(raw));
    assert_eq!(strip("/usr/bin/mskey-linux (deleted)"), PathBuf::from("/usr/bin/mskey-linux"));
    assert_eq!(strip("/usr/bin/mskey-linux"), PathBuf::from("/usr/bin/mskey-linux"));
}

#[test]
fn concurrent_saves_never_mix_or_leave_temp_files() {
    let dir = temp_dir("saves");
    let path = dir.join("config.json");
    save_config_at(&path, &Config::default());
    let writers: Vec<_> = (0..4)
        .map(|n| {
            let path = path.clone();
            thread::spawn(move || {
                for i in 0..25 {
                    let macros = (0..(n * 40 + i))
                        .map(|m| MacroEntry { shortcut: format!("k{m}"), expansion: "x".repeat(50), enabled: true })
                        .collect();
                    save_config_at(&path, &Config { macros, ..Config::default() });
                }
            })
        })
        .collect();
    for writer in writers {
        writer.join().expect("writer thread");
    }
    let body = fs::read_to_string(&path).expect("read the config");
    serde_json::from_str::<Config>(&body).expect("the config is complete");
    let mut left: Vec<_> = fs::read_dir(&dir)
        .expect("list the directory")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["config.json", "config.json.lock"]);
    remove_temp_dir(&dir);
}

#[test]
fn unreadable_config_is_reported_instead_of_replaced_by_defaults() {
    let dir = temp_dir("unreadable");
    let path = dir.join("config.json");
    assert!(load_readable_config_at(&path).is_none());
    fs::write(&path, "").expect("write an empty file");
    assert!(load_readable_config_at(&path).is_none());
    save_config_at(&path, &Config { show_caret_osd: true, ..Config::default() });
    assert!(load_readable_config_at(&path).is_some_and(|c| c.show_caret_osd));
    remove_temp_dir(&dir);
}

#[test]
fn a_toggle_keeps_settings_saved_by_the_other_process() {
    let dir = temp_dir("toggle");
    let path = dir.join("config.json");
    let in_memory = Config::default();
    save_config_at(&path, &in_memory);
    let seen = effective_mtime_at(&path, &in_memory);
    thread::sleep(Duration::from_millis(30));
    save_config_at(&path, &Config { charset: Charset::Tcvn3, ..Config::default() });
    let next = save_change_at(&path, seen, &in_memory, |c| c.vietnamese_enabled = false);
    assert_eq!(next.seen_mtime, effective_mtime_at(&path, &next.config));
    assert!(next.is_stored);
    let next = next.config;
    let stored = load_config_at(&path);
    for cfg in [&next, &stored] {
        assert_eq!(cfg.charset, Charset::Tcvn3);
        assert!(!cfg.vietnamese_enabled);
    }
    remove_temp_dir(&dir);
}

#[test]
fn a_config_that_cannot_be_read_is_never_replaced_by_defaults() {
    let dir = temp_dir("read-error");
    let path = dir.join("config.json");
    fs::create_dir(&path).expect("block the config path");
    assert!(read_saved_config_at(&path).is_err());
    let (started, seen) = load_config_and_mtime_at(&path);
    assert_eq!(seen, NEVER_READ);
    let toggled = save_change_at(&path, seen, &started, |c| c.vietnamese_enabled = false);
    assert_eq!(toggled.seen_mtime, NEVER_READ);
    assert!(!toggled.is_stored);
    assert!(!toggled.config.vietnamese_enabled);
    assert!(path.is_dir());
    let mut left: Vec<_> =
        fs::read_dir(&dir).expect("list the directory").flatten().map(|e| e.file_name()).collect();
    left.sort();
    assert_eq!(left, ["config.json", "config.json.lock"]);
    assert!(!save_config_at(&path, &started));
    assert!(unreadable_config_notice(&path).is_some_and(|text| text.contains("config.json")));

    fs::remove_dir(&path).expect("unblock the config path");
    let mine = Config { charset: Charset::Tcvn3, ..Config::default() };
    assert_eq!(unreadable_config_notice(&path), None);
    assert!(save_config_at(&path, &mine));
    assert_eq!(unreadable_config_notice(&path), None);
    let saved = save_change_at(&path, toggled.seen_mtime, &toggled.config, |c| c.show_caret_osd = true);
    assert_eq!(saved.config.charset, Charset::Tcvn3);
    assert_eq!(load_config_at(&path), saved.config);
    remove_temp_dir(&dir);
}

#[test]
fn a_change_that_cannot_be_written_is_reported_and_kept_for_the_next_save() {
    let dir = temp_dir("write-error");
    let path = dir.join("c".repeat(250));
    let stored = Config::default();
    fs::write(&path, stored.to_json_pretty().expect("serialise")).expect("write the config");
    let (started, seen) = load_config_and_mtime_at(&path);
    assert_ne!(seen, NEVER_READ);
    assert!(!save_config_at(&path, &started));

    let first = save_change_at(&path, seen, &started, |c| c.vietnamese_enabled = false);
    assert!(!first.is_stored);
    assert_eq!(first.seen_mtime, seen);
    let second = save_change_at(&path, first.seen_mtime, &first.config, |c| c.charset = Charset::Tcvn3);
    assert!(!second.is_stored);
    assert!(!second.config.vietnamese_enabled);
    assert_eq!(second.config.charset, Charset::Tcvn3);
    assert_eq!(load_config_at(&path), stored);
    remove_temp_dir(&dir);
}

#[test]
fn a_damaged_config_is_reported_with_its_copy() {
    let dir = temp_dir("damaged");
    let path = dir.join("config.json");
    fs::write(&path, "").expect("write an empty file");
    assert_eq!(unreadable_config_notice(&path), None);
    fs::write(&path, "{\"charset\":").expect("write a damaged file");
    assert_eq!(load_config_at(&path), Config::default());
    let notice = unreadable_config_notice(&path).expect("a notice");
    let copy = fs::read_dir(&dir)
        .expect("list the directory")
        .flatten()
        .map(|e| e.path())
        .find(|p| p.to_string_lossy().ends_with(".bak"))
        .expect("a copy");
    assert!(notice.contains(&copy.display().to_string()), "{notice}");
    remove_temp_dir(&dir);
}

fn while_another_writer_holds_the_lock<T>(
    path: &std::path::Path,
    theirs: &Config,
    act: impl FnOnce() -> T,
) -> T {
    let (held, is_held) = std::sync::mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(move || {
            let _lock = ConfigLock::acquire(path);
            held.send(()).expect("report the lock");
            thread::sleep(Duration::from_millis(80));
            fs::write(path, theirs.to_json_pretty().expect("serialise")).expect("write the config");
        });
        is_held.recv().expect("wait for the lock");
        act()
    })
}

#[test]
fn loads_and_saves_wait_for_another_writer() {
    let dir = temp_dir("lock");
    let path = dir.join("config.json");
    let shared = dir.join("shared.json");
    let theirs = Config { charset: Charset::Tcvn3, ..Config::default() };
    let mine = Config { show_caret_osd: !Config::default().show_caret_osd, ..Config::default() };

    save_config_at(&path, &Config::default());
    while_another_writer_holds_the_lock(&path, &theirs, || save_config_at(&path, &mine));
    assert_eq!(load_config_at(&path), mine);

    let changed = while_another_writer_holds_the_lock(&path, &theirs, || {
        save_change_at(&path, 1, &mine, |c| c.show_caret_osd = mine.show_caret_osd)
    });
    assert_eq!(changed.config.charset, Charset::Tcvn3);
    assert_eq!(load_config_at(&path), Config { charset: Charset::Tcvn3, ..mine.clone() });

    let sync_config_path = shared.to_string_lossy().into_owned();
    save_config_at(&path, &Config { sync_config_path: sync_config_path.clone(), ..Config::default() });
    let theirs = Config { sync_config_path, ..theirs };
    let loaded = while_another_writer_holds_the_lock(&path, &theirs, || load_config_at(&path));
    assert_eq!(loaded.charset, Charset::Tcvn3);
    remove_temp_dir(&dir);
}

#[cfg(unix)]
#[test]
fn settings_survive_a_start_without_read_permission() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("permission");
    let path = dir.join("config.json");
    let mine = Config { charset: Charset::Tcvn3, ..Config::default() };
    save_config_at(&path, &mine);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("hide the config");
    let is_root = fs::read(&path).is_ok();
    let (started, seen) = load_config_and_mtime_at(&path);
    let toggled = save_change_at(&path, seen, &started, |c| c.vietnamese_enabled = false);
    assert_eq!(save_config_at(&path, &started), is_root);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("show the config");
    if !is_root {
        assert_eq!(load_config_at(&path), mine);
    }
    let saved = save_change_at(&path, toggled.seen_mtime, &toggled.config, |c| c.show_caret_osd = true);
    assert_eq!(saved.config.charset, Charset::Tcvn3);
    assert_eq!(load_config_at(&path), saved.config);
    remove_temp_dir(&dir);
}

#[test]
fn a_login_start_checks_for_updates_without_the_settings_window() {
    let task = |show_on_startup, check_updates_on_start| {
        login_task(&Config { show_on_startup, check_updates_on_start, ..Config::default() })
    };
    assert_eq!(task(false, false), LoginTask::Nothing);
    assert_eq!(task(false, true), LoginTask::AnnounceUpdate);
    assert_eq!(task(true, false), LoginTask::OpenSettings);
    assert_eq!(task(true, true), LoginTask::OpenSettings);
}
