#![cfg(target_os = "linux")]

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::Instant;

use mskey_core::{Config, HotkeyAction, HotkeyCombo, InputMethod, MacroEntry, ThemeMode};
use mskey_linux::config_store::{load_config_at, save_config_at};
use mskey_linux::gio_ffi::{cstr, from_cstr};
use mskey_linux::gtk_ffi::{
    GdkEventKey, GtkWidget, gtk_adjustment_get_value, gtk_button_clicked, gtk_combo_box_get_active,
    gtk_combo_box_set_active, gtk_combo_box_text_append_text, gtk_combo_box_text_new, gtk_container_add,
    gtk_entry_get_text, gtk_entry_set_text, gtk_label_get_text, gtk_offscreen_window_new,
    gtk_scrolled_window_get_vadjustment, gtk_switch_get_active, gtk_switch_set_active,
    gtk_toggle_button_get_active, gtk_widget_destroy, gtk_widget_get_sensitive, gtk_widget_show_all,
    gtk_window_get_focus,
};
use mskey_linux::gtk_helpers::{COMBO_WIDTH, DialogHost, host_dialogs};
use mskey_linux::gtk_theme::{is_high_contrast, use_system_theme};
use mskey_linux::keyval::{IBUS_CONTROL_MASK, KEY_ESCAPE, KEY_RETURN, KEY_TAB};
use mskey_linux::settings_actions::{
    UNSAVED_CLOSE, last_notice, may_close, notice, on_config_poll, on_try_key, on_window_key,
};
use mskey_linux::settings_model::{Choice, METHODS, Page, System, Toggle, choice_options};
use mskey_linux::settings_page::KEY_FOCUS_CLASS;
use mskey_linux::settings_pages::{Action, Control, MACRO_OFF, RowId, RowView};
use mskey_linux::settings_run::ensure_gtk_init;
use mskey_linux::settings_shot::{
    click_dialog, descendants, dialog_button, dialog_buttons, dialog_entries, dialog_texts, fixture_config, focus_order,
    focus_with_keyboard, gone_flag, has_class, layout_faults, left_edge, open_state, press_tab, pump, rich_fixture,
    scroll_over, show_page, show_search, size_of, snapshot, snapshot_dialog, type_into, type_sample,
};
use mskey_linux::settings_state::SettingsState;
use mskey_linux::settings_ui::{Bound, BoundControl, a11y_name, live_widgets, set_ui_scale, with_app};
use mskey_linux::settings_window::{CLOSE_LABEL, TITLE_BAR, close_window, refresh};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("mskey-window-{name}-{}", std::process::id()));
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

fn open(path: &Path, cfg: &Config, size: (i32, i32)) -> *mut GtkWidget {
    assert!(save_config_at(path, cfg));
    open_state(SettingsState::load(path.to_path_buf(), System::LINUX_X11), size)
}

fn bound() -> Vec<Bound> {
    with_app(|app| app.bound.clone()).unwrap()
}

fn item(id: RowId) -> Bound {
    bound().into_iter().find(|item| item.id == id).unwrap_or_else(|| panic!("{id:?} is not on the page"))
}

fn view(id: RowId) -> RowView {
    let rows = with_app(|app| app.shown.iter().flat_map(|group| group.rows.clone()).collect::<Vec<_>>()).unwrap();
    rows.into_iter().find(|row| row.id == id).unwrap()
}

fn label_text(label: *mut GtkWidget) -> String {
    unsafe { from_cstr(gtk_label_get_text(label)) }
}

fn entry_text(entry: *mut GtkWidget) -> String {
    unsafe { from_cstr(gtk_entry_get_text(entry)) }
}

fn key_event(keyval: u32, state: u32) -> GdkEventKey {
    GdkEventKey {
        type_: 8,
        window: ptr::null_mut(),
        send_event: 0,
        time: 0,
        state,
        keyval,
        length: 0,
        string: ptr::null_mut(),
        hardware_keycode: 0,
        group: 0,
        is_modifier: 0,
    }
}

fn click(button: *mut GtkWidget) {
    unsafe { gtk_button_clicked(button) };
    pump();
}

fn check_switch(path: &Path, id: RowId, toggle: Toggle) {
    let BoundControl::Switch(widget) = item(id).control else {
        panic!("{id:?} is not a switch");
    };
    let before = toggle.get(&load_config_at(path));
    assert_eq!(unsafe { gtk_switch_get_active(widget) } != 0, before, "{}", toggle.field());
    unsafe { gtk_switch_set_active(widget, i32::from(!before)) };
    pump();
    assert_eq!(toggle.get(&load_config_at(path)), !before, "{} was not stored", toggle.field());
    let BoundControl::Switch(widget) = item(id).control else {
        panic!("{id:?} is not a switch");
    };
    unsafe { gtk_switch_set_active(widget, i32::from(before)) };
    pump();
    assert_eq!(toggle.get(&load_config_at(path)), before);
}

