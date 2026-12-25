use std::cell::RefCell;
use std::ptr;

use mskey_core::CustomKeyMap;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, HBRUSH, HFONT, PAINTSTRUCT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetClientRect, IDOK, WM_CLOSE, WM_COMMAND, WM_CREATE,
    WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DRAWITEM, WM_PAINT,
    WM_SETTINGCHANGE,
};

use crate::dialog_helpers::{
    clicked_id, create_modal_window, current_palette, handle_ctl_color, handle_draw_combo_or_btn, make_child,
    make_edit, make_owner_button, read_window_text, register_tool_class, run_modal_loop, scale_px,
    window_dpi, write_window_text,
};
use crate::state::with_state;
use crate::theme::{create_ui_font, fill_solid};
use crate::ui_actions::edit_config;
use crate::ui_extras::{redraw_with_palette, swap_dialog_brushes};

const ID_CUST_SAVE: usize = 6501;
const ID_CUST_RESET: usize = 6502;
const ID_CUST_CLOSE: usize = 6503;

const CUSTOM_HEIGHT: i32 = 360;
const CUSTOM_BUTTONS_Y: i32 = 312;
const CUSTOM_FIELD_COUNT: usize = 16;
const CUSTOM_ROWS: usize = 8;

fn field_origin(idx: usize) -> (i32, i32) {
    (16 + (idx / CUSTOM_ROWS) as i32 * 196, 16 + (idx % CUSTOM_ROWS) as i32 * 36)
}

