use std::cell::{Cell, RefCell};
use std::ptr;

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_TOP, DT_VCENTER,
    DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, GetDC, HBRUSH, HDC, HFONT, InvalidateRect, MapWindowPoints,
    PAINTSTRUCT, ReleaseDC, SelectObject, SetBkColor, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN, GW_CHILD,
    GW_HWNDNEXT, GWL_STYLE, GetClientRect, GetParent, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
    HMENU, LBS_HASSTRINGS, LBS_NOINTEGRALHEIGHT, LBS_NOTIFY, LBS_OWNERDRAWFIXED, SendMessageW, WM_CHAR,
    WM_CTLCOLOREDIT, WM_CUT, WM_ERASEBKGND, WM_GETFONT, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_PASTE, WM_SETFOCUS, WM_SETFONT, WM_SETTEXT,
    WM_VSCROLL, WS_CHILD, WS_TABSTOP, WS_VISIBLE,
};

pub use crate::dialog_parts::*;
use crate::canvas::{Canvas, Shape, line_height};
use crate::dialog_helpers::{current_palette, scale_px, window_dpi};
use crate::platform::to_wide;
use crate::theme::{ThemePalette, create_ui_font, icon_face, raw_font};

pub const CONTROL_HEIGHT: i32 = 32;
pub const ROW_HEIGHT: i32 = 44;
pub const KEY_JOIN: &str = " + ";
pub const GLYPH_CHEVRON: &str = "\u{E70D}";
pub const FIELD_SUBCLASS: usize = 0x4D54;
pub const COMBO_SUBCLASS: usize = 0x4D55;
pub const LIST_SUBCLASS: usize = 0x4D56;
pub const WM_PRINTCLIENT: u32 = 0x318;
pub const WM_QUERYUISTATE: u32 = 0x129;
pub const EM_LINESCROLL: u32 = 0xB6;
pub const EM_GETLINECOUNT: u32 = 0xBA;
pub const EM_REPLACESEL: u32 = 0xC2;
pub const EM_GETFIRSTVISIBLELINE: u32 = 0xCE;
pub const EM_SETMARGINS: u32 = 0xD3;
pub const LB_ADDSTRING: u32 = 0x180;
pub const LB_RESETCONTENT: u32 = 0x184;
pub const LB_SETCURSEL: u32 = 0x186;
pub const LB_GETCOUNT: u32 = 0x18B;
pub const LB_GETTOPINDEX: u32 = 0x18E;
pub const LB_SETTOPINDEX: u32 = 0x197;
pub const LB_SETITEMHEIGHT: u32 = 0x1A0;
pub const LB_GETITEMHEIGHT: u32 = 0x1A1;
pub const TTM_SETMAXTIPWIDTH: u32 = 0x418;
pub const TTM_ADDTOOLW: u32 = 0x432;
pub const TTF_IDISHWND: u32 = 0x1;
pub const TTF_SUBCLASS: u32 = 0x10;
pub const TTS_ALWAYSTIP: u32 = 0x1;
pub const TTS_NOPREFIX: u32 = 0x2;
pub const ODS_COMBOBOXEDIT: u32 = 0x1000;
pub const CENTERED: u32 = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
pub const LEFT: u32 = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;

#[derive(Clone)]
pub struct Surface {
    pub dpi: i32,
    pub strong: HFONT,
    pub small: HFONT,
    pub chip: HFONT,
    pub icon: HFONT,
    pub cards: Vec<RECT>,
    pub lines: Vec<RECT>,
}

#[derive(Default)]
pub struct ListRow {
    pub chip: String,
    pub text: String,
    pub note: String,
}

thread_local! {
    static SURFACES: RefCell<Vec<(usize, Surface)>> = const { RefCell::new(Vec::new()) };
    static HINTS: RefCell<Vec<(usize, String)>> = const { RefCell::new(Vec::new()) };
    static DRAG: Cell<Option<(usize, i32, i32)>> = const { Cell::new(None) };
}

fn scaled(rects: &[[i32; 4]], dpi: i32) -> Vec<RECT> {
    let s = |px: i32| scale_px(px, dpi);
    rects.iter().map(|[x, y, w, h]| RECT { left: s(*x), top: s(*y), right: s(x + w), bottom: s(y + h) }).collect()
}

