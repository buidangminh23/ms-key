use std::cell::Cell;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, HBRUSH, HDC, InvalidateRect, PAINTSTRUCT, SetBkColor, SetTextColor,
};
use windows_sys::Win32::UI::Controls::DRAWITEMSTRUCT;
use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_LBUTTON, VK_MENU, VK_NEXT, VK_PRIOR,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetWindowLongW, IDCANCEL, IDOK, IsChild, IsWindowVisible, MINMAXINFO, MSG, PostMessageW,
    SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetWindowPos, WM_ACTIVATE, WM_COMMAND, WM_CTLCOLOREDIT,
    WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DPICHANGED, WM_DRAWITEM, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_SETFOCUS, WM_SIZE,
};

use super::controls::{combo_items, focus_quietly};
use super::model::Page;
use super::paint::{paint_combo_item, paint_host, thumb};
use super::{
    KEYBOARD, MIN_SIZE, Role, View, WM_SETTINGS_CMD, WM_SETTINGS_FOCUS, actions, client_size, is_host, open_page,
    relayout, redraw, reveal, scroll_to, search_changed, set_dpi, try_field, with_view, with_view_mut,
};
use crate::canvas::Canvas;
use crate::dialog_helpers::read_window_text;

const WM_PRINTCLIENT: u32 = 0x318;
const BM_CLICK: u32 = 0xF5;
const BN_CLICKED: u16 = 0;
const CBN_SELCHANGE: u16 = 1;
const CBN_SETFOCUS: u16 = 3;
const EN_SETFOCUS: u16 = 0x100;
const EN_KILLFOCUS: u16 = 0x200;
const EN_CHANGE: u16 = 0x300;
const ODT_COMBOBOX: u32 = 3;
const ODS_SELECTED: u32 = 0x1;
const ODS_COMBOBOXEDIT: u32 = 0x1000;
const KEY_F: usize = 0x46;

thread_local! {
    static LAST_FOCUS: Cell<HWND> = const { Cell::new(ptr::null_mut()) };
}

fn paint(host: HWND, target: HDC) {
    let (width, height) = client_size(host);
    let Some(mut canvas) = Canvas::new(width, height) else {
        return;
    };
    let focus = unsafe { GetFocus() };
    if with_view(|view| paint_host(view, &mut canvas, focus)).is_some() {
        canvas.present(target, 0, 0);
    }
}

fn colors(msg: u32, hdc: HDC, control: HWND) -> Option<LRESULT> {
    with_view(|view| {
        let role = view.ctls.iter().find(|ctl| ctl.hwnd == control).map(|ctl| ctl.role);
        let (ink, fill, brush): (_, _, HBRUSH) = match (msg, role) {
            (WM_CTLCOLORLISTBOX, _) => (view.pal.text, view.pal.card_bg, view.brushes.card),
            (_, Some(Role::Heading)) => (view.pal.subtle_text, view.pal.window_bg, view.brushes.window),
            (_, Some(Role::Sub | Role::Empty)) => (view.pal.subtle_text, view.pal.card_bg, view.brushes.card),
            (_, Some(Role::Try)) => (view.pal.text, view.pal.input_bg, view.brushes.input),
            _ => (view.pal.text, view.pal.card_bg, view.brushes.card),
        };
        unsafe {
            SetTextColor(hdc, ink);
            SetBkColor(hdc, fill);
        }
        brush as LRESULT
    })
}

fn draw_item(item: &DRAWITEMSTRUCT) -> Option<LRESULT> {
    if item.CtlType != ODT_COMBOBOX {
        return None;
    }
    if item.itemState & ODS_COMBOBOXEDIT != 0 || item.itemID == u32::MAX {
        return Some(1);
    }
    let text = combo_items(item.hwndItem).into_iter().nth(item.itemID as usize).unwrap_or_default();
    let rc = item.rcItem;
    let mut canvas = Canvas::new(rc.right - rc.left, rc.bottom - rc.top)?;
    with_view(|view| paint_combo_item(view, &mut canvas, &text, item.itemState & ODS_SELECTED != 0))?;
    canvas.present(item.hDC, rc.left, rc.top);
    Some(1)
}

fn min_track(host: HWND, info: &mut MINMAXINFO) {
    let Some(dpi) = with_view(|view| view.dpi) else {
        return;
    };
    let scale = |px: i32| crate::dialog_helpers::scale_px(px, dpi);
    let mut rc = RECT { left: 0, top: 0, right: scale(MIN_SIZE.0), bottom: scale(MIN_SIZE.1) };
    unsafe {
        let style = GetWindowLongW(host, GWL_STYLE) as u32;
        let extended = GetWindowLongW(host, GWL_EXSTYLE) as u32;
        AdjustWindowRectExForDpi(&mut rc, style, 0, extended, dpi as u32);
    }
    info.ptMinTrackSize = POINT { x: rc.right - rc.left, y: rc.bottom - rc.top };
}

