use std::cell::RefCell;
use std::path::Path;
use std::ptr;

use mskey_core::{Config, Engine, MacroEntry};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, HBRUSH, HFONT, PAINTSTRUCT,
};
use windows_sys::Win32::UI::Controls::EM_SETSEL;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BN_CLICKED, DefWindowProcW, DestroyWindow, GetClientRect, GetDlgItem, IDOK, LB_ADDSTRING, LB_GETCURSEL, LB_RESETCONTENT,
    LBS_NOTIFY, SendMessageW, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT,
    WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DRAWITEM, WM_PAINT, WM_SETTINGCHANGE, WS_BORDER,
    WS_TABSTOP, WS_VSCROLL,
};

use crate::dialog_helpers::{
    clicked_id, create_modal_window, current_palette, handle_ctl_color, handle_draw_combo_or_btn, make_child,
    make_edit, make_owner_button, read_window_text, register_tool_class, run_modal_loop,
    run_modal_loop_with_focus, scale_px, set_cue_banner, window_dpi, write_window_text,
};
use crate::platform::to_wide;
use crate::platform_extra::{browse_file_dialog, make_win_filter};
use crate::state::with_state;
use crate::theme::{create_ui_font, fill_solid};
use crate::trace_win::warn;
use crate::ui_actions::{edit_config, read_text_file, warn_about_file};
use crate::ui_extras::{redraw_with_palette, swap_dialog_brushes};

const ID_MAC_LIST: usize = 6301;
const ID_MAC_KEY: usize = 6302;
const ID_MAC_VAL: usize = 6303;
const ID_MAC_ADD: usize = 6304;
const ID_MAC_DEL: usize = 6305;
const ID_MAC_CLOSE: usize = 6306;
const ID_MAC_TOGGLE: usize = 6307;
const ID_MAC_IMPORT: usize = 6308;
const ID_MAC_EXPORT: usize = 6309;
const ID_MAC_SEARCH: usize = 6310;
const LBN_SELCHANGE_CODE: usize = 1;
const EN_CHANGE_CODE: usize = 0x0300;
const SHORTCUT_HINT: &str = "vd: brb, sig, dc1";

#[derive(Clone, Copy)]
struct MacroDlg {
    font: HFONT,
    bg_br: HBRUSH,
    in_br: HBRUSH,
    list: HWND,
    key_edit: HWND,
    val_edit: HWND,
    search_edit: HWND,
}

thread_local! {
    static MACRO_STATE: RefCell<Option<MacroDlg>> = const { RefCell::new(None) };
    static MACRO_FILTER_IDX: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    static PROF_STATE: RefCell<Option<ProfileDlg>> = const { RefCell::new(None) };
    static PROF_RESULT: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub fn show_macro_dialog(parent: HWND) {
    register_tool_class("MSKeyMacroDlg", macro_wnd_proc);
    let modal = create_modal_window(parent, "MSKeyMacroDlg", "Bảng gõ tắt (MS Key)", 500, 434);
    run_modal_loop(parent, modal);
}

fn reload_macro_list(list: HWND, search_edit: HWND) {
    let needle = read_window_text(search_edit).trim().to_lowercase();
    let rows: Vec<(usize, String)> = with_state(|st| {
        st.engine
            .config()
            .macros
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                needle.is_empty()
                    || m.shortcut.to_lowercase().contains(&needle)
                    || m.expansion.to_lowercase().contains(&needle)
            })
            .map(|(idx, m)| {
                let tag = if m.enabled { "" } else { "[Tắt] " };
                let preview = expansion_to_field(&m.expansion);
                (idx, format!("{tag}{}  ->  {preview}", m.shortcut))
            })
            .collect()
    });
    unsafe {
        SendMessageW(list, LB_RESETCONTENT, 0, 0);
        for (_, line) in &rows {
            let w = to_wide(line);
            SendMessageW(list, LB_ADDSTRING, 0, w.as_ptr() as LPARAM);
        }
    }
    MACRO_FILTER_IDX.with(|f| *f.borrow_mut() = rows.into_iter().map(|(idx, _)| idx).collect());
}