pub fn open(dialog: HWND, dpi: i32, cards: &[[i32; 4]], lines: &[[i32; 4]]) {
    close(dialog);
    let surface = Surface {
        dpi,
        strong: create_ui_font(scale_px(14, dpi), true),
        small: create_ui_font(scale_px(12, dpi), false),
        chip: create_ui_font(scale_px(12, dpi), false),
        icon: raw_font(icon_face(), scale_px(10, dpi), 400),
        cards: scaled(cards, dpi),
        lines: scaled(lines, dpi).into_iter().map(|rc| RECT { bottom: rc.top + (dpi / 96).max(1), ..rc }).collect(),
    };
    SURFACES.with(|all| all.borrow_mut().push((dialog as usize, surface)));
}

pub fn close(dialog: HWND) {
    let closed = SURFACES.with(|all| {
        let mut all = all.borrow_mut();
        all.iter().position(|(known, _)| *known == dialog as usize).map(|at| all.remove(at).1)
    });
    if let Some(surface) = closed {
        for font in [surface.strong, surface.small, surface.chip, surface.icon] {
            unsafe { DeleteObject(font) };
        }
    }
}

pub fn surface_of(dialog: HWND) -> Option<Surface> {
    let key = dialog as usize;
    SURFACES.with(|all| all.borrow().iter().find(|(known, _)| *known == key).map(|(_, found)| found.clone()))
}

pub fn rect_in(parent: HWND, control: HWND) -> RECT {
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe {
        GetWindowRect(control, &mut rc);
        MapWindowPoints(ptr::null_mut(), parent, &mut rc as *mut RECT as *mut POINT, 2);
    }
    rc
}

pub fn client_of(hwnd: HWND) -> RECT {
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(hwnd, &mut rc) };
    rc
}

pub fn shape_of(rc: &RECT, radius: i32) -> Shape {
    Shape::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, radius)
}