fn role_of(control: HWND) -> Option<Role> {
    with_view(|view| view.ctls.iter().find(|ctl| ctl.hwnd == control).map(|ctl| ctl.role)).flatten()
}

fn enter(host: HWND) {
    let focus = unsafe { GetFocus() };
    let clicks = matches!(
        role_of(focus),
        Some(
            Role::Switch(_)
                | Role::Nav(_)
                | Role::Segment(_)
                | Role::Mode
                | Role::Theme
                | Role::Keys(_)
                | Role::MacroDelete(_)
                | Role::Button(_)
        )
    );
    if unsafe { IsChild(host, focus) } != 0 && clicks {
        unsafe { SendMessageW(focus, BM_CLICK, 0, 0) };
    }
}

fn escape(host: HWND) {
    let focus = unsafe { GetFocus() };
    if role_of(focus) == Some(Role::Try) && try_field::escape(focus) {
        return;
    }
    let searching = with_view(|view| (!view.query.is_empty()).then_some(view.page)).flatten();
    if let Some(page) = searching {
        open_page(host, page);
    }
}

fn command(host: HWND, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let (id, code) = ((wp & 0xFFFF) as u16, ((wp >> 16) & 0xFFFF) as u16);
    if lp == 0 {
        match i32::from(id) {
            IDOK => enter(host),
            IDCANCEL => escape(host),
            _ => return None,
        }
        return Some(0);
    }
    let ctl = with_view(|view| view.ctl(id)).flatten().filter(|ctl| ctl.hwnd == lp as HWND)?;
    let post = |message: u32, wparam: WPARAM, lparam: LPARAM| unsafe {
        PostMessageW(host, message, wparam, lparam);
    };
    match (ctl.role, code) {
        (Role::Search, EN_CHANGE) => search_changed(host, read_window_text(ctl.hwnd)),
        (Role::Search | Role::Try, EN_SETFOCUS | EN_KILLFOCUS) => {
            if ctl.role == Role::Try {
                try_field::focus_changed(host, code == EN_SETFOCUS);
            }
            if code == EN_SETFOCUS {
                post(WM_SETTINGS_FOCUS, ctl.hwnd as WPARAM, 0);
            }
            unsafe { InvalidateRect(host, ptr::null(), 0) };
        }
        (Role::Search | Role::Try, _) => {}
        (Role::Combo(_), CBN_SELCHANGE) => post(WM_SETTINGS_CMD, id as WPARAM, code as LPARAM),
        (Role::Combo(_), CBN_SETFOCUS) => post(WM_SETTINGS_FOCUS, ctl.hwnd as WPARAM, 0),
        (Role::Combo(_), _) => {}
        (_, BN_CLICKED) => post(WM_SETTINGS_CMD, id as WPARAM, 0),
        _ => {}
    }
    Some(0)
}

fn point(lp: LPARAM) -> (i32, i32) {
    ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32)
}

fn gutter(view: &View, width: i32, height: i32, x: i32) -> Option<RECT> {
    thumb(view, width, height).filter(|_| x >= width - view.s(16))
}

fn press(host: HWND, lp: LPARAM) -> bool {
    let ((x, y), (width, height)) = (point(lp), client_size(host));
    let Some(Some((rc, scroll))) = with_view(|view| gutter(view, width, height, x).map(|rc| (rc, view.scroll))) else {
        return false;
    };
    if y < rc.top {
        scroll_to(host, scroll - height);
    } else if y >= rc.bottom {
        scroll_to(host, scroll + height);
    } else {
        with_view_mut(|view| view.drag = Some((y, scroll)));
        unsafe { SetCapture(host) };
    }
    true
}

fn drag(host: HWND, lp: LPARAM) -> bool {
    let ((_, y), (width, height)) = (point(lp), client_size(host));
    let wanted = with_view(|view| {
        let (from, start) = view.drag?;
        let rc = thumb(view, width, height)?;
        let travel = (height - view.s(16) - (rc.bottom - rc.top)).max(1);
        Some(start + (y - from) * (view.plan.height - height) / travel)
    });
    match wanted {
        Some(Some(wanted)) => {
            scroll_to(host, wanted);
            true
        }
        _ => false,
    }
}

fn other_page(control: HWND, page: Page) -> bool {
    matches!(role_of(control), Some(Role::Nav(other)) if other != page)
}

pub fn follow_page(page: Page) {
    let Some(nav) = with_view(|view| view.ctl_of(Role::Nav(page)).map(|ctl| ctl.hwnd)).flatten() else {
        return;
    };
    if other_page(LAST_FOCUS.get(), page) {
        LAST_FOCUS.set(nav);
    }
    if other_page(unsafe { GetFocus() }, page) {
        focus_quietly(nav);
    }
}

