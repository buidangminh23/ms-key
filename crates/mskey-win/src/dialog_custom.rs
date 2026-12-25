use std::cell::RefCell;
use std::ptr;

use mskey_core::CustomKeyMap;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, HBRUSH, HFONT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, IDOK, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX,
    WM_CTLCOLORSTATIC, WM_DESTROY, WM_DRAWITEM, WM_SETTINGCHANGE,
};

use crate::dialog_helpers::{
    clicked_id, create_modal_window, current_palette, handle_ctl_color, make_child, make_edit, make_main_button,
    make_owner_button, read_window_text, register_tool_class, run_modal_loop, scale_px, window_dpi, write_window_text,
};
use crate::dialog_kit;
use crate::state::with_state;
use crate::theme::create_ui_font;
use crate::ui_actions::edit_config;
use crate::ui_extras::{redraw_with_palette, swap_dialog_brushes};

const ID_CUST_SAVE: usize = 6501;
const ID_CUST_RESET: usize = 6502;
const ID_CUST_CLOSE: usize = 6503;

pub const CUSTOM_SIZE: (i32, i32) = (416, 416);
const CUSTOM_CARD: [i32; 4] = [16, 16, 384, 336];
const CUSTOM_BUTTONS_Y: i32 = 368;
const CUSTOM_FIELD_COUNT: usize = 16;
const CUSTOM_ROWS: usize = 8;
const CUSTOM_LABEL_W: i32 = 104;
const CUSTOM_FIELD_W: i32 = 56;

fn field_origin(idx: usize) -> (i32, i32) {
    (32 + (idx / CUSTOM_ROWS) as i32 * 188, 28 + (idx % CUSTOM_ROWS) as i32 * 40)
}

fn keymap_fields(map: &mut CustomKeyMap) -> [(&'static str, &mut char); CUSTOM_FIELD_COUNT] {
    [
        ("Dấu sắc", &mut map.acute),
        ("Dấu huyền", &mut map.grave),
        ("Dấu hỏi", &mut map.hook),
        ("Dấu ngã", &mut map.tilde),
        ("Dấu nặng", &mut map.dot),
        ("Xoá dấu", &mut map.remove_tone),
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
    let modal = create_modal_window(parent, "MSKeyCustomDlg", "Phím của kiểu tự đặt", CUSTOM_SIZE.0, CUSTOM_SIZE.1);
    run_modal_loop(parent, modal);
}

pub unsafe extern "system" fn custom_wnd_proc(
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
            dialog_kit::open(hwnd, dpi, &[CUSTOM_CARD], &[]);
            let mut k = with_state(|st| st.engine.config().custom_keymap.clone());
            let mut edits = Vec::new();
            for (idx, (lbl, ch)) in keymap_fields(&mut k).into_iter().enumerate() {
                let (x, y) = field_origin(idx);
                make_child(hwnd, "STATIC", lbl, 0, x, y + 6, CUSTOM_LABEL_W, 20, 0, font, dpi);
                let mut buf = [0u8; 4];
                let s = ch.encode_utf8(&mut buf);
                let field_x = x + CUSTOM_LABEL_W + 4;
                edits.push(make_edit(hwnd, s, field_x, y, CUSTOM_FIELD_W, 32, 6510 + idx, false, font, dpi));
            }
            make_owner_button(hwnd, "Mặc định", 16, CUSTOM_BUTTONS_Y, 108, 32, ID_CUST_RESET, font, dpi);
            make_main_button(hwnd, "Lưu", 212, CUSTOM_BUTTONS_Y, 92, 32, ID_CUST_SAVE, font, dpi);
            make_owner_button(hwnd, "Đóng", 316, CUSTOM_BUTTONS_Y, 84, 32, ID_CUST_CLOSE, font, dpi);
            CUSTOM_STATE.with(|c| {
                *c.borrow_mut() = Some(CustomDlg { font, bg_br, in_br, edits });
            });
            0
        }
        WM_DRAWITEM => dialog_kit::handle_draw_item(hwnd, lparam, pal, |_| None).unwrap_or(0),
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
            dialog_kit::close(hwnd);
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
    fn every_field_stays_inside_the_card_above_the_buttons() {
        let [left, top, width, height] = CUSTOM_CARD;
        assert!(top + height + 16 <= CUSTOM_BUTTONS_Y && CUSTOM_BUTTONS_Y + 32 + 16 <= CUSTOM_SIZE.1);
        assert!(left + width + 16 <= CUSTOM_SIZE.0);
        for idx in 0..CUSTOM_FIELD_COUNT {
            let (x, y) = field_origin(idx);
            let right = x + CUSTOM_LABEL_W + 4 + CUSTOM_FIELD_W;
            assert!(x >= left + 16 && right <= left + width - 16, "{idx}");
            assert!(y >= top + 12 && y + 32 <= top + height - 12, "{idx}");
        }
    }

}