fn macro_real_index(list: HWND) -> Option<usize> {
    let sel = unsafe { SendMessageW(list, LB_GETCURSEL, 0, 0) };
    if sel < 0 {
        return None;
    }
    MACRO_FILTER_IDX.with(|f| f.borrow().get(sel as usize).copied())
}

fn handle_macro_command(hwnd: HWND, id: usize, code: usize, st: MacroDlg) {
    match id {
        ID_MAC_SEARCH if code == EN_CHANGE_CODE => {
            reload_macro_list(st.list, st.search_edit);
        }
        ID_MAC_LIST if code == LBN_SELCHANGE_CODE => {
            let entry = macro_real_index(st.list).and_then(|real_idx| {
                with_state(|app| {
                    app.engine
                        .config()
                        .macros
                        .get(real_idx)
                        .map(|m| (m.shortcut.clone(), m.expansion.clone()))
                })
            });
            if let Some((shortcut, expansion)) = entry {
                write_window_text(st.key_edit, &shortcut);
                write_window_text(st.val_edit, &expansion_to_field(&expansion));
            }
        }
        _ if code != BN_CLICKED as usize => {}
        ID_MAC_ADD => add_typed_macro(hwnd, st),
        id if id == IDOK as usize => {
            if [st.key_edit, st.val_edit].contains(&unsafe { GetFocus() }) {
                add_typed_macro(hwnd, st);
            }
        }
        ID_MAC_TOGGLE => {
            edit_selected_macro(st, |macros, idx| macros[idx].enabled = !macros[idx].enabled);
        }
        ID_MAC_DEL => {
            edit_selected_macro(st, |macros, idx| {
                macros.remove(idx);
            });
        }
        ID_MAC_IMPORT => import_macros_txt(hwnd, st),
        ID_MAC_EXPORT => export_macros_txt(hwnd),
        ID_MAC_CLOSE => unsafe { DestroyWindow(hwnd); },
        _ => {}
    }
}

fn expansion_to_field(expansion: &str) -> String {
    expansion
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
}

fn expansion_from_field(text: &str) -> String {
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

fn find_macro<'a>(macros: &'a mut [MacroEntry], shortcut: &str) -> Option<&'a mut MacroEntry> {
    MacroEntry::find_typed(macros, shortcut, |_| true).map(|idx| &mut macros[idx])
}

fn word_break_in(shortcut: &str) -> Option<char> {
    shortcut.chars().find(|ch| Engine::is_word_delimiter(*ch))
}

fn store_macro(macros: &mut Vec<MacroEntry>, shortcut: &str, expansion: String) -> Result<(), char> {
    if let Some(existing) = find_macro(macros, shortcut) {
        existing.expansion = expansion;
        existing.enabled = true;
        return Ok(());
    }
    if let Some(ch) = word_break_in(shortcut) {
        return Err(ch);
    }
    macros.push(MacroEntry { shortcut: shortcut.to_string(), expansion, enabled: true });
    Ok(())
}

fn merge_imported_macros(macros: &mut Vec<MacroEntry>, imported: Vec<MacroEntry>) -> Vec<String> {
    let mut refused = Vec::new();
    for entry in imported {
        let key = MacroEntry::key(&entry.shortcut);
        if let Some(existing) = macros.iter_mut().find(|m| MacroEntry::key(&m.shortcut) == key) {
            existing.expansion = entry.expansion;
            existing.enabled &= entry.enabled;
        } else if word_break_in(&entry.shortcut).is_some() {
            refused.push(entry.shortcut);
        } else {
            macros.push(entry);
        }
    }
    refused
}