fn restore_focus(host: HWND) {
    let Some((page, nav)) = with_view(|view| (view.page, view.ctl_of(Role::Nav(view.page)).map(|ctl| ctl.hwnd))) else {
        return;
    };
    let last = LAST_FOCUS.get();
    let usable = !last.is_null()
        && unsafe { IsChild(host, last) != 0 && IsWindowVisible(last) != 0 }
        && !other_page(last, page);
    if let Some(target) = if usable { Some(last) } else { nav } {
        focus_quietly(target);
    }
}

fn dpi_changed(host: HWND, dpi: i32, suggested: &RECT) {
    set_dpi(host, dpi);
    let (width, height) = (suggested.right - suggested.left, suggested.bottom - suggested.top);
    let flags = SWP_NOZORDER | SWP_NOACTIVATE;
    unsafe { SetWindowPos(host, ptr::null_mut(), suggested.left, suggested.top, width, height, flags) };
}

pub fn handle_message(host: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if !is_host(host) {
        return None;
    }
    match msg {
        WM_ERASEBKGND => Some(1),
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(host, &mut ps) };
            paint(host, hdc);
            unsafe { EndPaint(host, &ps) };
            Some(0)
        }
        WM_PRINTCLIENT => {
            paint(host, wp as HDC);
            Some(0)
        }
        WM_SIZE => {
            relayout(host);
            redraw(host);
            Some(0)
        }
        WM_GETMINMAXINFO if lp != 0 => {
            min_track(host, unsafe { &mut *(lp as *mut MINMAXINFO) });
            Some(0)
        }
        WM_MOUSEWHEEL => {
            let notches = ((wp >> 16) & 0xFFFF) as i16 as i32;
            if let Some((scroll, step)) = with_view(|view| (view.scroll, view.s(88))) {
                scroll_to(host, scroll - notches * step / 120);
            }
            Some(0)
        }
        WM_LBUTTONDOWN => press(host, lp).then_some(0),
        WM_MOUSEMOVE => drag(host, lp).then_some(0),
        WM_LBUTTONUP => with_view_mut(|view| view.drag.take()).flatten().map(|_| {
            unsafe { ReleaseCapture() };
            0
        }),
        WM_COMMAND => command(host, wp, lp),
        WM_SETTINGS_CMD => {
            actions::perform(host, wp as u16, lp as u16);
            Some(0)
        }
        WM_SETTINGS_FOCUS => {
            if KEYBOARD.get() && unsafe { GetKeyState(i32::from(VK_LBUTTON)) } >= 0 {
                reveal(host, wp as HWND);
            }
            Some(0)
        }
        WM_DPICHANGED if lp != 0 => {
            dpi_changed(host, (wp & 0xFFFF) as i32, unsafe { &*(lp as *const RECT) });
            Some(0)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => colors(msg, wp as HDC, lp as HWND),
        WM_DRAWITEM if lp != 0 => draw_item(unsafe { &*(lp as *const DRAWITEMSTRUCT) }),
        WM_ACTIVATE => {
            let focus = unsafe { GetFocus() };
            if wp & 0xFFFF == 0 && unsafe { IsChild(host, focus) } != 0 {
                LAST_FOCUS.set(focus);
            }
            None
        }
        WM_SETFOCUS => {
            restore_focus(host);
            Some(0)
        }
        _ => None,
    }
}

fn show_focus(shown: bool) {
    if KEYBOARD.replace(shown) != shown {
        let focus = unsafe { GetFocus() };
        if !focus.is_null() {
            unsafe { InvalidateRect(focus, ptr::null(), 0) };
        }
    }
}

pub fn pre_translate(host: HWND, msg: &MSG) -> bool {
    if !is_host(host) || (msg.hwnd != host && unsafe { IsChild(host, msg.hwnd) } == 0) {
        return false;
    }
    match msg.message {
        WM_LBUTTONDOWN => show_focus(false),
        WM_KEYDOWN => {
            show_focus(true);
            let held = |key: u16| unsafe { GetKeyState(i32::from(key)) } < 0;
            if msg.wParam == KEY_F && held(VK_CONTROL) && !held(VK_MENU) {
                super::focus_search(host);
                return true;
            }
            let pages = matches!(msg.wParam as u16, VK_PRIOR | VK_NEXT);
            let typing = matches!(role_of(msg.hwnd), Some(Role::Combo(_) | Role::Search | Role::Try));
            if pages && !typing {
                let (_, height) = client_size(host);
                let step = if msg.wParam as u16 == VK_NEXT { height } else { -height };
                if let Some((scroll, overlap)) = with_view(|view| (view.scroll, view.s(48))) {
                    scroll_to(host, scroll + step - step.signum() * overlap);
                }
                return true;
            }
        }
        _ => {}
    }
    false
}
