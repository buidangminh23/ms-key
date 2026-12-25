use std::ptr;

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, DT_END_ELLIPSIS, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, EndPaint, HDC, HFONT, InvalidateRect,
    PAINTSTRUCT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    DRAWITEMSTRUCT, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, ODT_BUTTON, ODT_COMBOBOX, ODT_LISTBOX, TTTOOLINFOW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CB_ADDSTRING, CB_GETLBTEXT, CB_GETLBTEXTLEN, CB_SETCURSEL, CB_SETITEMHEIGHT, CBS_DROPDOWNLIST, CBS_HASSTRINGS,
    CBS_OWNERDRAWFIXED, CreateWindowExW, GetParent, SendMessageW, WM_ENABLE, WM_ERASEBKGND, WM_GETFONT, WM_KEYDOWN,
    WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_NCDESTROY, WM_PAINT, WM_SETFOCUS, WS_EX_TOPMOST,
    WS_POPUP, WS_TABSTOP, WS_VSCROLL,
};

use crate::canvas::{Canvas, Shape, text_width};
use crate::dialog_helpers::{combo_index, current_palette, is_main_button, read_window_text, scale_px, window_dpi};
use crate::dialog_kit::*;
use crate::platform::to_wide;
use crate::theme::{ThemePalette, apply_combo_theme, paint_button, paint_main_button};

#[allow(clippy::too_many_arguments)]
pub fn make_combo(
    parent: HWND,
    x: i32,
    y: i32,
    w: i32,
    id: usize,
    items: &[&str],
    selected: usize,
    font: HFONT,
    dpi: i32,
) -> HWND {
    let s = |px: i32| scale_px(px, dpi);
    let style = (CBS_DROPDOWNLIST | CBS_OWNERDRAWFIXED | CBS_HASSTRINGS) as u32 | WS_TABSTOP | WS_VSCROLL;
    let rc = RECT { left: s(x), top: s(y), right: s(x) + s(w), bottom: s(y) + s(CONTROL_HEIGHT) + s(260) };
    let hwnd = create(parent, "COMBOBOX", "", style, rc, id, font);
    unsafe {
        SendMessageW(hwnd, CB_SETITEMHEIGHT, usize::MAX, (s(CONTROL_HEIGHT) - 6) as LPARAM);
        SendMessageW(hwnd, CB_SETITEMHEIGHT, 0, s(CONTROL_HEIGHT) as LPARAM);
        for item in items {
            let wide = to_wide(item);
            SendMessageW(hwnd, CB_ADDSTRING, 0, wide.as_ptr() as LPARAM);
        }
        SendMessageW(hwnd, CB_SETCURSEL, selected, 0);
        SetWindowSubclass(hwnd, Some(combo_proc), COMBO_SUBCLASS, 0);
    }
    apply_combo_theme(hwnd, current_palette().dark);
    hwnd
}

pub fn combo_text(hwnd: HWND, at: usize) -> String {
    let len = unsafe { SendMessageW(hwnd, CB_GETLBTEXTLEN, at, 0) };
    if len <= 0 {
        return String::new();
    }
    let mut text = vec![0u16; len as usize + 1];
    let copied = unsafe { SendMessageW(hwnd, CB_GETLBTEXT, at, text.as_mut_ptr() as LPARAM) };
    String::from_utf16_lossy(&text[..copied.max(0) as usize])
}

fn shows_focus(hwnd: HWND) -> bool {
    unsafe { GetFocus() == hwnd && SendMessageW(hwnd, WM_QUERYUISTATE, 0, 0) & 1 == 0 }
}

pub struct ComboLook {
    pub pal: ThemePalette,
    pub text: HFONT,
    pub icon: HFONT,
    pub dpi: i32,
    pub backdrop: COLORREF,
    pub focused: bool,
    pub hot: bool,
}