pub fn backdrop(dialog: HWND, control: HWND, pal: ThemePalette) -> COLORREF {
    let rc = rect_in(dialog, control);
    let (x, y) = ((rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2);
    let on_card = surface_of(dialog).is_none_or(|surface| {
        surface.cards.iter().any(|card| (card.left..card.right).contains(&x) && (card.top..card.bottom).contains(&y))
    });
    if on_card { pal.card_bg } else { pal.window_bg }
}

pub fn children(dialog: HWND) -> Vec<HWND> {
    let mut found = Vec::new();
    let mut child = unsafe { GetWindow(dialog, GW_CHILD) };
    while !child.is_null() {
        if unsafe { GetWindowLongW(child, GWL_STYLE) } as u32 & WS_VISIBLE != 0 {
            found.push(child);
        }
        child = unsafe { GetWindow(child, GW_HWNDNEXT) };
    }
    found
}

fn field_pads(control: HWND) -> Option<(i32, i32, i32)> {
    let mut packed = 0usize;
    let known = unsafe { GetWindowSubclass(control, Some(field_proc), FIELD_SUBCLASS, &mut packed) } != 0;
    known.then_some(((packed & 0xFFFF) as i32, ((packed >> 16) & 0xFFFF) as i32, ((packed >> 32) & 0xFFFF) as i32))
}

fn field_box(dialog: HWND, control: HWND) -> Option<RECT> {
    let (side, top, bottom) = field_pads(control)?;
    let rc = rect_in(dialog, control);
    Some(RECT { left: rc.left - side, top: rc.top - top, right: rc.right + side, bottom: rc.bottom + bottom })
}

fn is_multiline(control: HWND) -> bool {
    field_pads(control).is_some() && unsafe { GetWindowLongW(control, GWL_STYLE) } as u32 & ES_MULTILINE as u32 != 0
}

fn is_list(control: HWND) -> bool {
    let mut unused = 0usize;
    unsafe { GetWindowSubclass(control, Some(list_proc), LIST_SUBCLASS, &mut unused) != 0 }
}

struct Span {
    total: i32,
    visible: i32,
    top: i32,
}

fn span_of(control: HWND) -> Option<Span> {
    let send = |msg: u32| unsafe { SendMessageW(control, msg, 0, 0) } as i32;
    let height = client_of(control).bottom;
    let (total, each, top) = if is_list(control) {
        (send(LB_GETCOUNT), send(LB_GETITEMHEIGHT), send(LB_GETTOPINDEX))
    } else if is_multiline(control) {
        (send(EM_GETLINECOUNT), line_height(send(WM_GETFONT) as isize as HFONT), send(EM_GETFIRSTVISIBLELINE))
    } else {
        return None;
    };
    let visible = height / each.max(1);
    (visible > 0 && total > visible).then(|| Span { total, visible, top: top.clamp(0, total - visible) })
}

fn set_top(control: HWND, wanted: i32) {
    let Some(span) = span_of(control) else {
        return;
    };
    let top = wanted.clamp(0, span.total - span.visible);
    unsafe {
        if is_list(control) {
            SendMessageW(control, LB_SETTOPINDEX, top as WPARAM, 0);
        } else {
            SendMessageW(control, EM_LINESCROLL, 0, (top - span.top) as LPARAM);
        }
    }
}

fn gutter_of(dialog: HWND, control: HWND, dpi: i32) -> RECT {
    let rc = rect_in(dialog, control);
    RECT { left: rc.right, right: rc.right + scale_px(10, dpi), ..rc }
}

fn thumb_of(dialog: HWND, control: HWND, dpi: i32) -> Option<(RECT, Span)> {
    let span = span_of(control)?;
    let gutter = gutter_of(dialog, control, dpi);
    let track = gutter.bottom - gutter.top;
    let length = (track * span.visible / span.total).max(scale_px(24, dpi)).min(track);
    let top = gutter.top + (track - length) * span.top / (span.total - span.visible);
    let left = gutter.left + scale_px(3, dpi);
    Some((RECT { left, top, right: left + scale_px(4, dpi), bottom: top + length }, span))
}

fn paint(dialog: HWND, target: HDC, pal: ThemePalette, extra: impl FnOnce(&mut Canvas, &Surface)) {
    let rc = client_of(dialog);
    let (Some(mut canvas), Some(surface)) = (Canvas::new(rc.right, rc.bottom), surface_of(dialog)) else {
        return;
    };
    let s = |px: i32| scale_px(px, surface.dpi);
    canvas.fill(pal.window_bg);
    for card in &surface.cards {
        canvas.boxed(shape_of(card, s(12)), pal.card_bg, pal.border);
    }
    for line in &surface.lines {
        canvas.fill_rect(line.left, line.top, line.right - line.left, line.bottom - line.top, pal.border);
    }
    let focus = unsafe { GetFocus() };
    for child in children(dialog) {
        if let Some(field) = field_box(dialog, child) {
            let shape = shape_of(&field, s(8));
            canvas.boxed(shape, pal.input_bg, pal.border);
            if child == focus {
                canvas.ring(shape, s(2).max(2) as f32, pal.accent);
            }
        }
        if let Some((thumb, _)) = thumb_of(dialog, child, surface.dpi) {
            canvas.shape(shape_of(&thumb, s(2)), pal.switch_off);
        }
    }
    extra(&mut canvas, &surface);
    canvas.present(target, 0, 0);
}

fn point(lparam: LPARAM) -> (i32, i32) {
    ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32)
}

fn press(dialog: HWND, lparam: LPARAM) -> bool {
    let Some(surface) = surface_of(dialog) else {
        return false;
    };
    let (x, y) = point(lparam);
    for child in children(dialog) {
        let gutter = gutter_of(dialog, child, surface.dpi);
        let inside = (gutter.left..gutter.right).contains(&x) && (gutter.top..gutter.bottom).contains(&y);
        let Some((thumb, span)) = thumb_of(dialog, child, surface.dpi).filter(|_| inside) else {
            continue;
        };
        if y < thumb.top {
            set_top(child, span.top - span.visible);
        } else if y >= thumb.bottom {
            set_top(child, span.top + span.visible);
        } else {
            DRAG.set(Some((child as usize, y, span.top)));
            unsafe { SetCapture(dialog) };
        }
        return true;
    }
    false
}