fn check_combo(path: &Path, id: RowId) {
    let RowId::Choice(choice) = id else {
        panic!("{id:?} is not a choice");
    };
    let Control::Choice { options: labels, .. } = view(id).control else {
        panic!("{id:?} is not a drop-down");
    };
    assert!(!labels.is_empty());
    for label in labels.iter().rev() {
        let Control::Choice { options, .. } = view(id).control else {
            panic!("{id:?} is not a drop-down");
        };
        let Some(index) = options.iter().position(|option| option == label) else {
            continue;
        };
        let BoundControl::Combo(widget) = item(id).control else {
            panic!("{id:?} is not a drop-down");
        };
        unsafe { gtk_combo_box_set_active(widget, index as i32) };
        pump();
        if last_notice().is_some() {
            continue;
        }
        let (stored, active) = choice_options(choice, &load_config_at(path), System::LINUX_X11);
        assert_eq!(&stored[active], label, "{} was not stored", choice.field());
    }
}

fn check_keys(path: &Path, id: RowId, action: HotkeyAction, key_code: u32) {
    let BoundControl::Keys(widget) = item(id).control else {
        panic!("{id:?} has no key chips");
    };
    assert!(a11y_name(widget).contains(" + "), "{}", a11y_name(widget));
    let combo = HotkeyCombo { ctrl: true, alt: true, shift: false, win_cmd: false, key_code };
    with_app(|app| {
        app.state.set_hotkey(action, combo).unwrap();
        refresh(app);
    });
    pump();
    assert_eq!(mskey_linux::settings_model::hotkey_of(&load_config_at(path), action), combo);
    let BoundControl::Keys(widget) = item(id).control else {
        panic!("{id:?} has no key chips");
    };
    let expected = mskey_linux::keyval::format_hotkey_linux(combo);
    assert!(a11y_name(widget).ends_with(&expected), "{} does not show {expected}", a11y_name(widget));
}

fn controls_store_every_field(dir: &TempDir) {
    let path = dir.config();
    set_ui_scale(1.0);
    open(&path, &fixture_config(), (720, 640));
    let mut reached: BTreeSet<String> = BTreeSet::new();
    let mut actions: Vec<Action> = Vec::new();
    let mut next_key = 0x41;
    for page in Page::ALL {
        show_page(page);
        let ids: Vec<RowId> = bound().iter().map(|item| item.id).collect();
        for id in ids {
            reached.extend(id.fields().into_iter().map(str::to_string));
            actions.extend(view(id).buttons.iter().map(|button| button.action));
            for widget in item(id).focusables() {
                assert!(!a11y_name(widget).is_empty(), "{id:?} has a control without a name");
            }
            match (id, item(id).control) {
                (RowId::Toggle(toggle), BoundControl::Switch(_)) => check_switch(&path, id, toggle),
                (RowId::Choice(_), BoundControl::Combo(_)) => check_combo(&path, id),
                (RowId::Choice(_), BoundControl::Radios(radios)) => {
                    for (index, (method, _)) in METHODS.into_iter().enumerate().rev() {
                        click(radios[index]);
                        assert_eq!(load_config_at(&path).input_method, method);
                    }
                }
                (RowId::Keys(action), BoundControl::Keys(_)) => {
                    next_key += 1;
                    check_keys(&path, id, action, next_key);
                }
                (RowId::Try, BoundControl::Try(_)) => {
                    assert_eq!(type_sample("Xin chaof Vieejt Nam").as_deref(), Some("Xin chào Việt Nam"));
                }
                (_, BoundControl::None) => {}
                (id, _) => panic!("{id:?} has a control the test does not know"),
            }
        }
    }
    for field in [
        "input_method", "charset", "active_profile", "profiles", "custom_keymap", "modern_tone", "free_tone",
        "auto_capitalize_sentence", "spelling_check", "auto_restore_wrong_word", "esc_restore", "smart_code_bypass",
        "allow_fjwz", "reedit_surrounding_word", "user_dict_words", "quick_w_to_u_horn", "quick_brackets",
        "quick_telex", "quick_start_consonant", "quick_end_consonant", "macros", "macro_enabled",
        "macro_when_english", "macro_trigger_tab_only", "switch_preset", "custom_switch_hotkey", "hold_english_key",
        "quick_capslock_switch", "clipboard_convert_hotkey", "convert_selection_hotkey", "undo_last_word_hotkey",
        "mechanism", "send_delay_ms", "use_clipboard_send", "paste_via_shift_insert", "standard_key_send",
        "fix_browser_suggest_1", "fix_browser_suggest_2", "disable_on_non_us_layout", "theme", "show_switch_osd",
        "show_caret_osd", "beep_on_switch", "auto_start", "show_on_startup", "sync_config_path",
        "check_updates_on_start",
    ] {
        assert!(reached.contains(field), "{field} has no control in the window");
    }
    for action in [
        Action::SaveProfile, Action::EditKeys, Action::OpenDict, Action::MacroOpen, Action::MacroAdd,
        Action::MacroImport, Action::MacroExport, Action::MacroDelete(0), Action::OpenConverter, Action::SyncPick,
        Action::BackupImport, Action::BackupExport, Action::EvkeyImport, Action::OpenConfigDir,
        Action::RestoreDefaults, Action::Update,
    ] {
        assert!(actions.contains(&action), "{action:?} has no button in the window");
    }

    show_page(Page::Macros);
    assert_eq!(load_config_at(&path).macros.len(), 2);
    click(item(RowId::Macro(0)).buttons[0]);
    assert_eq!(load_config_at(&path).macros.len(), 1);
    assert_eq!(label_text(item(RowId::MacroSummary).label), "1 mục");
    click(item(RowId::MacroUndo).buttons[0]);
    assert_eq!(load_config_at(&path).macros, fixture_config().macros);
    assert!(bound().iter().all(|item| item.id != RowId::MacroUndo));
}