fn add_typed_macro(hwnd: HWND, st: MacroDlg) {
    let shortcut = read_window_text(st.key_edit).trim().to_string();
    if shortcut.is_empty() {
        return;
    }
    let expansion = expansion_from_field(&read_window_text(st.val_edit));
    let mut refused = None;
    edit_config(|cfg| {
        refused = store_macro(&mut cfg.macros, &shortcut, expansion).err();
        refused.is_none()
    });
    match refused {
        None => reload_macro_list(st.list, st.search_edit),
        Some(ch) => {
            let shown = if ch.is_whitespace() { "khoảng trắng".to_string() } else { format!("“{ch}”") };
            warn(
                hwnd,
                &format!(
                    "Từ viết tắt không được chứa {shown}, vì ký tự này kết thúc từ đang gõ nên mục gõ tắt sẽ không bao giờ chạy. Hãy chỉ dùng chữ và số, ví dụ brb hoặc dc1."
                ),
            );
            unsafe { SetFocus(st.key_edit) };
        }
    }
}

fn edit_selected_macro(st: MacroDlg, change: impl FnOnce(&mut Vec<MacroEntry>, usize)) {
    let Some(real_idx) = macro_real_index(st.list) else {
        return;
    };
    edit_config(|cfg| {
        let known = real_idx < cfg.macros.len();
        if known {
            change(&mut cfg.macros, real_idx);
        }
        known
    });
    reload_macro_list(st.list, st.search_edit);
}

fn macro_file_filter() -> Vec<u16> {
    make_win_filter(&[("Macro Text (*.txt)", "*.txt"), ("All Files (*.*)", "*.*")])
}

fn read_macro_file(path: &Path) -> Result<Vec<MacroEntry>, String> {
    let entries = Config::parse_macro_text(&read_text_file(path)?);
    if entries.is_empty() {
        return Err("Tệp này không có mục gõ tắt nào.".to_string());
    }
    Ok(entries)
}

fn refused_list(refused: &[String]) -> String {
    const SHOWN: usize = 10;
    let mut names = refused.iter().take(SHOWN).cloned().collect::<Vec<_>>().join("\n");
    if refused.len() > SHOWN {
        names.push_str(&format!("\n… và {} mục khác", refused.len() - SHOWN));
    }
    names
}

fn import_macros_txt(hwnd: HWND, st: MacroDlg) {
    let Some(path) = browse_file_dialog(hwnd, false, &macro_file_filter(), "txt") else {
        return;
    };
    let imported = match read_macro_file(&path) {
        Ok(entries) => entries,
        Err(reason) => {
            warn_about_file(hwnd, "Không nhập được bảng gõ tắt.", &path, &reason);
            return;
        }
    };
    let mut refused = Vec::new();
    edit_config(|cfg| {
        refused = merge_imported_macros(&mut cfg.macros, imported);
        true
    });
    reload_macro_list(st.list, st.search_edit);
    if !refused.is_empty() {
        warn(
            hwnd,
            &format!(
                "Đã bỏ qua {} mục có khoảng trắng hoặc dấu câu trong từ viết tắt, vì các mục này không bao giờ chạy:\n\n{}",
                refused.len(),
                refused_list(&refused)
            ),
        );
    }
}

fn export_macros_txt(hwnd: HWND) {
    let Some(path) = browse_file_dialog(hwnd, true, &macro_file_filter(), "txt") else {
        return;
    };
    let txt = with_state(|app| app.engine.config().format_macro_text());
    if let Err(err) = std::fs::write(&path, txt) {
        warn_about_file(hwnd, "Không xuất được bảng gõ tắt.", &path, &err.to_string());
    }
}