fn drag(dialog: HWND, lparam: LPARAM) -> bool {
    let (Some((control, from, start)), Some(surface)) = (DRAG.get(), surface_of(dialog)) else {
        return false;
    };
    let control = control as HWND;
    if let Some((thumb, span)) = thumb_of(dialog, control, surface.dpi) {
        let gutter = gutter_of(dialog, control, surface.dpi);
        let travel = (gutter.bottom - gutter.top - (thumb.bottom - thumb.top)).max(1);
        set_top(control, start + (point(lparam).1 - from) * (span.total - span.visible) / travel);
    }
    true
}

pub fn handle_with(
    dialog: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    pal: ThemePalette,
    extra: impl FnOnce(&mut Canvas, &Surface),
) -> Option<LRESULT> {
    match msg {
        WM_ERASEBKGND => Some(1),
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(dialog, &mut ps) };
            paint(dialog, hdc, pal, extra);
            unsafe { EndPaint(dialog, &ps) };
            Some(0)
        }
        WM_PRINTCLIENT => {
            paint(dialog, wparam as HDC, pal, extra);
            Some(0)
        }
        WM_LBUTTONDOWN => press(dialog, lparam).then_some(0),
        WM_MOUSEMOVE => drag(dialog, lparam).then_some(0),
        WM_LBUTTONUP => DRAG.take().map(|_| {
            unsafe { ReleaseCapture() };
            0
        }),
        _ => None,
    }
}

pub fn handle(dialog: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, pal: ThemePalette) -> Option<LRESULT> {
    handle_with(dialog, msg, wparam, lparam, pal, |_, _| {})
}

pub fn handle_ctl_color(msg: u32, hdc: HDC, pal: ThemePalette, card_brush: HBRUSH, input_brush: HBRUSH) -> LRESULT {
    let (fill, brush) = if msg == WM_CTLCOLOREDIT { (pal.input_bg, input_brush) } else { (pal.card_bg, card_brush) };
    unsafe {
        SetTextColor(hdc, pal.text);
        SetBkColor(hdc, fill);
    }
    brush as LRESULT
}

#[allow(clippy::too_many_arguments)]
pub fn create(parent: HWND, class: &str, text: &str, style: u32, rc: RECT, id: usize, font: HFONT) -> HWND {
    let (class, text) = (to_wide(class), to_wide(text));
    let hwnd = unsafe {
        CreateWindowExW(
            0, class.as_ptr(), text.as_ptr(), WS_CHILD | WS_VISIBLE | style, rc.left, rc.top, rc.right - rc.left,
            rc.bottom - rc.top, parent, id as HMENU, GetModuleHandleW(ptr::null()), ptr::null(),
        )
    };
    if !font.is_null() {
        unsafe { SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1) };
    }
    hwnd
}

#[allow(clippy::too_many_arguments)]
pub fn make_edit(
    parent: HWND,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: usize,
    multiline: bool,
    font: HFONT,
    dpi: i32,
) -> HWND {
    let s = |px: i32| scale_px(px, dpi);
    let (side, height) = (s(10), s(h));
    let line = line_height(font).clamp(1, height);
    let top = if multiline { s(8).min(height / 4) } else { (height - line) / 2 };
    let inner = if multiline { ((height - top * 2) / line).max(1) * line } else { line };
    let style = if multiline { ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL } else { ES_AUTOHSCROLL } as u32;
    let rc = RECT { left: s(x) + side, top: s(y) + top, right: s(x) + s(w) - side, bottom: s(y) + top + inner };
    let hwnd = create(parent, "EDIT", text, WS_TABSTOP | style, rc, id, font);
    let pads = (side as usize) | ((top as usize) << 16) | (((height - top - inner) as usize) << 32);
    unsafe {
        SendMessageW(hwnd, EM_SETMARGINS, 3, 0);
        SetWindowSubclass(hwnd, Some(field_proc), FIELD_SUBCLASS, pads);
    }
    hwnd
}

pub fn set_cue_banner(hwnd: HWND, text: &str) {
    HINTS.with(|hints| {
        let mut hints = hints.borrow_mut();
        hints.retain(|(known, _)| *known != hwnd as usize);
        hints.push((hwnd as usize, text.to_string()));
    });
    unsafe { InvalidateRect(hwnd, ptr::null(), 1) };
}

