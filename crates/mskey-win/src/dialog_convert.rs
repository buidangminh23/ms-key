use std::cell::{Cell, RefCell};
use std::ptr;

use mskey_core::{CaseTransform, ConvertEncoding, HotkeyCombo};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, HBRUSH, HFONT, PAINTSTRUCT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_F1, VK_F4, VK_F24, VK_MENU, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetClientRect, IDOK, WM_CLOSE, WM_COMMAND, WM_CREATE,
    WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DRAWITEM, WM_KEYDOWN,
    WM_PAINT, WM_SYSKEYDOWN,
};

use crate::dialog_helpers::{
    clicked_id, combo_index, create_modal_window, current_palette, format_hotkey, handle_ctl_color,
    handle_draw_combo_or_btn, make_child, make_combo, make_edit, make_owner_button,
    read_window_text, register_tool_class, run_modal_loop, run_modal_loop_with_focus, scale_px,
    window_dpi, write_window_text,
};
use crate::platform::{read_clipboard_text, write_clipboard_text};
use crate::state::with_state;
use crate::theme::{create_ui_font, fill_solid};
use crate::trace_win::warn;

const ID_CONV_FROM: usize = 6101;
const ID_CONV_TO: usize = 6102;
const ID_CONV_CASE: usize = 6103;
const ID_CONV_INPUT: usize = 6104;
const ID_CONV_READ: usize = 6105;
const ID_CONV_RUN: usize = 6106;
const ID_CONV_CLOSE: usize = 6107;

const CONV_TARGETS: [(&str, ConvertEncoding); 5] = [
    ("Unicode", ConvertEncoding::Unicode),
    ("TCVN3 (ABC)", ConvertEncoding::Tcvn3),
    ("VNI Windows", ConvertEncoding::VniWindows),
    ("Unicode tổ hợp", ConvertEncoding::UnicodeComposite),
    ("VIQR", ConvertEncoding::Viqr),
];

fn target_labels() -> Vec<&'static str> {
    CONV_TARGETS.iter().map(|(label, _)| *label).collect()
}

fn source_labels() -> Vec<&'static str> {
    let mut labels = target_labels();
    labels.push("Tự động (Auto)");
    labels
}

fn target_encoding(idx: usize) -> ConvertEncoding {
    CONV_TARGETS.get(idx).map_or(ConvertEncoding::Unicode, |(_, encoding)| *encoding)
}

fn source_encoding(idx: usize, text: &str) -> ConvertEncoding {
    match CONV_TARGETS.get(idx) {
        Some((_, encoding)) => *encoding,
        None => mskey_core::detect_convert_encoding(text),
    }
}

#[derive(Clone, Copy)]
struct ConvDlg {
    font: HFONT,
    bg_br: HBRUSH,
    in_br: HBRUSH,
    from_cb: HWND,
    to_cb: HWND,
    case_cb: HWND,
    edit: HWND,
}

thread_local! {
    static CONV_STATE: RefCell<Option<ConvDlg>> = const { RefCell::new(None) };
    static CAP_RESULT: Cell<Option<HotkeyCombo>> = const { Cell::new(None) };
    static CAP_STATE: Cell<Option<CaptureDlg>> = const { Cell::new(None) };
}

pub fn show_converter_dialog(parent: HWND) {
    register_tool_class("MSKeyConvDlg", conv_wnd_proc);
    let modal = create_modal_window(parent, "MSKeyConvDlg", "Chuyển mã Clipboard & Văn bản", 464, 324);
    run_modal_loop(parent, modal);
}

