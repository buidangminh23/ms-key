use std::cell::{Cell, RefCell};
use std::ptr;

use mskey_core::{CaseTransform, ConvertEncoding, HotkeyCombo};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DeleteObject, HBRUSH, HFONT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_F1, VK_F4, VK_F24, VK_MENU, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, IDOK, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX,
    WM_CTLCOLORSTATIC, WM_DESTROY, WM_DRAWITEM, WM_KEYDOWN, WM_SETTINGCHANGE, WM_SYSKEYDOWN,
};

use crate::canvas::text_width;
use crate::dialog_helpers::{
    clicked_id, combo_index, create_modal_window, current_palette, format_hotkey, handle_ctl_color, make_child,
    make_combo, make_edit, make_main_button, make_owner_button, read_window_text, register_tool_class, run_modal_loop,
    run_modal_loop_with_focus, scale_px, window_dpi, write_window_text,
};
use crate::dialog_kit;
use crate::platform::{read_clipboard_text, write_clipboard_text};
use crate::state::with_state;
use crate::theme::create_ui_font;
use crate::trace_win::warn;
use crate::ui_extras::{redraw_with_palette, swap_dialog_brushes};

const ID_CONV_FROM: usize = 6101;
const ID_CONV_TO: usize = 6102;
const ID_CONV_CASE: usize = 6103;
const ID_CONV_INPUT: usize = 6104;
const ID_CONV_READ: usize = 6105;
const ID_CONV_RUN: usize = 6106;
const ID_CONV_CLOSE: usize = 6107;

const CONV_LABELS: [&str; 3] = ["Bảng mã nguồn", "Bảng mã đích", "Chuyển hoa/thường"];
const CONV_LABEL_W: i32 = 180;
const CONV_COMBO_W: i32 = 216;
const CAP_HINT_W: i32 = 332;
const CAP_CURRENT: &str = "Đang dùng";
pub const CONV_SIZE: (i32, i32) = (480, 364);
pub const CAPTURE_SIZE: (i32, i32) = (396, 166);
const CAP_HINT: &str = "Nhấn phím tắt mới (vd Ctrl + Shift + F6)";
const CAP_NEEDS_MODIFIER: &str = "Giữ thêm Ctrl, Alt hoặc Win, hoặc dùng F1 đến F24";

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
    static CAP_SHOWN: RefCell<String> = const { RefCell::new(String::new()) };
}

pub fn show_converter_dialog(parent: HWND) {
    register_tool_class("MSKeyConvDlg", conv_wnd_proc);
    let modal = create_modal_window(parent, "MSKeyConvDlg", "Bảng chuyển mã", CONV_SIZE.0, CONV_SIZE.1);
    if modal.is_null() {
        return;
    }
    if let (Some(st), Some(text)) = (CONV_STATE.with(|c| *c.borrow()), read_clipboard_text()) {
        write_window_text(st.edit, &text);
    }
    run_modal_loop(parent, modal);
}