unsafe extern "system" fn macro_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let pal = current_palette();
    match msg {
        WM_CREATE => {
            let dpi = window_dpi(hwnd);
            let font = create_ui_font(scale_px(14, dpi), false);
            let bg_br = unsafe { CreateSolidBrush(pal.card_bg) };
            let in_br = unsafe { CreateSolidBrush(pal.input_bg) };
            make_child(hwnd, "STATIC", "Từ viết tắt", 0, 16, 14, 140, 22, 0, font, dpi);
            let key_edit = make_edit(hwnd, "", 16, 38, 140, 28, ID_MAC_KEY, false, font, dpi);
            set_cue_banner(key_edit, SHORTCUT_HINT);
            make_child(hwnd, "STATIC", "Nội dung (\\n là xuống dòng, \\\\ là dấu \\)", 0, 168, 14, 316, 22, 0, font, dpi);
            let val_edit = make_edit(hwnd, "", 168, 38, 316, 28, ID_MAC_VAL, false, font, dpi);
            set_cue_banner(val_edit, "vd: Nội dung {clipboard} {cursor}");
            make_owner_button(hwnd, "Thêm / Sửa", 16, 74, 110, 30, ID_MAC_ADD, font, dpi);
            make_owner_button(hwnd, "Bật / Tắt", 134, 74, 88, 30, ID_MAC_TOGGLE, font, dpi);
            make_owner_button(hwnd, "Xóa mục", 230, 74, 90, 30, ID_MAC_DEL, font, dpi);
            make_owner_button(hwnd, "Đóng", 404, 74, 80, 30, ID_MAC_CLOSE, font, dpi);
            make_owner_button(hwnd, "Nhập .txt...", 16, 112, 108, 28, ID_MAC_IMPORT, font, dpi);
            make_owner_button(hwnd, "Xuất .txt...", 132, 112, 108, 28, ID_MAC_EXPORT, font, dpi);
            let search_edit = make_edit(hwnd, "", 248, 112, 236, 28, ID_MAC_SEARCH, false, font, dpi);
            set_cue_banner(search_edit, "Tìm phím tắt hoặc nội dung...");
            make_child(
                hwnd,
                "STATIC",
                "Biến: {date} {time} {datetime} {clipboard} {cursor} ($|)",
                0,
                16,
                144,
                468,
                20,
                0,
                font,
                dpi,
            );
            let list = make_child(
                hwnd,
                "LISTBOX",
                "",
                (LBS_NOTIFY as u32) | WS_BORDER | WS_VSCROLL | WS_TABSTOP,
                16,
                168,
                468,
                250,
                ID_MAC_LIST,
                font,
                dpi,
            );
            reload_macro_list(list, search_edit);
            MACRO_STATE.with(|c| {
                *c.borrow_mut() = Some(MacroDlg {
                    font,
                    bg_br,
                    in_br,
                    list,
                    key_edit,
                    val_edit,
                    search_edit,
                });
            });
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rc: RECT = unsafe { std::mem::zeroed() };
            unsafe { GetClientRect(hwnd, &mut rc) };
            fill_solid(hdc, &rc, pal.card_bg);
            unsafe { EndPaint(hwnd, &ps) };
            0
        }
        WM_DRAWITEM => {
            let font = MACRO_STATE.with(|c| c.borrow().map(|s| s.font).unwrap_or(ptr::null_mut()));
            handle_draw_combo_or_btn(lparam, &[ID_MAC_ADD as u32], pal, font).unwrap_or(0)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let (b1, b2) = MACRO_STATE.with(|c| {
                c.borrow().map(|s| (s.bg_br, s.in_br)).unwrap_or((ptr::null_mut(), ptr::null_mut()))
            });
            handle_ctl_color(msg, wparam as _, pal, b1, b2)
        }
        WM_COMMAND => {
            let id = wparam & 0xFFFF;
            let code = (wparam >> 16) & 0xFFFF;
            if let Some(st) = MACRO_STATE.with(|c| *c.borrow()) {
                handle_macro_command(hwnd, id, code, st);
            }
            0
        }
        WM_SETTINGCHANGE => {
            let open = MACRO_STATE.with(|c| {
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
            if let Some(st) = MACRO_STATE.with(|c| c.borrow_mut().take()) {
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

const ID_PROF_EDIT: usize = 6501;
const ID_PROF_OK: usize = 6502;
const ID_PROF_CANCEL: usize = 6503;

#[derive(Clone, Copy)]
struct ProfileDlg {
    font: HFONT,
    bg_br: HBRUSH,
    in_br: HBRUSH,
    edit: HWND,
}

thread_local! {
    static PROF_INIT_TEXT: RefCell<String> = const { RefCell::new(String::new()) };
}

pub fn prompt_profile_name_dialog(parent: HWND, current: &str) -> Option<String> {
    PROF_RESULT.with(|r| *r.borrow_mut() = None);
    PROF_INIT_TEXT.with(|t| *t.borrow_mut() = current.to_string());
    register_tool_class("MSKeyProfileDlg", profile_wnd_proc);
    let modal = create_modal_window(parent, "MSKeyProfileDlg", "Lưu hồ sơ cấu hình", 360, 128);
    if !modal.is_null() {
        let edit = unsafe { GetDlgItem(modal, ID_PROF_EDIT as i32) };
        unsafe { SendMessageW(edit, EM_SETSEL, 0, -1) };
        run_modal_loop_with_focus(parent, modal, edit);
    }
    PROF_RESULT.with(|r| r.borrow_mut().take())
}

unsafe extern "system" fn profile_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let pal = current_palette();
    match msg {
        WM_CREATE => {
            let dpi = window_dpi(hwnd);
            let font = create_ui_font(scale_px(14, dpi), false);
            let bg_br = unsafe { CreateSolidBrush(pal.card_bg) };
            let in_br = unsafe { CreateSolidBrush(pal.input_bg) };
            let init = PROF_INIT_TEXT.with(|t| t.borrow().clone());
            make_child(hwnd, "STATIC", "Tên hồ sơ:", 0, 16, 14, 328, 22, 0, font, dpi);
            let edit = make_edit(hwnd, &init, 16, 38, 328, 28, ID_PROF_EDIT, false, font, dpi);
            set_cue_banner(edit, "vd: Lập trình, Soạn thảo...");
            make_owner_button(hwnd, "Lưu", 168, 78, 84, 30, ID_PROF_OK, font, dpi);
            make_owner_button(hwnd, "Hủy", 260, 78, 84, 30, ID_PROF_CANCEL, font, dpi);
            PROF_STATE.with(|c| {
                *c.borrow_mut() = Some(ProfileDlg {
                    font,
                    bg_br,
                    in_br,
                    edit,
                });
            });
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rc: RECT = unsafe { std::mem::zeroed() };
            unsafe { GetClientRect(hwnd, &mut rc) };
            fill_solid(hdc, &rc, pal.card_bg);
            unsafe { EndPaint(hwnd, &ps) };
            0
        }
        WM_DRAWITEM => {
            let font = PROF_STATE.with(|c| c.borrow().map(|s| s.font).unwrap_or(ptr::null_mut()));
            handle_draw_combo_or_btn(lparam, &[ID_PROF_OK as u32], pal, font).unwrap_or(0)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let (b1, b2) = PROF_STATE.with(|c| {
                c.borrow()
                    .map(|s| (s.bg_br, s.in_br))
                    .unwrap_or((ptr::null_mut(), ptr::null_mut()))
            });
            handle_ctl_color(msg, wparam as _, pal, b1, b2)
        }
        WM_COMMAND => {
            let id = clicked_id(wparam);
            if id == Some(ID_PROF_OK) || id == Some(IDOK as usize) {
                if let Some(st) = PROF_STATE.with(|c| *c.borrow()) {
                    let name = read_window_text(st.edit).trim().to_string();
                    if !name.is_empty() {
                        PROF_RESULT.with(|r| *r.borrow_mut() = Some(name));
                    }
                }
                unsafe { DestroyWindow(hwnd) };
            } else if id == Some(ID_PROF_CANCEL) {
                unsafe { DestroyWindow(hwnd) };
            }
            0
        }
        WM_SETTINGCHANGE => {
            let open = PROF_STATE.with(|c| {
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
            if let Some(st) = PROF_STATE.with(|c| c.borrow_mut().take()) {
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

    fn entry(shortcut: &str, expansion: &str, enabled: bool) -> MacroEntry {
        MacroEntry { shortcut: shortcut.into(), expansion: expansion.into(), enabled }
    }

    #[test]
    fn the_macro_and_profile_dialogs_follow_a_theme_change() {
        assert_follows_theme("MSKeyTestThemeMacro", macro_wnd_proc);
        assert_follows_theme("MSKeyTestThemeProfile", profile_wnd_proc);
    }

    #[test]
    fn editing_a_macro_keeps_backslashes_and_line_breaks() {
        for expansion in ["C:\\new\\notes", "\\\\nas\\share", "một\nhai", "a\\\nb", "cuối\\", ""] {
            assert_eq!(expansion_from_field(&expansion_to_field(expansion)), expansion, "{expansion:?}");
        }
        assert_eq!(expansion_to_field("C:\\new"), "C:\\\\new");
        assert_eq!(expansion_to_field("a\r\nb"), "a\\nb");
        assert_eq!(expansion_from_field("dòng 1\\ndòng 2"), "dòng 1\ndòng 2");
        assert_eq!(expansion_from_field("C:\\Users\\reports\\"), "C:\\Users\\reports\\");
    }

    #[test]
    fn a_shortcut_that_can_never_expand_is_refused() {
        let mut macros = vec![entry("Đc", "cũ", false)];
        assert_eq!(store_macro(&mut macros, "@@", "x".into()), Err('@'));
        assert_eq!(store_macro(&mut macros, "a b", "x".into()), Err(' '));
        assert_eq!(macros.len(), 1);
        assert_eq!(store_macro(&mut macros, "đc", "địa chỉ".into()), Ok(()));
        assert_eq!(macros, [entry("Đc", "địa chỉ", true)]);
        assert_eq!(store_macro(&mut macros, "dc1", "x".into()), Ok(()));
        assert_eq!(macros.len(), 2);
    }

    #[test]
    fn the_suggested_shortcuts_are_all_usable() {
        for shortcut in SHORTCUT_HINT.trim_start_matches("vd: ").split(", ") {
            assert_eq!(word_break_in(shortcut), None, "{shortcut}");
        }
    }

    #[test]
    fn importing_does_not_switch_a_disabled_macro_back_on() {
        let mut macros = vec![entry("off", "cũ", false), entry("on", "cũ", true), entry("@@", "cũ", true)];
        let refused = merge_imported_macros(
            &mut macros,
            vec![
                entry("OFF", "mới", true),
                entry("on", "mới", false),
                entry("@@", "mới", true),
                entry("thêm", "mới", true),
                entry("a@b", "mới", true),
            ],
        );
        assert_eq!(refused, ["a@b"]);
        assert_eq!(
            macros,
            [
                entry("off", "mới", false),
                entry("on", "mới", false),
                entry("@@", "mới", true),
                entry("thêm", "mới", true),
            ]
        );
    }

    #[test]
    fn shortcuts_that_differ_in_vietnamese_case_stay_separate() {
        let pair = [entry("đn", "x", true), entry("Đn", "y", true)];
        let mut macros = Vec::new();
        assert!(merge_imported_macros(&mut macros, pair.to_vec()).is_empty());
        assert_eq!(macros, pair);
        assert_eq!(store_macro(&mut macros, "Đn", "z".into()), Ok(()));
        assert_eq!(macros, [entry("đn", "x", true), entry("Đn", "z", true)]);
    }

    #[test]
    fn a_long_list_of_refused_shortcuts_is_shortened() {
        let refused: Vec<String> = (0..12).map(|n| format!("@{n}")).collect();
        let shown = refused_list(&refused);
        assert_eq!(shown.lines().count(), 11);
        assert!(shown.ends_with("… và 2 mục khác"));
    }
}
