use std::cell::RefCell;
use std::ptr;

use mskey_core::MacroEntry;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, HBRUSH, HFONT, PAINTSTRUCT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetClientRect, LB_ADDSTRING, LB_GETCURSEL, LB_RESETCONTENT,
    LBS_NOTIFY, SendMessageW, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT,
    WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DRAWITEM, WM_PAINT, WS_BORDER,
    WS_TABSTOP, WS_VSCROLL,
};

use crate::dialog_helpers::{
    create_modal_window, current_palette, handle_ctl_color, handle_draw_combo_or_btn, make_child,
    make_edit, make_owner_button, read_window_text, register_tool_class, run_modal_loop, scale_px,
    set_cue_banner, window_dpi, write_window_text,
};
use crate::platform::{save_config, to_wide};
use crate::state::with_state;
use crate::theme::{create_ui_font, fill_solid};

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
                let preview = m.expansion.replace('\r', "").replace('\n', "\\n");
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
                let shown = expansion.replace('\r', "").replace('\n', "\\n");
                write_window_text(st.val_edit, &shown);
            }
        }
        ID_MAC_ADD => {
            let k = read_window_text(st.key_edit).trim().to_string();
            let v = read_window_text(st.val_edit).replace("\\n", "\n");
            if !k.is_empty() {
                with_state(|app| {
                    let mut cfg = app.engine.config().clone();
                    if let Some(ex) = cfg.macros.iter_mut().find(|m| m.shortcut.eq_ignore_ascii_case(&k)) {
                        ex.expansion = v;
                        ex.enabled = true;
                    } else {
                        cfg.macros.push(MacroEntry { shortcut: k, expansion: v, enabled: true });
                    }
                    save_config(&cfg);
                    app.engine.update_config(cfg);
                });
                reload_macro_list(st.list, st.search_edit);
            }
        }
        ID_MAC_TOGGLE => {
            if let Some(real_idx) = macro_real_index(st.list) {
                with_state(|app| {
                    let mut cfg = app.engine.config().clone();
                    if let Some(entry) = cfg.macros.get_mut(real_idx) {
                        entry.enabled = !entry.enabled;
                        save_config(&cfg);
                        app.engine.update_config(cfg);
                    }
                });
                reload_macro_list(st.list, st.search_edit);
            }
        }
        ID_MAC_DEL => {
            if let Some(real_idx) = macro_real_index(st.list) {
                with_state(|app| {
                    let mut cfg = app.engine.config().clone();
                    if real_idx < cfg.macros.len() {
                        cfg.macros.remove(real_idx);
                        save_config(&cfg);
                        app.engine.update_config(cfg);
                    }
                });
                reload_macro_list(st.list, st.search_edit);
            }
        }
        ID_MAC_IMPORT => import_macros_txt(hwnd, st.list, st.search_edit),
        ID_MAC_EXPORT => export_macros_txt(hwnd),
        ID_MAC_CLOSE => unsafe { DestroyWindow(hwnd); },
        _ => {}
    }
}

fn import_macros_txt(hwnd: HWND, list: HWND, search_edit: HWND) {
    let filter = crate::platform_extra::make_win_filter(&[
        ("Macro Text (*.txt)", "*.txt"),
        ("All Files (*.*)", "*.*"),
    ]);
    let Some(path) = crate::platform_extra::browse_file_dialog(hwnd, false, &filter, "txt") else {
        return;
    };
    let Ok(raw) = std::fs::read_to_string(path) else {
        return;
    };
    let imported = mskey_core::Config::parse_macro_text(&raw);
    if imported.is_empty() {
        return;
    }
    with_state(|app| {
        let mut cfg = app.engine.config().clone();
        for item in imported {
            if let Some(ex) = cfg.macros.iter_mut().find(|m| m.shortcut.eq_ignore_ascii_case(&item.shortcut)) {
                ex.expansion = item.expansion;
                ex.enabled = item.enabled;
            } else {
                cfg.macros.push(item);
            }
        }
        save_config(&cfg);
        app.engine.update_config(cfg);
    });
    reload_macro_list(list, search_edit);
}

fn export_macros_txt(hwnd: HWND) {
    let filter = crate::platform_extra::make_win_filter(&[
        ("Macro Text (*.txt)", "*.txt"),
        ("All Files (*.*)", "*.*"),
    ]);
    let Some(path) = crate::platform_extra::browse_file_dialog(hwnd, true, &filter, "txt") else {
        return;
    };
    let txt = with_state(|app| app.engine.config().format_macro_text());
    let _ = std::fs::write(path, txt);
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
            set_cue_banner(key_edit, "vd: brb, sig, @@");
            make_child(hwnd, "STATIC", "Nội dung (dùng \\n xuống dòng)", 0, 168, 14, 316, 22, 0, font, dpi);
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
    initial_name: usize,
}

thread_local! {
    static PROF_INIT_TEXT: RefCell<String> = const { RefCell::new(String::new()) };
}

pub fn prompt_profile_name_dialog(parent: HWND, current: &str) -> Option<String> {
    PROF_RESULT.with(|r| *r.borrow_mut() = None);
    PROF_INIT_TEXT.with(|t| *t.borrow_mut() = current.to_string());
    register_tool_class("MSKeyProfileDlg", profile_wnd_proc);
    let modal = create_modal_window(parent, "MSKeyProfileDlg", "Lưu hồ sơ cấu hình", 360, 128);
    run_modal_loop(parent, modal);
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
                    initial_name: init.len(),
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
            let id = wparam & 0xFFFF;
            if id == ID_PROF_OK {
                if let Some(st) = PROF_STATE.with(|c| *c.borrow()) {
                    let _ = st.initial_name;
                    let name = read_window_text(st.edit).trim().to_string();
                    if !name.is_empty() {
                        PROF_RESULT.with(|r| *r.borrow_mut() = Some(name));
                    }
                }
                unsafe { DestroyWindow(hwnd) };
            } else if id == ID_PROF_CANCEL {
                unsafe { DestroyWindow(hwnd) };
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