pub fn paint_combo_box(canvas: &mut Canvas, look: &ComboLook, text: &str) {
    let (pal, s) = (look.pal, |px: i32| scale_px(px, look.dpi));
    canvas.fill(look.backdrop);
    let (width, height) = (canvas.width(), canvas.height());
    let shape = Shape::new(0, 0, width, height, s(8));
    canvas.boxed(shape, if look.hot { pal.hover } else { pal.button_bg }, pal.button_border);
    let arrow = s(32);
    canvas.text(text, RECT { left: s(12), top: 0, right: width - arrow, bottom: height }, look.text, pal.text, LEFT);
    let chevron = RECT { left: width - arrow, top: 0, right: width - s(4), bottom: height };
    canvas.text(GLYPH_CHEVRON, chevron, look.icon, pal.text, CENTERED);
    if look.focused {
        canvas.ring(shape, s(2).max(2) as f32, pal.accent);
    }
}

pub fn paint_pick(canvas: &mut Canvas, pal: ThemePalette, font: HFONT, dpi: i32, text: &str, selected: bool) {
    let s = |px: i32| scale_px(px, dpi);
    canvas.fill(pal.card_bg);
    let (width, height) = (canvas.width(), canvas.height());
    if selected {
        canvas.boxed(Shape::new(s(4), s(2), width - s(8), height - s(4), s(6)), pal.pick_bg, pal.pick_border);
    }
    let label = RECT { left: s(12), top: 0, right: width - s(8), bottom: height };
    canvas.text(text, label, font, if selected { pal.pick_text } else { pal.text }, LEFT);
}

unsafe extern "system" fn combo_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT | WM_PRINTCLIENT => {
            let (rc, dialog, pal) = (client_of(hwnd), unsafe { GetParent(hwnd) }, current_palette());
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let target = if msg == WM_PAINT && wp == 0 { unsafe { BeginPaint(hwnd, &mut ps) } } else { wp as HDC };
            if let (Some(mut canvas), Some(surface)) = (Canvas::new(rc.right, rc.bottom), surface_of(dialog)) {
                let look = ComboLook {
                    pal,
                    text: unsafe { SendMessageW(hwnd, WM_GETFONT, 0, 0) } as HFONT,
                    icon: surface.icon,
                    dpi: surface.dpi,
                    backdrop: backdrop(dialog, hwnd, pal),
                    focused: shows_focus(hwnd),
                    hot: false,
                };
                paint_combo_box(&mut canvas, &look, &combo_text(hwnd, combo_index(hwnd)));
                canvas.present(target, 0, 0);
            }
            if msg == WM_PAINT && wp == 0 {
                unsafe { EndPaint(hwnd, &ps) };
            }
            return 0;
        }
        WM_NCDESTROY => unsafe {
            RemoveWindowSubclass(hwnd, Some(combo_proc), COMBO_SUBCLASS);
        },
        _ => {}
    }
    let result = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    if matches!(
        msg,
        WM_SETFOCUS | WM_KILLFOCUS | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_KEYDOWN | WM_KEYUP | WM_ENABLE | CB_SETCURSEL
    ) {
        unsafe { InvalidateRect(hwnd, ptr::null(), 0) };
    }
    result
}

pub fn key_parts(shown: &str) -> Vec<&str> {
    shown.split(KEY_JOIN).map(|part| part.trim_matches(['(', ')'])).collect()
}

pub fn chip_width(font: HFONT, dpi: i32, text: &str) -> i32 {
    (text_width(text, font) + scale_px(16, dpi)).max(scale_px(28, dpi))
}

pub fn key_chip(canvas: &mut Canvas, pal: ThemePalette, font: HFONT, dpi: i32, rc: RECT, text: &str) {
    let s = |px: i32| scale_px(px, dpi);
    let shape = shape_of(&rc, s(6));
    canvas.shape(shape, pal.key_border);
    canvas.shape(shape.inset_sides(1.0, 1.0, 1.0, s(3) as f32), pal.key_bg);
    let label = RECT { bottom: rc.bottom - s(2), ..rc };
    canvas.text(text, label, font, pal.text, CENTERED | DT_END_ELLIPSIS);
}