fn the_mode_key_theme_and_outside_changes_show_at_once(dir: &TempDir) {
    let path = dir.config();
    open(&path, &fixture_config(), (720, 640));
    let chrome = with_app(|app| app.chrome).unwrap();
    assert_eq!(label_text(chrome.cap), "V");
    click(chrome.mode_button);
    assert!(!load_config_at(&path).vietnamese_enabled);
    assert_eq!((label_text(chrome.cap), label_text(chrome.mode_name)), ("E".to_string(), "Tiếng Anh".to_string()));
    assert!(a11y_name(chrome.mode_button).contains("Tiếng Anh"));

    assert_eq!(with_app(|app| app.dark), Some(false));
    click(chrome.theme_button);
    assert_eq!(load_config_at(&path).theme, ThemeMode::Dark);
    assert_eq!(with_app(|app| app.dark), Some(true));
    assert_eq!(a11y_name(chrome.theme_button), "Chuyển sang giao diện sáng");

    let outside = Config { input_method: InputMethod::Vni, vietnamese_enabled: true, ..load_config_at(&path) };
    assert!(save_config_at(&path, &outside));
    with_app(|app| app.state.seen_mtime = 1);
    unsafe { on_config_poll(ptr::null_mut()) };
    pump();
    assert_eq!(label_text(chrome.cap), "V");
    let BoundControl::Radios(radios) = item(RowId::Choice(mskey_linux::settings_model::Choice::Method)).control else {
        panic!("the input method is not a segmented control");
    };
    assert_ne!(unsafe { gtk_toggle_button_get_active(radios[1]) }, 0);
}

fn search_shows_live_controls(dir: &TempDir) {
    let path = dir.config();
    let win = open(&path, &fixture_config(), (720, 640));
    show_page(Page::Hotkeys);
    let search = with_app(|app| app.chrome.search).unwrap();
    let query = cstr("KIEM TRA CHINH TA");
    unsafe { gtk_entry_set_text(search, query.as_ptr()) };
    pump();
    let spelling = RowId::Toggle(Toggle::SpellingCheck);
    assert_eq!(bound().iter().filter(|item| item.id == spelling).count(), 1);
    check_switch(&path, spelling, Toggle::SpellingCheck);

    show_search("zzzz");
    assert_eq!(bound()[0].id, RowId::NoMatch);
    assert_eq!(label_text(bound()[0].label), "Không có cài đặt nào khớp");

    let mut escape = key_event(KEY_ESCAPE, 0);
    assert_eq!(unsafe { on_window_key(win, &mut escape, ptr::null_mut()) }, 1);
    pump();
    assert_eq!(entry_text(search), "");
    assert_eq!(with_app(|app| (app.state.page, app.state.is_searching())), Some((Page::Hotkeys, false)));
    assert!(bound().iter().any(|item| item.id == RowId::Converter));
    assert_eq!(unsafe { on_window_key(win, &mut escape, ptr::null_mut()) }, 0);

    let mut find = key_event(0x66, IBUS_CONTROL_MASK);
    assert_eq!(unsafe { on_window_key(win, &mut find, ptr::null_mut()) }, 1);
    assert_eq!(unsafe { gtk_window_get_focus(win) }, search);
}

fn highlighted_pages() -> Vec<Page> {
    let items = with_app(|app| app.chrome.nav_items).unwrap();
    Page::ALL
        .into_iter()
        .zip(items)
        .filter(|(_, (radio, _))| unsafe { gtk_toggle_button_get_active(*radio) } != 0)
        .map(|(page, _)| page)
        .collect()
}

fn a_search_leaves_no_page_highlighted(dir: &TempDir) {
    open(&dir.config(), &fixture_config(), (720, 640));
    let chrome = with_app(|app| app.chrome).unwrap();
    let search_for = |query: &str| {
        type_into(chrome.search, query);
        pump();
    };
    show_page(Page::Hotkeys);
    assert_eq!(highlighted_pages(), [Page::Hotkeys]);
    search_for("tự");
    assert_eq!(highlighted_pages(), []);
    click(chrome.mode_button);
    assert_eq!(highlighted_pages(), [], "a refresh during the search brought the highlight back");
    search_for("");
    assert_eq!(highlighted_pages(), [Page::Hotkeys]);

    for (index, page) in Page::ALL.into_iter().enumerate() {
        for last in [page, Page::Tone] {
            show_page(last);
            search_for("tự");
            click(chrome.nav_items[index].0);
            assert_eq!(entry_text(chrome.search), "");
            assert_eq!(with_app(|app| (app.state.page, app.state.is_searching())), Some((page, false)));
            assert_eq!(highlighted_pages(), [page]);
        }
    }
}