fn keymap_fields(map: &mut CustomKeyMap) -> [(&'static str, &mut char); CUSTOM_FIELD_COUNT] {
    [
        ("Dấu sắc", &mut map.acute),
        ("Dấu huyền", &mut map.grave),
        ("Dấu hỏi", &mut map.hook),
        ("Dấu ngã", &mut map.tilde),
        ("Dấu nặng", &mut map.dot),
        ("Xóa dấu", &mut map.remove_tone),
        ("Chữ â", &mut map.circumflex_a),
        ("Chữ ê", &mut map.circumflex_e),
        ("Chữ ô", &mut map.circumflex_o),
        ("Chữ ơ", &mut map.horn_o),
        ("Chữ ư", &mut map.horn_u),
        ("Chữ ă", &mut map.breve_a),
        ("Chữ đ", &mut map.d_stroke),
        ("Gõ nhanh ư", &mut map.quick_u_horn),
        ("Móc ơ nhanh", &mut map.quick_o_horn_key),
        ("Móc ư nhanh", &mut map.quick_u_horn_key),
    ]
}

fn keymap_from_fields(typed: &[String]) -> CustomKeyMap {
    let mut map = CustomKeyMap::default();
    for ((_, key), text) in keymap_fields(&mut map).into_iter().zip(typed) {
        if let Some(ch) = text.trim().chars().next() {
            *key = ch;
        }
    }
    map
}

#[derive(Clone)]
struct CustomDlg {
    font: HFONT,
    bg_br: HBRUSH,
    in_br: HBRUSH,
    edits: Vec<HWND>,
}

thread_local! {
    static CUSTOM_STATE: RefCell<Option<CustomDlg>> = const { RefCell::new(None) };
}

pub fn show_custom_keymap_dialog(parent: HWND) {
    register_tool_class("MSKeyCustomDlg", custom_wnd_proc);
    let modal = create_modal_window(parent, "MSKeyCustomDlg", "Tự định nghĩa kiểu gõ", 408, CUSTOM_HEIGHT);
    run_modal_loop(parent, modal);
}

unsafe extern "system" fn custom_wnd_proc(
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
            let mut k = with_state(|st| st.engine.config().custom_keymap.clone());
            let mut edits = Vec::new();
            for (idx, (lbl, ch)) in keymap_fields(&mut k).into_iter().enumerate() {
                let (x, y) = field_origin(idx);
                make_child(hwnd, "STATIC", lbl, 0, x, y + 4, 112, 24, 0, font, dpi);
                let mut buf = [0u8; 4];
                let s = ch.encode_utf8(&mut buf);
                let ed = make_edit(hwnd, s, x + 116, y, 56, 28, 6510 + idx, false, font, dpi);
                edits.push(ed);
            }
            make_owner_button(hwnd, "Mặc định", 16, CUSTOM_BUTTONS_Y, 108, 32, ID_CUST_RESET, font, dpi);
            make_owner_button(hwnd, "Lưu", 204, CUSTOM_BUTTONS_Y, 92, 32, ID_CUST_SAVE, font, dpi);
            make_owner_button(hwnd, "Đóng", 308, CUSTOM_BUTTONS_Y, 84, 32, ID_CUST_CLOSE, font, dpi);
            CUSTOM_STATE.with(|c| {
                *c.borrow_mut() = Some(CustomDlg { font, bg_br, in_br, edits });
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
            let font =
                CUSTOM_STATE.with(|c| c.borrow().as_ref().map(|s| s.font).unwrap_or(ptr::null_mut()));
            if let Some(res) = handle_draw_combo_or_btn(lparam, &[ID_CUST_SAVE as u32], pal, font) {
                return res;
            }
            0
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let (b1, b2) = CUSTOM_STATE.with(|c| {
                c.borrow()
                    .as_ref()
                    .map(|s| (s.bg_br, s.in_br))
                    .unwrap_or((ptr::null_mut(), ptr::null_mut()))
            });
            handle_ctl_color(msg, wparam as _, pal, b1, b2)
        }
        WM_COMMAND => {
            let st = CUSTOM_STATE.with(|c| c.borrow().clone());
            if let (Some(id), Some(st)) = (clicked_id(wparam), st) {
                match id {
                    ID_CUST_RESET => {
                        for (ed, (_, ch)) in st.edits.iter().zip(keymap_fields(&mut CustomKeyMap::default())) {
                            write_window_text(*ed, &ch.to_string());
                        }
                    }
                    id if id == ID_CUST_SAVE || id == IDOK as usize => {
                        let typed: Vec<String> = st.edits.iter().map(|ed| read_window_text(*ed)).collect();
                        let keymap = keymap_from_fields(&typed);
                        edit_config(|cfg| {
                            cfg.custom_keymap = keymap;
                            true
                        });
                        unsafe {
                            DestroyWindow(hwnd);
                        }
                    }
                    ID_CUST_CLOSE => unsafe {
                        DestroyWindow(hwnd);
                    },
                    _ => {}
                }
            }
            0
        }
        WM_SETTINGCHANGE => {
            let open = CUSTOM_STATE.with(|c| {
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
            let taken = CUSTOM_STATE.with(|c| c.borrow_mut().take());
            if let Some(st) = taken {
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
    fn the_custom_keymap_dialog_follows_a_theme_change() {
        assert_follows_theme("MSKeyTestThemeCustom", custom_wnd_proc);
    }

    #[test]
    fn every_key_of_the_map_can_be_seen_and_edited() {
        let typed: Vec<String> = ('a'..).take(CUSTOM_FIELD_COUNT).map(|ch| format!(" {ch} ")).collect();
        let mut map = keymap_from_fields(&typed);
        assert_eq!(map.quick_u_horn, 'n');
        let shown: Vec<String> = keymap_fields(&mut map).into_iter().map(|(_, ch)| format!(" {ch} ")).collect();
        assert_eq!(shown, typed);
        let saved = serde_json::to_value(&map).unwrap();
        assert_eq!(saved.as_object().unwrap().len(), CUSTOM_FIELD_COUNT);
    }

    #[test]
    fn an_empty_field_keeps_the_default_key() {
        let blank = vec![String::new(); CUSTOM_FIELD_COUNT];
        assert_eq!(keymap_from_fields(&blank), CustomKeyMap::default());
    }

    #[test]
    fn every_field_stays_above_the_buttons() {
        for idx in 0..CUSTOM_FIELD_COUNT {
            let (x, y) = field_origin(idx);
            assert!(x + 116 + 56 <= 408 && y + 28 <= CUSTOM_BUTTONS_Y, "{idx}");
        }
    }
}