pub fn key_chips(canvas: &mut Canvas, pal: ThemePalette, font: HFONT, dpi: i32, origin: (i32, i32), shown: &str) {
    let s = |px: i32| scale_px(px, dpi);
    let mut x = origin.0;
    for part in key_parts(shown) {
        let width = chip_width(font, dpi, part);
        let cap = RECT { left: x, top: origin.1, right: x + width, bottom: origin.1 + s(26) };
        key_chip(canvas, pal, font, dpi, cap, part);
        x += width + s(4);
    }
}

pub fn paint_list_row(
    canvas: &mut Canvas,
    pal: ThemePalette,
    surface: &Surface,
    font: HFONT,
    row: &ListRow,
    state: u32,
) {
    let s = |px: i32| scale_px(px, surface.dpi);
    let (width, height) = (canvas.width(), canvas.height());
    let selected = state & ODS_SELECTED != 0;
    canvas.fill(pal.card_bg);
    canvas.fill_rect(0, height - 1, width, 1, pal.border);
    let pick = Shape::new(s(4), s(4), width - s(8), height - 1 - s(8), s(8));
    if selected {
        canvas.boxed(pick, pal.pick_bg, pal.pick_border);
    }
    if state & (ODS_FOCUS | ODS_NOFOCUSRECT) == ODS_FOCUS {
        canvas.ring(pick, s(2).max(2) as f32, pal.accent);
    }
    let mut left = s(16);
    if !row.chip.is_empty() {
        let chip = chip_width(surface.chip, surface.dpi, &row.chip).min(s(96));
        let top = (height - 1 - s(26)) / 2;
        let rc = RECT { left, top, right: left + chip, bottom: top + s(26) };
        key_chip(canvas, pal, surface.chip, surface.dpi, rc, &row.chip);
        left += s(108);
    }
    let note = if row.note.is_empty() { 0 } else { text_width(&row.note, surface.small) + s(12) };
    let ink = if selected { pal.pick_text } else { pal.text };
    let right = width - s(16);
    canvas.text(&row.text, RECT { left, top: 0, right: right - note, bottom: height - 1 }, font, ink, LEFT);
    let aside = RECT { left: right - note, top: 0, right, bottom: height - 1 };
    let quiet = if selected { pal.pick_text } else { pal.subtle_text };
    canvas.text(&row.note, aside, surface.small, quiet, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
}

pub fn handle_draw_item(
    dialog: HWND,
    lparam: LPARAM,
    pal: ThemePalette,
    row: impl FnOnce(usize) -> Option<ListRow>,
) -> Option<LRESULT> {
    if lparam == 0 {
        return None;
    }
    let item = unsafe { &*(lparam as *const DRAWITEMSTRUCT) };
    let font = unsafe { SendMessageW(item.hwndItem, WM_GETFONT, 0, 0) } as HFONT;
    let dpi = window_dpi(item.hwndItem);
    let rc = item.rcItem;
    let canvas = || Canvas::new(rc.right - rc.left, rc.bottom - rc.top);
    match item.CtlType {
        ODT_BUTTON => {
            let text = read_window_text(item.hwndItem);
            let (mut canvas, behind) = (canvas()?, backdrop(dialog, item.hwndItem, pal));
            if is_main_button(item.hwndItem) {
                let strong = surface_of(dialog)?.strong;
                paint_main_button(&mut canvas, &text, item.itemState, pal, strong, dpi, behind);
            } else {
                paint_button(&mut canvas, &text, item.itemState, pal, font, dpi, behind);
            }
            canvas.present(item.hDC, rc.left, rc.top);
        }
        ODT_COMBOBOX if item.itemState & ODS_COMBOBOXEDIT == 0 && item.itemID != u32::MAX => {
            let mut canvas = canvas()?;
            let text = combo_text(item.hwndItem, item.itemID as usize);
            paint_pick(&mut canvas, pal, font, dpi, &text, item.itemState & ODS_SELECTED != 0);
            canvas.present(item.hDC, rc.left, rc.top);
        }
        ODT_LISTBOX => {
            let (mut canvas, surface) = (canvas()?, surface_of(dialog)?);
            match row(item.itemID as usize).filter(|_| item.itemID != u32::MAX) {
                Some(row) => paint_list_row(&mut canvas, pal, &surface, font, &row, item.itemState),
                None => canvas.fill(pal.card_bg),
            }
            canvas.present(item.hDC, rc.left, rc.top);
        }
        _ => return None,
    }
    Some(1)
}

pub fn add_tip(dialog: HWND, control: HWND, text: &str) -> HWND {
    let (class, mut text) = (to_wide("tooltips_class32"), to_wide(text));
    unsafe {
        let tip = CreateWindowExW(
            WS_EX_TOPMOST, class.as_ptr(), ptr::null(), WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX, 0, 0, 0, 0, dialog,
            ptr::null_mut(), GetModuleHandleW(ptr::null()), ptr::null(),
        );
        let mut tool: TTTOOLINFOW = std::mem::zeroed();
        tool.cbSize = std::mem::size_of::<TTTOOLINFOW>() as u32;
        tool.uFlags = TTF_IDISHWND | TTF_SUBCLASS;
        tool.hwnd = dialog;
        tool.uId = control as usize;
        tool.lpszText = text.as_mut_ptr();
        SendMessageW(tip, TTM_SETMAXTIPWIDTH, 0, scale_px(320, window_dpi(dialog)) as LPARAM);
        SendMessageW(tip, TTM_ADDTOOLW, 0, &tool as *const TTTOOLINFOW as LPARAM);
        tip
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{SystemColors, high_contrast_palette, palette_of, rgb};

    #[test]
    fn the_chosen_item_of_a_list_stands_out_in_every_palette() {
        let contrast = high_contrast_palette(&SystemColors {
            window: rgb(0, 0, 0),
            text: rgb(255, 255, 255),
            gray: rgb(0, 255, 0),
            highlight: rgb(0, 255, 255),
            highlight_text: rgb(0, 0, 0),
        });
        let surface = Surface {
            dpi: 96,
            strong: ptr::null_mut(),
            small: ptr::null_mut(),
            chip: ptr::null_mut(),
            icon: ptr::null_mut(),
            cards: Vec::new(),
            lines: Vec::new(),
        };
        for pal in [palette_of(false), palette_of(true), contrast] {
            let pixels = |selected: bool| {
                let mut item = Canvas::new(176, 32).unwrap();
                paint_pick(&mut item, pal, ptr::null_mut(), 96, "", selected);
                let mut row = Canvas::new(400, 44).unwrap();
                let state = if selected { ODS_SELECTED } else { 0 };
                paint_list_row(&mut row, pal, &surface, ptr::null_mut(), &ListRow::default(), state);
                [item.rgb_at(88, 16), item.rgb_at(88, 2), row.rgb_at(200, 20), row.rgb_at(200, 4)]
            };
            let (chosen, plain) = (pixels(true), pixels(false));
            for at in 0..chosen.len() {
                assert_ne!(chosen[at], plain[at], "{at} {}", pal.dark);
            }
            assert_ne!(pal.pick_bg, pal.pick_text);
        }
    }

    #[test]
    fn key_names_are_split_into_one_cap_each() {
        assert_eq!(key_parts("Ctrl + Shift + F6"), ["Ctrl", "Shift", "F6"]);
        assert_eq!(key_parts("(Chưa đặt)"), ["Chưa đặt"]);
    }
}