fn key_chips_end_where_the_other_controls_end(dir: &TempDir) {
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
        set_ui_scale(scale);
        let at = |length: i32| (f64::from(length) * scale).round() as i32;
        let win = open(&dir.config(), &fixture_config(), (at(720), at(640)));
        show_page(Page::Hotkeys);
        let right = |widget: *mut GtkWidget| {
            let (left, width) = left_edge(widget, win);
            left + width
        };
        let BoundControl::Switch(switch) = item(RowId::Toggle(Toggle::CapsSwitch)).control else {
            panic!("the Caps Lock row has no switch");
        };
        let edge = right(switch);
        assert_eq!(right(item(RowId::Converter).buttons[0]), edge, "the button at {scale}");
        let mut seen = 0;
        for row in bound() {
            let BoundControl::Keys(button) = row.control else {
                continue;
            };
            let caps: Vec<*mut GtkWidget> =
                descendants(button).into_iter().filter(|widget| has_class(*widget, "msk-kbd")).collect();
            let (first, last) = (caps[0], caps[caps.len() - 1]);
            assert_eq!(right(last), edge, "{:?} at {scale}", row.id);
            assert_eq!(right(button), edge + at(4), "{:?} lost its click area at {scale}", row.id);
            assert_eq!(left_edge(button, win).0, left_edge(first, win).0 - at(4), "{:?} at {scale}", row.id);
            seen += 1;
        }
        assert_eq!(seen, 4);
    }
    set_ui_scale(1.0);
}

fn a_failed_save_adds_a_retry_row(dir: &TempDir) {
    let blocker = dir.0.join("blocked");
    fs::write(&blocker, "not a folder").unwrap();
    let path = blocker.join("config.json");
    open_state(SettingsState::new(path.clone(), fixture_config(), 0, System::LINUX_X11), (720, 640));
    show_page(Page::Tone);
    let id = RowId::Toggle(Toggle::FreeTone);
    let wanted = !fixture_config().free_tone;
    let BoundControl::Switch(widget) = item(id).control else {
        panic!("free tone is not a switch");
    };
    unsafe { gtk_switch_set_active(widget, i32::from(wanted)) };
    pump();
    let top = bound().remove(0);
    assert_eq!(top.id, RowId::SaveError);
    assert_eq!(label_text(top.label), "Chưa lưu được thay đổi");
    assert_eq!(with_app(|app| app.shown[0].title.clone()).as_deref(), Some(""));
    assert!(label_text(top.sub).contains("blocked"), "{}", label_text(top.sub));
    assert_eq!(a11y_name(top.buttons[0]), "Thử lại");
    let BoundControl::Switch(widget) = item(id).control else {
        panic!("free tone is not a switch");
    };
    assert_eq!(unsafe { gtk_switch_get_active(widget) } != 0, wanted);
    show_page(Page::Macros);
    assert_eq!(bound()[0].id, RowId::SaveError);

    fs::remove_file(&blocker).unwrap();
    fs::create_dir_all(&blocker).unwrap();
    click(bound()[0].buttons[0]);
    assert!(bound().iter().all(|item| item.id != RowId::SaveError));
    assert_eq!(load_config_at(&path).free_tone, wanted);
}

fn focus_goes_through_the_navigation_then_the_page(dir: &TempDir) {
    let win = open(&dir.config(), &fixture_config(), (640, 480));
    let order = focus_order(win, 21);
    let expected = [
        "Đang gõ Tiếng Việt, bấm để chuyển, phím tắt Ctrl + Shift",
        "Tìm cài đặt",
        "Gõ phím",
        "Dấu và chính tả",
        "Gõ tắt",
        "Phím tắt",
        "Tương thích",
        "Hệ thống",
        "Gõ thử",
        "Kiểu gõ: Telex",
        "Kiểu gõ: VNI",
        "Kiểu gõ: VIQR",
        "Kiểu gõ: Telex giản lược",
        "Kiểu gõ: Tự đặt",
        "Bảng mã",
        "Hồ sơ",
        "Lưu hồ sơ",
        "Sửa phím",
        "Chuyển sang giao diện tối",
        "Đóng",
        "Đang gõ Tiếng Việt, bấm để chuyển, phím tắt Ctrl + Shift",
    ];
    assert_eq!(order, expected);

    show_page(Page::Tone);
    let scroller = with_app(|app| app.chrome.scroller).unwrap();
    let offset = || unsafe { gtk_adjustment_get_value(gtk_scrolled_window_get_vadjustment(scroller)) };
    assert_eq!(offset(), 0.0);
    let last = item(RowId::Toggle(Toggle::QuickEnd)).focusables()[0];
    for _ in 0..40 {
        if unsafe { gtk_window_get_focus(win) } == last {
            break;
        }
        press_tab(win);
    }
    pump();
    assert_eq!(unsafe { gtk_window_get_focus(win) }, last);
    assert!(offset() > 0.0, "the focused switch was not scrolled into view");
}

fn two_hundred_page_switches_leave_nothing_behind(dir: &TempDir) {
    open(&dir.config(), &fixture_config(), (720, 640));
    for page in Page::ALL {
        show_page(page);
    }
    let settled = live_widgets();
    let started = Instant::now();
    for round in 0..204 {
        show_page(Page::ALL[round % Page::ALL.len()]);
    }
    let each = started.elapsed().as_secs_f64() * 1000.0 / 204.0;
    assert_eq!(live_widgets(), settled, "widgets were left behind by page switches");
    assert!(each < 50.0, "a page switch took {each:.1} ms");
    for round in 0..40 {
        show_search(if round % 2 == 0 { "go" } else { "" });
    }
    show_page(Page::System);
    assert_eq!(live_widgets(), settled, "widgets were left behind by searches");
    close_window();
    pump();
    assert_eq!(live_widgets(), 0, "closing the window left widgets alive");
}