pub fn draw_hint(hwnd: HWND, target: HDC, hint: &str, ink: COLORREF, flags: u32) {
    if unsafe { GetWindowTextLengthW(hwnd) } != 0 {
        return;
    }
    let mut hint = to_wide(hint);
    let mut rc = client_of(hwnd);
    unsafe {
        let hdc = if target.is_null() { GetDC(hwnd) } else { target };
        let previous = SelectObject(hdc, SendMessageW(hwnd, WM_GETFONT, 0, 0) as _);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, ink);
        DrawTextW(hdc, hint.as_mut_ptr(), -1, &mut rc, DT_LEFT | DT_NOPREFIX | flags);
        SelectObject(hdc, previous);
        if target.is_null() {
            ReleaseDC(hwnd, hdc);
        }
    }
}

fn invalidate_around(control: HWND) {
    let dialog = unsafe { GetParent(control) };
    let outer = field_box(dialog, control).unwrap_or_else(|| rect_in(dialog, control));
    let reach = RECT { right: outer.right + scale_px(12, window_dpi(dialog)), ..outer };
    unsafe { InvalidateRect(dialog, &reach, 0) };
}

unsafe extern "system" fn field_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
    if msg == WM_NCDESTROY {
        HINTS.with(|hints| hints.borrow_mut().retain(|(known, _)| *known != hwnd as usize));
        unsafe { RemoveWindowSubclass(hwnd, Some(field_proc), FIELD_SUBCLASS) };
        return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    }
    let result = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    let scrolls = matches!(
        msg,
        WM_MOUSEWHEEL | WM_KEYDOWN | WM_CHAR | WM_SETTEXT | WM_VSCROLL | WM_PASTE | WM_CUT | EM_REPLACESEL
        | EM_LINESCROLL
    );
    match msg {
        WM_PAINT | WM_PRINTCLIENT => {
            let hint = HINTS.with(|hints| {
                hints.borrow().iter().find(|(known, _)| *known == hwnd as usize).map(|(_, hint)| hint.clone())
            });
            if let Some(hint) = hint {
                let flags = if is_multiline(hwnd) { DT_TOP | DT_WORDBREAK } else { DT_VCENTER | DT_SINGLELINE };
                let target = if msg == WM_PRINTCLIENT { wp as HDC } else { ptr::null_mut() };
                draw_hint(hwnd, target, &hint, current_palette().subtle_text, flags);
            }
        }
        WM_SETFOCUS | WM_KILLFOCUS => invalidate_around(hwnd),
        _ if scrolls && is_multiline(hwnd) => invalidate_around(hwnd),
        _ => {}
    }
    result
}

#[allow(clippy::too_many_arguments)]
pub fn make_list(parent: HWND, x: i32, y: i32, w: i32, h: i32, id: usize, font: HFONT, dpi: i32) -> HWND {
    let s = |px: i32| scale_px(px, dpi);
    let style = (LBS_NOTIFY | LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_NOINTEGRALHEIGHT) as u32 | WS_TABSTOP;
    let rc = RECT { left: s(x), top: s(y), right: s(x) + s(w), bottom: s(y) + s(h) };
    let hwnd = create(parent, "LISTBOX", "", style, rc, id, font);
    unsafe {
        SendMessageW(hwnd, LB_SETITEMHEIGHT, 0, s(ROW_HEIGHT) as LPARAM);
        SetWindowSubclass(hwnd, Some(list_proc), LIST_SUBCLASS, 0);
    }
    hwnd
}

unsafe extern "system" fn list_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
    if msg == WM_NCDESTROY {
        unsafe { RemoveWindowSubclass(hwnd, Some(list_proc), LIST_SUBCLASS) };
    }
    let result = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    let moved = matches!(
        msg,
        WM_MOUSEWHEEL
            | WM_KEYDOWN
            | WM_LBUTTONDOWN
            | WM_MOUSEMOVE
            | WM_VSCROLL
            | LB_SETTOPINDEX
            | LB_SETCURSEL
            | LB_ADDSTRING
            | LB_RESETCONTENT
    );
    if moved {
        invalidate_around(hwnd);
    }
    result
}
