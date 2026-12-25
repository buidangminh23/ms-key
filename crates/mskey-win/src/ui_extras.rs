use std::cell::RefCell;
use std::path::Path;
use std::ptr;

use mskey_core::Config;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, HBRUSH, HFONT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, IDOK, LB_ADDSTRING, LB_GETCURSEL, LB_RESETCONTENT, SendMessageW, WM_CLOSE,
    WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DRAWITEM,
    WM_SETTINGCHANGE,
};

use crate::dialog_helpers::{
    create_modal_window, current_palette, handle_ctl_color, make_child, make_edit, make_main_button,
    make_owner_button, read_window_text, register_tool_class, repaint, run_modal_loop, scale_px, set_cue_banner, window_dpi,
    write_window_text,
};
use crate::dialog_kit::{self, ListRow};
use crate::platform::to_wide;
use crate::platform_extra::{browse_file_dialog, make_win_filter};
use crate::state::with_state;
use crate::theme::{ThemePalette, apply_combo_theme, apply_dwm_dark_titlebar, create_ui_font};
use crate::ui_actions::{edit_config, read_text_file, warn_about_file};

pub const DICT_SIZE: (i32, i32) = (520, 496);

thread_local! {
    static DICT_STATE: RefCell<Option<DictDlg>> = const { RefCell::new(None) };
    static DICT_ROWS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn swap_dialog_brushes(bg_br: &mut HBRUSH, in_br: &mut HBRUSH, pal: ThemePalette) {
    unsafe {
        DeleteObject(std::mem::replace(bg_br, CreateSolidBrush(pal.card_bg)));
        DeleteObject(std::mem::replace(in_br, CreateSolidBrush(pal.input_bg)));
    }
}

pub(crate) fn redraw_with_palette(hwnd: HWND, combos: &[HWND], pal: ThemePalette) {
    apply_dwm_dark_titlebar(hwnd, pal.dark);
    for combo in combos {
        apply_combo_theme(*combo, pal.dark);
    }
    repaint(hwnd);
}

const ID_DICT_EDIT: usize = 6701;
const ID_DICT_ADD: usize = 6702;
const ID_DICT_DEL: usize = 6703;
const ID_DICT_CLOSE: usize = 6704;
const ID_DICT_LIST: usize = 6705;
const ID_DICT_SEARCH: usize = 6706;
const ID_DICT_IMPORT: usize = 6707;
const ID_DICT_EXPORT: usize = 6708;
const ID_DICT_ADD_ESC: usize = 6709;
const DICT_EN_CHANGE_CODE: usize = 0x0300;

#[derive(Clone, Copy)]
struct DictDlg {
    font: HFONT,
    bg_br: HBRUSH,
    in_br: HBRUSH,
    edit: HWND,
    search_edit: HWND,
    list: HWND,
}

pub fn show_user_dict_dialog(parent: HWND) {
    register_tool_class("MSKeyUserDictDlg", dict_wnd_proc);
    let modal = create_modal_window(parent, "MSKeyUserDictDlg", "Từ điển cá nhân", DICT_SIZE.0, DICT_SIZE.1);
    run_modal_loop(parent, modal);
}

fn reload_dict_list(list: HWND, search_edit: HWND) {
    let needle = read_window_text(search_edit).trim().to_lowercase();
    let rows: Vec<String> = with_state(|st| {
        st.engine
            .config()
            .user_dict_words
            .iter()
            .filter(|word| needle.is_empty() || word.to_lowercase().contains(&needle))
            .cloned()
            .collect()
    });
    unsafe {
        SendMessageW(list, LB_RESETCONTENT, 0, 0);
        for word in &rows {
            let w = to_wide(word);
            SendMessageW(list, LB_ADDSTRING, 0, w.as_ptr() as LPARAM);
        }
    }
    DICT_ROWS.with(|f| *f.borrow_mut() = rows);
}

fn dict_row(at: usize) -> Option<ListRow> {
    DICT_ROWS.with(|rows| rows.borrow().get(at).map(|word| ListRow { text: word.clone(), ..ListRow::default() }))
}

fn remove_word(words: &mut Vec<String>, word: &str) -> bool {
    let found = words.iter().position(|known| known == word);
    if let Some(idx) = found {
        words.remove(idx);
    }
    found.is_some()
}

pub fn add_word_to_user_dict(word: &str) -> bool {
    let clean = word.trim();
    if clean.is_empty() {
        return false;
    }
    edit_config(|cfg| add_words(cfg, [clean.to_string()])).is_some()
}

fn add_words(cfg: &mut Config, words: impl IntoIterator<Item = String>) -> bool {
    let known = cfg.user_dict_words.len();
    for word in words {
        if !cfg.user_dict_words.iter().any(|existing| existing.eq_ignore_ascii_case(&word)) {
            cfg.user_dict_words.push(word);
        }
    }
    cfg.user_dict_words.sort_by_key(|word| word.to_lowercase());
    cfg.user_dict_words.len() != known
}

pub fn refresh_open_dict() {
    if let Some(st) = DICT_STATE.with(|c| *c.borrow()) {
        reload_dict_list(st.list, st.search_edit);
    }
}

fn dict_filter() -> Vec<u16> {
    make_win_filter(&[("Word List (*.txt)", "*.txt"), ("All Files (*.*)", "*.*")])
}

fn read_dict_words(path: &Path) -> Result<Vec<String>, String> {
    let words = Config::parse_user_dict_text(&read_text_file(path)?);
    if words.is_empty() {
        return Err("Tệp này không có từ nào.".to_string());
    }
    Ok(words)
}

fn import_dict_txt(hwnd: HWND, list: HWND, search_edit: HWND) {
    let Some(path) = browse_file_dialog(hwnd, false, &dict_filter(), "txt") else {
        return;
    };
    match read_dict_words(&path) {
        Ok(words) => {
            edit_config(|cfg| add_words(cfg, words));
            reload_dict_list(list, search_edit);
        }
        Err(reason) => warn_about_file(hwnd, "Không nhập được từ điển.", &path, &reason),
    }
}

fn export_dict_txt(hwnd: HWND) {
    let Some(path) = browse_file_dialog(hwnd, true, &dict_filter(), "txt") else {
        return;
    };
    let txt = with_state(|app| app.engine.config().format_user_dict_text());
    if let Err(err) = std::fs::write(&path, txt) {
        warn_about_file(hwnd, "Không xuất được từ điển.", &path, &err.to_string());
    }
}

fn dict_command(id: usize, in_word_field: bool) -> usize {
    if id == IDOK as usize && in_word_field { ID_DICT_ADD } else { id }
}

fn handle_dict_cmd(hwnd: HWND, id: usize, code: usize, st: DictDlg) {
    match dict_command(id, unsafe { GetFocus() } == st.edit) {
        ID_DICT_SEARCH if code == DICT_EN_CHANGE_CODE => {
            reload_dict_list(st.list, st.search_edit);
        }
        ID_DICT_ADD => {
            let word = read_window_text(st.edit);
            if add_word_to_user_dict(&word) {
                write_window_text(st.edit, "");
                reload_dict_list(st.list, st.search_edit);
            }
        }
        ID_DICT_ADD_ESC => {
            if let Some(word) = with_state(|app| app.engine.last_word_for_dict()) {
                let _ = add_word_to_user_dict(&word);
                write_window_text(st.edit, &word);
                reload_dict_list(st.list, st.search_edit);
            }
        }
        ID_DICT_DEL => {
            let sel = unsafe { SendMessageW(st.list, LB_GETCURSEL, 0, 0) };
            let word = usize::try_from(sel)
                .ok()
                .and_then(|row| DICT_ROWS.with(|f| f.borrow().get(row).cloned()));
            if let Some(word) = word {
                edit_config(|cfg| remove_word(&mut cfg.user_dict_words, &word));
                reload_dict_list(st.list, st.search_edit);
            }
        }
        ID_DICT_IMPORT => import_dict_txt(hwnd, st.list, st.search_edit),
        ID_DICT_EXPORT => export_dict_txt(hwnd),
        ID_DICT_CLOSE => unsafe { DestroyWindow(hwnd); },
        _ => {}
    }
}

pub unsafe extern "system" fn dict_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let pal = current_palette();
    if let Some(done) = dialog_kit::handle(hwnd, msg, wparam, lparam, pal) {
        return done;
    }
    match msg {
        WM_CREATE => {
            let dpi = window_dpi(hwnd);
            let font = create_ui_font(scale_px(14, dpi), false);
            let bg_br = unsafe { CreateSolidBrush(pal.card_bg) };
            let in_br = unsafe { CreateSolidBrush(pal.input_bg) };
            dialog_kit::open(hwnd, dpi, &[[16, 16, 488, 124], [16, 196, 488, 236]], &[]);
            make_child(hwnd, "STATIC", "Thêm từ không bị khôi phục khi gõ", 0, 32, 28, 456, 20, 0, font, dpi);
            let edit = make_edit(hwnd, "", 32, 52, 356, 32, ID_DICT_EDIT, false, font, dpi);
            set_cue_banner(edit, "Nhập từ cần giữ nguyên");
            make_main_button(hwnd, "Thêm từ", 396, 52, 92, 32, ID_DICT_ADD, font, dpi);
            make_owner_button(hwnd, "Thêm từ Esc gần nhất", 32, 92, 176, 32, ID_DICT_ADD_ESC, font, dpi);
            make_owner_button(hwnd, "Xoá mục chọn", 216, 92, 124, 32, ID_DICT_DEL, font, dpi);
            let search_edit = make_edit(hwnd, "", 16, 156, 252, 32, ID_DICT_SEARCH, false, font, dpi);
            set_cue_banner(search_edit, "Tìm từ trong từ điển");
            make_owner_button(hwnd, "Nhập .txt...", 276, 156, 110, 32, ID_DICT_IMPORT, font, dpi);
            make_owner_button(hwnd, "Xuất .txt...", 394, 156, 110, 32, ID_DICT_EXPORT, font, dpi);
            let list = dialog_kit::make_list(hwnd, 18, 204, 472, 220, ID_DICT_LIST, font, dpi);
            make_owner_button(hwnd, "Đóng", 420, 448, 84, 32, ID_DICT_CLOSE, font, dpi);
            reload_dict_list(list, search_edit);
            DICT_STATE.with(|c| {
                *c.borrow_mut() = Some(DictDlg {
                    font,
                    bg_br,
                    in_br,
                    edit,
                    search_edit,
                    list,
                });
            });
            0
        }
        WM_DRAWITEM => dialog_kit::handle_draw_item(hwnd, lparam, pal, dict_row).unwrap_or(0),
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let (b1, b2) = DICT_STATE.with(|c| {
                c.borrow().map(|s| (s.bg_br, s.in_br)).unwrap_or((ptr::null_mut(), ptr::null_mut()))
            });
            handle_ctl_color(msg, wparam as _, pal, b1, b2)
        }
        WM_COMMAND => {
            let id = wparam & 0xFFFF;
            let code = (wparam >> 16) & 0xFFFF;
            if let Some(st) = DICT_STATE.with(|c| *c.borrow()) {
                handle_dict_cmd(hwnd, id, code, st);
            }
            0
        }
        WM_SETTINGCHANGE => {
            let open = DICT_STATE.with(|c| {
                c.borrow_mut().as_mut().map(|st| swap_dialog_brushes(&mut st.bg_br, &mut st.in_br, pal))
            });
            if open.is_some() {
                redraw_with_palette(hwnd, &[], pal);
            }
            0
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            dialog_kit::close(hwnd);
            if let Some(st) = DICT_STATE.with(|c| c.borrow_mut().take()) {
                unsafe {
                    DeleteObject(st.font);
                    DeleteObject(st.bg_br);
                    DeleteObject(st.in_br);
                }
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog_helpers::tests::assert_follows_theme;

    #[test]
    fn enter_adds_the_word_only_from_the_word_field() {
        assert_eq!(dict_command(IDOK as usize, true), ID_DICT_ADD);
        assert_eq!(dict_command(IDOK as usize, false), IDOK as usize);
        assert_eq!(dict_command(ID_DICT_DEL, true), ID_DICT_DEL);
    }

    #[test]
    fn the_dictionary_follows_a_theme_change() {
        assert_follows_theme("MSKeyTestThemeDict", dict_wnd_proc);
    }

    #[test]
    fn open_dialogs_show_settings_changed_by_another_program() {
        use crate::dialog_helpers::tests::on_hidden_desktop;
        use crate::theme::palette_for;
        use mskey_core::ThemeMode;
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, SetForegroundWindow, ShowWindow, SW_SHOW, WS_CAPTION};

        on_hidden_desktop("MSKeyTestReloadedDialogs", || {
            let light = Config { theme: ThemeMode::Light, show_caret_osd: false, ..Config::default() };
            let _state = crate::state::lock_test_state(light.clone());
            let owner = unsafe {
                CreateWindowExW(
                    0, to_wide("STATIC").as_ptr(), ptr::null(), WS_CAPTION, 0, 0, 10, 10, ptr::null_mut(),
                    ptr::null_mut(), ptr::null_mut(), ptr::null(),
                )
            };
            register_tool_class("MSKeyTestReloadedDict", dict_wnd_proc);
            let dialog = create_modal_window(owner, "MSKeyTestReloadedDict", "", 100, 100);
            assert!(!owner.is_null() && !dialog.is_null());
            unsafe {
                ShowWindow(owner, SW_SHOW);
                ShowWindow(dialog, SW_SHOW);
                SetForegroundWindow(dialog);
            }
            let brush = || DICT_STATE.with(|c| c.borrow().unwrap().bg_br);
            let before = brush();
            let words = vec!["kubectl".to_string()];
            with_state(|st| st.engine.update_config(Config { theme: ThemeMode::Dark, user_dict_words: words, ..light }));
            crate::ui_actions::show_reloaded_config(owner);
            assert_eq!(DICT_ROWS.with(|c| c.borrow().clone()), ["kubectl"]);
            assert_ne!(palette_for(ThemeMode::Light).card_bg, palette_for(ThemeMode::Dark).card_bg);
            assert_ne!(brush(), before);
            unsafe {
                DestroyWindow(dialog);
                DestroyWindow(owner);
            }
        });
    }

    #[test]
    fn deleting_a_word_never_removes_a_neighbour() {
        let mut words = vec!["cli".to_string(), "kubectl".into(), "zalo".into()];
        assert!(remove_word(&mut words, "kubectl"));
        assert_eq!(words, ["cli", "zalo"]);
        assert!(!remove_word(&mut words, "kubectl"));
        assert_eq!(words, ["cli", "zalo"]);
    }

    #[test]
    fn a_word_list_that_cannot_be_used_says_why() {
        let path = std::env::temp_dir().join(format!("mskey-dict-{}.txt", std::process::id()));
        assert!(read_dict_words(&path).is_err());
        std::fs::write(&path, "# ghi chú\n\n").unwrap();
        assert!(read_dict_words(&path).is_err());
        std::fs::write(&path, "kubectl\nzalo\n").unwrap();
        assert_eq!(read_dict_words(&path).unwrap(), ["kubectl", "zalo"]);
        std::fs::remove_file(&path).unwrap();
    }
}