fn crowded_config(dir: &TempDir) -> Config {
    let long = "Công ty cổ phần xây lắp điện và thương mại dịch vụ tổng hợp Sông Hồng, chi nhánh Hà Nội";
    let macros = (0..7)
        .map(|index| MacroEntry {
            shortcut: format!("viettat{index}"),
            expansion: format!("{long} {index}"),
            enabled: true,
        })
        .collect();
    let mut cfg = Config {
        macros,
        sync_config_path: dir.0.join("Tài liệu của Nguyễn Văn A/đồng bộ giữa các máy/cấu hình/mskey-sync.json").display().to_string(),
        send_delay_ms: 7,
        ..fixture_config()
    };
    cfg.save_current_as_profile("Hồ sơ soạn thảo văn bản hành chính của phòng kế hoạch");
    assert!(cfg.profiles.iter().any(|profile| profile.name.starts_with("Hồ sơ soạn thảo")));
    cfg
}

fn the_layout_fits_at_every_scale(dir: &TempDir) {
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
        set_ui_scale(scale);
        let at = |length: f64| (length * scale).round() as i32;
        for size in [(at(640.0), at(480.0)), (at(720.0), at(640.0))] {
            let win = open(&dir.config(), &crowded_config(dir), size);
            with_app(|app| {
                app.state.save_error = Some("Không đọc hoặc ghi được tệp cấu hình".to_string());
                app.state.delete_macro(6);
                refresh(app);
            });
            for page in Page::ALL {
                show_page(page);
                let faults = layout_faults(win, size);
                assert!(faults.is_empty(), "{page:?} at {scale} in {size:?}:\n{}", faults.join("\n"));
            }
            show_search("a");
            let faults = layout_faults(win, size);
            assert!(faults.is_empty(), "search at {scale} in {size:?}:\n{}", faults.join("\n"));
        }
    }
    set_ui_scale(1.0);
}

fn png_size(file: &Path) -> (u32, u32) {
    let bytes = fs::read(file).unwrap();
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    let field = |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    assert!(bytes.len() > 4000, "{} is nearly empty", file.display());
    (field(16), field(20))
}

fn pages_are_drawn_to_png_without_touching_the_fixture(dir: &TempDir) {
    let path = dir.config();
    for (scale, size) in [(1.0, (640, 480)), (1.5, (1080, 960))] {
        set_ui_scale(scale);
        let cfg = Config { theme: ThemeMode::Dark, ..fixture_config() };
        let win = open(&path, &cfg, size);
        let stored = fs::read(&path).unwrap();
        for page in Page::ALL {
            show_page(page);
            let file = dir.0.join(format!("{}.png", page.slug()));
            snapshot(win, &file).unwrap();
            assert_eq!(png_size(&file), (size.0 as u32, size.1 as u32));
        }
        assert_eq!(fs::read(&path).unwrap(), stored);
    }
    set_ui_scale(1.0);
}

fn buttons_that_cannot_act_are_not_dead(dir: &TempDir) {
    open(&dir.config(), &fixture_config(), (720, 640));
    show_page(Page::System);
    let version = item(RowId::Version);
    assert_ne!(unsafe { gtk_widget_get_sensitive(version.buttons[0]) }, 0);
    assert_eq!(a11y_name(version.buttons[0]), "Kiểm tra bản mới");
    assert!(label_text(version.label).starts_with("MS Key "));
    let sync = item(RowId::Sync);
    assert_eq!(label_text(sync.sub), "Chưa chọn");
    assert_eq!(sync.buttons.len(), 1);
    let _: *mut c_void = sync.buttons[0];
}

fn run_action(hosts: Vec<DialogHost>, action: Action) {
    host_dialogs(hosts, || mskey_linux::settings_dialogs::run(action));
    pump();
}

fn a_wheel_over_a_drop_down_changes_nothing(dir: &TempDir) {
    let path = dir.config();
    open(&path, &fixture_config(), (720, 640));
    let holder = unsafe { gtk_offscreen_window_new() };
    let bare = unsafe { gtk_combo_box_text_new() };
    for option in ["một", "hai", "ba"] {
        let option = cstr(option);
        unsafe { gtk_combo_box_text_append_text(bare, option.as_ptr()) };
    }
    unsafe {
        gtk_combo_box_set_active(bare, 0);
        gtk_container_add(holder, bare);
        gtk_widget_show_all(holder);
    }
    pump();
    scroll_over(bare);
    assert_eq!(unsafe { gtk_combo_box_get_active(bare) }, 1, "the test wheel event does not reach a drop-down");
    unsafe { gtk_widget_destroy(holder) };

    for page in Page::ALL {
        show_page(page);
        let stored = fs::read(&path).unwrap();
        for item in bound() {
            let BoundControl::Combo(widget) = item.control else {
                continue;
            };
            let before = unsafe { gtk_combo_box_get_active(widget) };
            assert!(!scroll_over(widget), "{:?} swallowed the wheel instead of leaving it to the page", item.id);
            pump();
            assert_eq!(unsafe { gtk_combo_box_get_active(widget) }, before, "{:?} changed under the wheel", item.id);
        }
        assert_eq!(fs::read(&path).unwrap(), stored, "{page:?} stored a setting under the wheel");
    }
}