unsafe extern "system" fn conv_wnd_proc(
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
            let cases = &[
                "Giữ nguyên chữ",
                "CHỮ HOA",
                "chữ thường",
                "Hoa đầu câu",
                "Hoa Mỗi Từ",
                "Bỏ dấu tiếng Việt",
                "Chuẩn hóa dấu mới (hoà)",
                "Chuẩn hóa dấu cũ (hòa)",
            ];
            make_child(hwnd, "STATIC", "Bảng mã nguồn", 0, 16, 16, 120, 24, 0, font, dpi);
            let from_cb = make_combo(hwnd, 140, 12, 228, 28, ID_CONV_FROM, &source_labels(), 0, font, dpi);
            make_child(hwnd, "STATIC", "Bảng mã đích", 0, 16, 52, 120, 24, 0, font, dpi);
            let to_cb = make_combo(hwnd, 140, 48, 228, 28, ID_CONV_TO, &target_labels(), 0, font, dpi);
            make_child(hwnd, "STATIC", "Chuyển hoa/thường", 0, 16, 88, 120, 24, 0, font, dpi);
            let case_cb = make_combo(hwnd, 140, 84, 228, 28, ID_CONV_CASE, cases, 0, font, dpi);
            let initial = read_clipboard_text().unwrap_or_default();
            let edit = make_edit(hwnd, &initial, 16, 124, 432, 140, ID_CONV_INPUT, true, font, dpi);
            make_owner_button(hwnd, "Đọc Clipboard", 16, 276, 128, 32, ID_CONV_READ, font, dpi);
            make_owner_button(hwnd, "Chuyển & Chép", 156, 276, 152, 32, ID_CONV_RUN, font, dpi);
            make_owner_button(hwnd, "Đóng", 364, 276, 84, 32, ID_CONV_CLOSE, font, dpi);
            CONV_STATE.with(|c| {
                *c.borrow_mut() =
                    Some(ConvDlg { font, bg_br, in_br, from_cb, to_cb, case_cb, edit });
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
            let font = CONV_STATE.with(|c| c.borrow().map(|s| s.font).unwrap_or(ptr::null_mut()));
            if let Some(res) = handle_draw_combo_or_btn(lparam, &[ID_CONV_RUN as u32], pal, font) {
                return res;
            }
            0
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let (b1, b2) = CONV_STATE.with(|c| {
                c.borrow()
                    .map(|s| (s.bg_br, s.in_br))
                    .unwrap_or((ptr::null_mut(), ptr::null_mut()))
            });
            handle_ctl_color(msg, wparam as _, pal, b1, b2)
        }
        WM_COMMAND => {
            let st = CONV_STATE.with(|c| *c.borrow());
            if let (Some(id), Some(st)) = (clicked_id(wparam), st) {
                match id {
                    ID_CONV_READ => {
                        if let Some(txt) = read_clipboard_text() {
                            write_window_text(st.edit, &txt);
                        } else {
                            warn(hwnd, "Clipboard không có văn bản, hoặc đang bị ứng dụng khác giữ.");
                        }
                    }
                    id if id == ID_CONV_RUN || id == IDOK as usize => {
                        let src = read_window_text(st.edit);
                        let map_case = |idx: usize| match idx {
                            1 => CaseTransform::Upper,
                            2 => CaseTransform::Lower,
                            3 => CaseTransform::Sentence,
                            4 => CaseTransform::Title,
                            5 => CaseTransform::StripDiacritics,
                            6 => CaseTransform::NormalizeModernTone,
                            7 => CaseTransform::NormalizeClassicTone,
                            _ => CaseTransform::None,
                        };
                        let out = mskey_core::convert_with_encoding(
                            &src,
                            source_encoding(combo_index(st.from_cb), &src),
                            target_encoding(combo_index(st.to_cb)),
                            map_case(combo_index(st.case_cb)),
                        );
                        write_window_text(st.edit, &out);
                        if !write_clipboard_text(&out) {
                            warn(
                                hwnd,
                                "Đã chuyển mã nhưng không chép được vào Clipboard vì ứng dụng khác đang giữ. Hãy bôi đen kết quả trong ô rồi nhấn Ctrl+C.",
                            );
                        }
                    }
                    ID_CONV_CLOSE => unsafe {
                        DestroyWindow(hwnd);
                    },
                    _ => {}
                }
            }
            0
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            let taken = CONV_STATE.with(|c| c.borrow_mut().take());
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

const ID_CAP_CANCEL: usize = 6201;

#[derive(Clone, Copy)]
struct CaptureDlg {
    font: HFONT,
    bg_br: HBRUSH,
    hint: HWND,
}

#[derive(Debug, PartialEq, Eq)]
enum HotkeyCapture {
    Waiting,
    Cancelled,
    NeedsModifier,
    LeftToWindows,
    Accepted(HotkeyCombo),
}

fn judge_hotkey(combo: HotkeyCombo) -> HotkeyCapture {
    let vk = combo.key_code;
    if matches!(vk, 0 | 0x10..=0x12 | 0xA0..=0xA5 | 0x5B | 0x5C | 0xE5 | 0xE7 | 0xFF) {
        return HotkeyCapture::Waiting;
    }
    let has_modifier = combo.ctrl || combo.alt || combo.win_cmd;
    if vk == VK_ESCAPE as u32 && !has_modifier && !combo.shift {
        return HotkeyCapture::Cancelled;
    }
    if vk == VK_F4 as u32 && combo.alt && !combo.ctrl && !combo.win_cmd {
        return HotkeyCapture::LeftToWindows;
    }
    if !has_modifier && !(VK_F1 as u32..=VK_F24 as u32).contains(&vk) {
        return HotkeyCapture::NeedsModifier;
    }
    HotkeyCapture::Accepted(combo)
}

pub fn capture_hotkey_dialog(parent: HWND, current: HotkeyCombo) -> Option<HotkeyCombo> {
    CAP_RESULT.with(|c| c.set(None));
    register_tool_class("MSKeyHotkeyCap", cap_wnd_proc);
    let modal = create_modal_window(
        parent,
        "MSKeyHotkeyCap",
        &format!("Nhấn phím tắt ({})", format_hotkey(current)),
        364,
        108,
    );
    if modal.is_null() {
        return None;
    }
    with_state(|st| st.suspend_typing_for_hotkey = true);
    run_modal_loop_with_focus(parent, modal, modal);
    with_state(|st| st.suspend_typing_for_hotkey = false);
    CAP_RESULT.with(|c| c.get())
}

unsafe extern "system" fn cap_wnd_proc(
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
            let hint = make_child(
                hwnd,
                "STATIC",
                "Nhấn phím tắt mới (vd Ctrl + Shift + F6)",
                0,
                16,
                16,
                332,
                24,
                0,
                font,
                dpi,
            );
            make_owner_button(hwnd, "Hủy", 264, 56, 84, 32, ID_CAP_CANCEL, font, dpi);
            let bg_br = unsafe { CreateSolidBrush(pal.card_bg) };
            CAP_STATE.set(Some(CaptureDlg { font, bg_br, hint }));
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let held = |vk: u16| unsafe { GetAsyncKeyState(vk as i32) } < 0;
            let combo = HotkeyCombo {
                ctrl: held(VK_CONTROL),
                alt: held(VK_MENU),
                shift: held(VK_SHIFT),
                win_cmd: held(0x5B) || held(0x5C),
                key_code: wparam as u32,
            };
            match judge_hotkey(combo) {
                HotkeyCapture::Waiting => {}
                HotkeyCapture::LeftToWindows => {
                    return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
                }
                HotkeyCapture::NeedsModifier => {
                    if let Some(st) = CAP_STATE.get() {
                        write_window_text(st.hint, "Hãy giữ thêm Ctrl, Alt hoặc Win, hoặc dùng F1 đến F24");
                    }
                }
                HotkeyCapture::Cancelled => unsafe {
                    DestroyWindow(hwnd);
                },
                HotkeyCapture::Accepted(combo) => {
                    CAP_RESULT.set(Some(combo));
                    unsafe { DestroyWindow(hwnd) };
                }
            }
            0
        }
        WM_CTLCOLORSTATIC => {
            let brush = CAP_STATE.get().map_or(ptr::null_mut(), |st| st.bg_br);
            handle_ctl_color(msg, wparam as _, pal, brush, brush)
        }
        WM_DRAWITEM => {
            let font = CAP_STATE.get().map_or(ptr::null_mut(), |st| st.font);
            if let Some(res) = handle_draw_combo_or_btn(lparam, &[], pal, font) {
                return res;
            }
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
        WM_COMMAND if clicked_id(wparam) == Some(ID_CAP_CANCEL) => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            if let Some(st) = CAP_STATE.take() {
                unsafe {
                    DeleteObject(st.font);
                    DeleteObject(st.bg_br);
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

    fn combo(modifiers: &str, key_code: u32) -> HotkeyCombo {
        HotkeyCombo {
            ctrl: modifiers.contains('c'),
            alt: modifiers.contains('a'),
            shift: modifiers.contains('s'),
            win_cmd: modifiers.contains('w'),
            key_code,
        }
    }

    #[test]
    fn escape_cancels_and_bare_keys_are_refused() {
        assert_eq!(judge_hotkey(combo("", 0x1B)), HotkeyCapture::Cancelled);
        for key in [0x41, 0x0D, 0x20, 0x09, 0x31, 0x08] {
            assert_eq!(judge_hotkey(combo("", key)), HotkeyCapture::NeedsModifier, "{key:#x}");
            assert_eq!(judge_hotkey(combo("s", key)), HotkeyCapture::NeedsModifier, "{key:#x}");
        }
        for modifier in [0x10, 0x11, 0x12, 0x5B, 0xA2, 0xE5] {
            assert_eq!(judge_hotkey(combo("c", modifier)), HotkeyCapture::Waiting, "{modifier:#x}");
        }
    }

    #[test]
    fn combinations_and_function_keys_are_accepted_but_alt_f4_still_closes() {
        for wanted in [combo("cs", 0x75), combo("a", 0x5A), combo("w", 0x41), combo("", 0x70), combo("", 0x87), combo("ca", 0x73)] {
            assert_eq!(judge_hotkey(wanted), HotkeyCapture::Accepted(wanted));
        }
        assert_eq!(judge_hotkey(combo("a", 0x73)), HotkeyCapture::LeftToWindows);
        assert_eq!(judge_hotkey(combo("as", 0x73)), HotkeyCapture::LeftToWindows);
    }

    #[test]
    fn only_the_source_list_offers_automatic_detection() {
        assert_eq!(source_labels().len(), target_labels().len() + 1);
        assert!(!target_labels().iter().any(|label| label.contains("Auto")));
        for (idx, (label, encoding)) in CONV_TARGETS.into_iter().enumerate() {
            assert_eq!(source_labels()[idx], label);
            assert_eq!(target_encoding(idx), encoding);
            assert_eq!(source_encoding(idx, ""), encoding);
        }
        let tcvn = mskey_core::convert_with_encoding(
            "Nguyễn Văn Đức",
            ConvertEncoding::Unicode,
            ConvertEncoding::Tcvn3,
            CaseTransform::None,
        );
        assert_eq!(
            source_encoding(CONV_TARGETS.len(), &tcvn),
            mskey_core::detect_convert_encoding(&tcvn)
        );
    }
}