pub unsafe extern "system" fn conv_wnd_proc(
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
            dialog_kit::open(hwnd, dpi, &[[16, 16, 448, 136]], &[[17, 61, 446, 1], [17, 106, 446, 1]]);
            let combo_x = 448 - CONV_COMBO_W;
            let lists: [(usize, Vec<&str>); 3] =
                [(ID_CONV_FROM, source_labels()), (ID_CONV_TO, target_labels()), (ID_CONV_CASE, cases.to_vec())];
            let mut combos = [ptr::null_mut(); 3];
            for (row, (label, (id, items))) in CONV_LABELS.into_iter().zip(lists).enumerate() {
                let top = 17 + row as i32 * 45;
                make_child(hwnd, "STATIC", label, 0, 32, top + 12, CONV_LABEL_W, 20, 0, font, dpi);
                combos[row] = make_combo(hwnd, combo_x, top + 6, CONV_COMBO_W, id, &items, 0, font, dpi);
            }
            let [from_cb, to_cb, case_cb] = combos;
            let edit = make_edit(hwnd, "", 16, 160, 448, 140, ID_CONV_INPUT, true, font, dpi);
            dialog_kit::set_cue_banner(edit, "Dán hoặc gõ văn bản cần chuyển");
            make_owner_button(hwnd, "Đọc Clipboard", 16, 316, 128, 32, ID_CONV_READ, font, dpi);
            make_main_button(hwnd, "Chuyển & Chép", 152, 316, 152, 32, ID_CONV_RUN, font, dpi);
            make_owner_button(hwnd, "Đóng", 380, 316, 84, 32, ID_CONV_CLOSE, font, dpi);
            CONV_STATE.with(|c| {
                *c.borrow_mut() =
                    Some(ConvDlg { font, bg_br, in_br, from_cb, to_cb, case_cb, edit });
            });
            0
        }
        WM_DRAWITEM => dialog_kit::handle_draw_item(hwnd, lparam, pal, |_| None).unwrap_or(0),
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
        WM_SETTINGCHANGE => {
            let open = CONV_STATE.with(|c| {
                c.borrow_mut().as_mut().map(|st| {
                    swap_dialog_brushes(&mut st.bg_br, &mut st.in_br, pal);
                    [st.from_cb, st.to_cb, st.case_cb]
                })
            });
            if let Some(combos) = open {
                redraw_with_palette(hwnd, &combos, pal);
            }
            0
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            dialog_kit::close(hwnd);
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

pub fn capture_hotkey_dialog(parent: HWND, title: &str, current: HotkeyCombo) -> Option<HotkeyCombo> {
    CAP_RESULT.with(|c| c.set(None));
    CAP_SHOWN.with(|shown| *shown.borrow_mut() = format_hotkey(current));
    register_tool_class("MSKeyHotkeyCap", cap_wnd_proc);
    let modal = create_modal_window(parent, "MSKeyHotkeyCap", title, CAPTURE_SIZE.0, CAPTURE_SIZE.1);
    if modal.is_null() {
        return None;
    }
    with_state(|st| st.suspend_typing_for_hotkey = true);
    run_modal_loop_with_focus(parent, modal, modal);
    with_state(|st| st.suspend_typing_for_hotkey = false);
    CAP_RESULT.with(|c| c.get())
}

#[cfg(test)]
pub fn show_current_keys(shown: &str) {
    CAP_SHOWN.with(|kept| *kept.borrow_mut() = shown.to_string());
}

fn paint_current_keys(canvas: &mut crate::canvas::Canvas, surface: &dialog_kit::Surface) {
    let pal = current_palette();
    let s = |px: i32| scale_px(px, surface.dpi);
    let width = text_width(CAP_CURRENT, surface.small);
    let label = RECT { left: s(32), top: s(60), right: s(32) + width, bottom: s(86) };
    canvas.text(CAP_CURRENT, label, surface.small, pal.subtle_text, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    let origin = (label.right + s(8), s(60));
    CAP_SHOWN.with(|shown| dialog_kit::key_chips(canvas, pal, surface.chip, surface.dpi, origin, &shown.borrow()));
}

pub unsafe extern "system" fn cap_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let pal = current_palette();
    if let Some(done) = dialog_kit::handle_with(hwnd, msg, wparam, lparam, pal, paint_current_keys) {
        return done;
    }
    match msg {
        WM_CREATE => {
            let dpi = window_dpi(hwnd);
            let font = create_ui_font(scale_px(14, dpi), false);
            dialog_kit::open(hwnd, dpi, &[[16, 16, 364, 86]], &[]);
            let hint = make_child(hwnd, "STATIC", CAP_HINT, 0, 32, 28, CAP_HINT_W, 20, 0, font, dpi);
            make_owner_button(hwnd, "Huỷ", 296, 118, 84, 32, ID_CAP_CANCEL, font, dpi);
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
                        write_window_text(st.hint, CAP_NEEDS_MODIFIER);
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
        WM_DRAWITEM => dialog_kit::handle_draw_item(hwnd, lparam, pal, |_| None).unwrap_or(0),
        WM_COMMAND if clicked_id(wparam) == Some(ID_CAP_CANCEL) => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_SETTINGCHANGE => {
            if let Some(mut st) = CAP_STATE.get() {
                unsafe { DeleteObject(std::mem::replace(&mut st.bg_br, CreateSolidBrush(pal.card_bg))) };
                CAP_STATE.set(Some(st));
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
    use crate::dialog_helpers::tests::{assert_follows_theme, text_width};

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
    fn labels_and_hints_fit_on_their_single_line() {
        for dpi in [96, 120, 144, 168, 192] {
            for (texts, width) in [(&CONV_LABELS[..], CONV_LABEL_W), (&[CAP_HINT, CAP_NEEDS_MODIFIER][..], CAP_HINT_W)] {
                for text in texts {
                    let needed = text_width(text, dpi);
                    assert!(needed > 0 && needed <= scale_px(width, dpi), "{text}: {needed} at {dpi}");
                }
            }
        }
    }

    #[test]
    fn the_converter_and_hotkey_dialogs_follow_a_theme_change() {
        assert_follows_theme("MSKeyTestThemeConv", conv_wnd_proc);
        assert_follows_theme("MSKeyTestThemeCap", cap_wnd_proc);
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