fn drop_downs_keep_their_width_and_the_bar_its_height(dir: &TempDir) {
    for scale in [1.0, 1.5, 2.0] {
        set_ui_scale(scale);
        let at = |length: i32| (f64::from(length) * scale).round() as i32;
        let cfg = Config { mechanism: mskey_core::Mechanism::KeyboardHook, ..crowded_config(dir) };
        open(&dir.config(), &cfg, (at(720), at(640)));
        let chrome = with_app(|app| app.chrome).unwrap();
        assert_eq!(size_of(chrome.bar).1, at(TITLE_BAR), "the title bar at {scale}");
        assert_eq!(a11y_name(chrome.close_button), CLOSE_LABEL);
        for page in Page::ALL {
            show_page(page);
            for item in bound() {
                if let BoundControl::Combo(widget) = item.control {
                    let wanted = if item.id == RowId::Choice(Choice::Profile) { at(136) } else { at(COMBO_WIDTH) };
                    assert_eq!(size_of(widget).0, wanted, "{:?} at {scale}", item.id);
                }
            }
        }
    }
    set_ui_scale(1.0);
}

fn a_switch_shows_keyboard_focus_around_itself(dir: &TempDir) {
    let win = open(&dir.config(), &fixture_config(), (720, 640));
    show_page(Page::Tone);
    let switches: Vec<*mut GtkWidget> = bound()
        .into_iter()
        .filter_map(|item| match item.control {
            BoundControl::Switch(widget) => Some(widget),
            _ => None,
        })
        .collect();
    assert!(!has_class(switches[0], KEY_FOCUS_CLASS));
    focus_with_keyboard(win, switches[0]);
    assert!(has_class(switches[0], KEY_FOCUS_CLASS), "the focused switch has no ring");
    focus_with_keyboard(win, switches[1]);
    assert!(has_class(switches[1], KEY_FOCUS_CLASS));
}

fn macros_show_their_state_and_keep_the_columns_straight(dir: &TempDir) {
    let win = open(&dir.config(), &rich_fixture(), (720, 640));
    show_page(Page::Macros);
    let long = item(RowId::Macro(2));
    let short = item(RowId::Macro(0));
    assert_eq!(left_edge(long.label, win).0, left_edge(short.label, win).0, "a long shortcut pushed its row aside");
    let off = item(RowId::Macro(3));
    assert_eq!(label_text(off.sub), MACRO_OFF);
    assert!(short.sub.is_null());
    assert!(layout_faults(win, (720, 640)).is_empty());
}

fn adding_a_macro_is_checked_in_the_open_prompt(dir: &TempDir) {
    let path = dir.config();
    open(&path, &fixture_config(), (720, 640));
    show_page(Page::Macros);
    let stored = fs::read(&path).unwrap();
    let check_path = path.clone();
    let prompt: DialogHost = Box::new(move |dialog| {
        let gone = gone_flag(dialog);
        let entries = dialog_entries(dialog);
        let add = dialog_button(dialog, "Thêm").unwrap();
        assert_eq!(unsafe { gtk_widget_get_sensitive(add) }, 0, "an empty prompt can be accepted");
        type_into(entries[0], "xin chao");
        assert_eq!(unsafe { gtk_widget_get_sensitive(add) }, 0);
        type_into(entries[1], "Xin chào");
        assert_ne!(unsafe { gtk_widget_get_sensitive(add) }, 0);
        assert!(click_dialog(dialog, "Thêm"));
        assert!(!gone.get(), "the prompt closed on a shortcut that can never run");
        assert_ne!(unsafe { gtk_widget_get_sensitive(add) }, 0, "a refused entry left the button switched off");
        assert!(dialog_texts(dialog).iter().any(|text| text.contains("khoảng trắng")), "{:?}", dialog_texts(dialog));

        type_into(entries[0], "VN");
        type_into(entries[1], "Vietnam");
        assert!(dialog_texts(dialog).iter().all(|text| !text.contains("khoảng trắng")));
        assert!(click_dialog(dialog, "Thêm"));
        assert!(!gone.get(), "the prompt closed although the replacement was refused");
        assert_eq!(fs::read(&check_path).unwrap(), stored, "the entry was replaced without a yes");
        assert!(click_dialog(dialog, "Thêm"));
        assert!(gone.get(), "the prompt stayed open after the replacement was accepted");
    });
    let refuse: DialogHost = Box::new(|dialog| {
        let texts = dialog_texts(dialog).join(" ");
        assert!(texts.contains("vn") && texts.contains("Việt Nam"), "{texts}");
        assert!(click_dialog(dialog, "Huỷ"));
    });
    let accept: DialogHost = Box::new(|dialog| {
        assert!(click_dialog(dialog, "Thay thế"));
    });
    run_action(vec![prompt, refuse, accept], Action::MacroAdd);
    let macros = load_config_at(&path).macros;
    assert_eq!(macros.len(), 2);
    assert_eq!((macros[0].shortcut.as_str(), macros[0].expansion.as_str()), ("vn", "Vietnam"));
}

fn saving_a_profile_starts_from_the_profile_in_use(dir: &TempDir) {
    let path = dir.config();
    open(&path, &rich_fixture(), (720, 640));
    let stored = fs::read(&path).unwrap();
    let seen = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let seen_by_host = seen.clone();
    run_action(
        vec![Box::new(move |dialog| {
            *seen_by_host.borrow_mut() = entry_text(dialog_entries(dialog)[0]);
            assert!(click_dialog(dialog, "Huỷ"));
        })],
        Action::SaveProfile,
    );
    assert_eq!(seen.borrow().as_str(), "Công việc");
    assert_eq!(fs::read(&path).unwrap(), stored);
}

fn closing_with_unsaved_changes_asks_first(dir: &TempDir) {
    let blocker = dir.0.join("close-blocked");
    fs::write(&blocker, "not a folder").unwrap();
    let path = blocker.join("config.json");
    let win = open_state(SettingsState::new(path.clone(), fixture_config(), 0, System::LINUX_X11), (640, 480));
    assert!(may_close());
    show_page(Page::Tone);
    let scroller = with_app(|app| app.chrome.scroller).unwrap();
    let offset = || unsafe { gtk_adjustment_get_value(gtk_scrolled_window_get_vadjustment(scroller)) };
    let last = item(RowId::Toggle(Toggle::QuickEnd)).focusables()[0];
    for _ in 0..40 {
        if unsafe { gtk_window_get_focus(win) } == last {
            break;
        }
        press_tab(win);
    }
    pump();
    assert!(offset() > 0.0);
    let on = unsafe { gtk_switch_get_active(last) } != 0;
    unsafe { gtk_switch_set_active(last, i32::from(!on)) };
    pump();
    assert_eq!(bound()[0].id, RowId::SaveError);
    assert_eq!(offset(), 0.0, "the failure row appeared above the visible part of the page");

    let asked = std::rc::Rc::new(std::cell::Cell::new(0));
    let (first, second) = (asked.clone(), asked.clone());
    let stay: DialogHost = Box::new(move |dialog| {
        first.set(first.get() + 1);
        assert!(dialog_texts(dialog).join(" ").contains("close-blocked"));
        let labels: Vec<String> = dialog_buttons(dialog).into_iter().map(|(label, _)| label).collect();
        assert_eq!(labels, ["Huỷ", UNSAVED_CLOSE]);
        assert!(click_dialog(dialog, "Huỷ"));
    });
    assert!(!host_dialogs(vec![stay], may_close), "the window closed and dropped the change");
    let leave: DialogHost = Box::new(move |dialog| {
        second.set(second.get() + 1);
        assert!(click_dialog(dialog, UNSAVED_CLOSE));
    });
    assert!(host_dialogs(vec![leave], may_close));
    assert_eq!(asked.get(), 2);

    fs::remove_file(&blocker).unwrap();
    fs::create_dir_all(&blocker).unwrap();
    assert!(host_dialogs(Vec::new(), may_close), "a change that could be saved still blocked closing");
    assert_eq!(load_config_at(&path).quick_end_consonant, !on);
}

fn the_test_field_stays_on_one_line(dir: &TempDir) {
    let cfg = Config {
        macros: vec![MacroEntry { shortcut: "dc".into(), expansion: "Số 1\nPhố Huế".into(), enabled: true }],
        ..fixture_config()
    };
    open(&dir.config(), &cfg, (720, 640));
    show_page(Page::Typing);
    let BoundControl::Try(entry) = item(RowId::Try).control else {
        panic!("the test field is missing");
    };
    assert_eq!(type_sample("dc").as_deref(), Some("dc"));
    let mut enter = key_event(KEY_RETURN, 0);
    assert_eq!(unsafe { on_try_key(entry, &mut enter, ptr::null_mut()) }, 1);
    assert_eq!(entry_text(entry), "Số 1↵Phố Huế");
    type_into(entry, "");
    assert_eq!(type_sample("dc").as_deref(), Some("dc"));
    let mut tab = key_event(KEY_TAB, 0);
    assert_eq!(unsafe { on_try_key(entry, &mut tab, ptr::null_mut()) }, 0, "Tab must still move the focus");
    assert_eq!(entry_text(entry), "Số 1↵Phố Huế");
}

fn dialogs_use_the_page_layout(dir: &TempDir) {
    let path = dir.config();
    fn labels(dialog: *mut GtkWidget) -> Vec<String> {
        dialog_buttons(dialog).into_iter().map(|(label, _)| label).collect()
    }
    for scale in [1.0, 1.5] {
        set_ui_scale(scale);
        let at = move |length: i32| (f64::from(length) * scale).round() as i32;
        open(&path, &rich_fixture(), (at(720), at(640)));
        let stored = fs::read(&path).unwrap();
        let shot = dir.0.join("dialog.png");
        let file = shot.clone();
        run_action(
            vec![Box::new(move |dialog| {
                let size = snapshot_dialog(dialog, &file).unwrap();
                assert_eq!(size, (at(520), at(480)));
                assert_eq!(labels(dialog), ["Nhập", "Xuất", "Bật/Tắt", "Xoá", "Đóng", "Lưu mục"]);
                let texts = dialog_texts(dialog);
                assert!(texts.iter().any(|text| text == MACRO_OFF) && texts.iter().all(|text| !text.contains("->")));
                assert_eq!(dialog_entries(dialog).len(), 3);
            })],
            Action::MacroOpen,
        );
        assert_eq!(png_size(&shot), (at(520) as u32, at(480) as u32));
        run_action(
            vec![Box::new(move |dialog| {
                assert_eq!(labels(dialog), ["Thêm từ Esc gần nhất", "Nhập", "Xuất", "Huỷ", "Lưu"]);
                assert!(dialog_texts(dialog).iter().all(|text| !text.contains("luôn được giữ nguyên")));
            })],
            Action::OpenDict,
        );
        run_action(
            vec![Box::new(move |dialog| {
                assert_eq!(labels(dialog), ["Mặc định", "Đóng", "Lưu"]);
                let entries = dialog_entries(dialog);
                assert_eq!(entries.len(), 16);
                for entry in entries {
                    assert_eq!(size_of(entry).0, at(56), "a key field stretched");
                }
            })],
            Action::EditKeys,
        );
        run_action(
            vec![Box::new(move |dialog| {
                assert_eq!(labels(dialog), ["Đọc clipboard", "Đóng", "Chuyển mã và sao chép"]);
                let texts = dialog_texts(dialog);
                for heading in ["Thiết lập chuyển mã", "Văn bản", "Bảng mã nguồn", "Bảng mã đích", "Định dạng chữ"] {
                    assert!(texts.iter().any(|text| text == heading), "{heading} is missing from {texts:?}");
                }
            })],
            Action::OpenConverter,
        );
        host_dialogs(
            vec![Box::new(move |dialog| {
                let texts = dialog_texts(dialog);
                let combo = mskey_linux::settings_model::hotkey_of(&rich_fixture(), HotkeyAction::SwitchLanguage);
                let chips = mskey_linux::settings_pages::key_chips(&mskey_linux::keyval::format_hotkey_linux(combo));
                assert!(chips.len() > 1);
                assert_eq!(texts[1..=chips.len()], chips[..], "{texts:?}");
                assert_eq!(labels(dialog), ["Huỷ"]);
            })],
            || mskey_linux::settings_dialogs::capture_hotkey(HotkeyAction::SwitchLanguage),
        );
        let file = shot.clone();
        host_dialogs(
            vec![Box::new(move |dialog| {
                let (width, height) = snapshot_dialog(dialog, &file).unwrap();
                assert_eq!(width, at(400));
                assert!(height < at(150), "a one-line message got a {height} high dialog");
                let close = dialog_button(dialog, "Đóng").unwrap();
                assert!(size_of(close).0 < at(120), "the close button fills the dialog");
            })],
            || notice("MS Key", "Tệp này không có mục gõ tắt nào."),
        );
        assert_eq!(fs::read(&path).unwrap(), stored, "looking at the dialogs stored something");
    }
    set_ui_scale(1.0);
}

fn a_high_contrast_theme_keeps_its_own_look(dir: &TempDir) {
    for theme in ["HighContrast", "HighContrastInverse"] {
        use_system_theme(theme);
        let win = open(&dir.config(), &rich_fixture(), (720, 640));
        assert!(is_high_contrast(), "{theme} was not recognised");
        for page in Page::ALL {
            show_page(page);
            let faults = layout_faults(win, (720, 640));
            assert!(faults.is_empty(), "{page:?} in {theme}:\n{}", faults.join("\n"));
        }
        close_window();
        pump();
    }
    use_system_theme("Adwaita");
    open(&dir.config(), &fixture_config(), (720, 640));
    assert!(!is_high_contrast());
}

#[test]
fn the_settings_window_works_on_a_gtk_display() {
    if !ensure_gtk_init() {
        eprintln!("skipped: no GTK display is available");
        return;
    }
    let dir = TempDir::new("gtk");
    controls_store_every_field(&dir);
    the_mode_key_theme_and_outside_changes_show_at_once(&dir);
    search_shows_live_controls(&dir);
    a_search_leaves_no_page_highlighted(&dir);
    key_chips_end_where_the_other_controls_end(&dir);
    a_failed_save_adds_a_retry_row(&dir);
    focus_goes_through_the_navigation_then_the_page(&dir);
    buttons_that_cannot_act_are_not_dead(&dir);
    two_hundred_page_switches_leave_nothing_behind(&dir);
    the_layout_fits_at_every_scale(&dir);
    pages_are_drawn_to_png_without_touching_the_fixture(&dir);
    a_wheel_over_a_drop_down_changes_nothing(&dir);
    drop_downs_keep_their_width_and_the_bar_its_height(&dir);
    a_switch_shows_keyboard_focus_around_itself(&dir);
    macros_show_their_state_and_keep_the_columns_straight(&dir);
    adding_a_macro_is_checked_in_the_open_prompt(&dir);
    saving_a_profile_starts_from_the_profile_in_use(&dir);
    closing_with_unsaved_changes_asks_first(&dir);
    the_test_field_stays_on_one_line(&dir);
    dialogs_use_the_page_layout(&dir);
    a_high_contrast_theme_keeps_its_own_look(&dir);
    close_window();
    pump();
}
