use std::ptr;

use mskey_core::Config;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, DT_SINGLELINE, DT_VCENTER, EndPaint, HDC, InvalidateRect, PAINTSTRUCT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetFocus, IsWindowEnabled, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, CreateWindowExW, DeferWindowPos, EndDeferWindowPos, GWL_STYLE, GetClientRect, GetParent,
    GetWindowLongW, IsChild, IsWindowVisible, PostMessageW, SWP_HIDEWINDOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW, SetWindowLongW, WM_ENABLE, WM_ERASEBKGND,
    WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCDESTROY, WM_PAINT, WM_SETFOCUS, WM_SETFONT, WM_SETREDRAW, WM_SETTEXT, WS_CHILD, WS_GROUP, WS_TABSTOP,
    WS_VISIBLE, WS_VSCROLL,
};

use super::layout::{
    ID_EMPTY, ID_MODE, ID_NAV, ID_SEARCH, ID_THEME, PART_BUTTON, PART_HEADING, PART_LABEL, PART_MAIN, PART_SEGMENT,
    PART_SUB, Plan, heading_row, row_id, scrolls,
};
use super::model::{
    Choice, Info, Kind, NO_MATCH, Page, ROWS, SEARCH_HINT, THIS_SYSTEM, TRY_HINT, switch_shortcut,
};
use super::paint::{CtlState, paint_combo, paint_ctl};
use super::{Ctl, Fonts, HOT, KEYBOARD, Role, View, WM_SETTINGS_FOCUS, try_field, with_view};
use crate::canvas::Canvas;
use crate::dialog_helpers::{combo_index, read_window_text, reset_combo_items, scale_px, write_window_text};
use crate::dialog_kit::{combo_text, draw_hint};
use crate::platform::to_wide;
use crate::theme::{ThemePalette, apply_combo_theme};

const BS_AUTOCHECKBOX: u32 = 0x3;
const BS_AUTORADIOBUTTON: u32 = 0x9;
const CBS_LIST: u32 = 0x3 | 0x10 | 0x200;
const SS_TEXT: u32 = 0x80 | 0x4000;
const SS_PATH: u32 = 0x80 | 0x8000;
const ES_AUTOHSCROLL: u32 = 0x80;
const BM_GETCHECK: u32 = 0xF0;
const BM_SETCHECK: u32 = 0xF1;
const BM_GETSTATE: u32 = 0xF2;
const BM_SETSTATE: u32 = 0xF3;
const BM_SETSTYLE: u32 = 0xF4;
const BM_SETDONTCLICK: u32 = 0xF8;
const CB_GETCOUNT: u32 = 0x146;
const CB_SETCURSEL: u32 = 0x14E;
const CB_SETITEMHEIGHT: u32 = 0x153;
const CB_GETDROPPEDSTATE: u32 = 0x157;
const EM_SETMARGINS: u32 = 0xD3;
const WM_PRINTCLIENT: u32 = 0x318;
const WM_MOUSELEAVE: u32 = 0x2A3;
const WM_CAPTURECHANGED: u32 = 0x215;
const WM_UPDATEUISTATE: u32 = 0x128;
const KIND_SEARCH: usize = 0;
const KIND_TRY: usize = 1;

struct Maker {
    host: HWND,
    ctls: Vec<Ctl>,
}

impl Maker {
    fn add(&mut self, class: &str, text: &str, style: u32, id: u16, role: Role, row: usize) {
        let (class_name, text) = (to_wide(class), to_wide(text));
        let hwnd = unsafe {
            CreateWindowExW(
                0, class_name.as_ptr(), text.as_ptr(), WS_CHILD | style, 0, 0, 0, 0, self.host,
                id as usize as _, GetModuleHandleW(ptr::null()), ptr::null(),
            )
        };
        if hwnd.is_null() {
            crate::crash::log_error(&format!("cannot create the {role:?} control"));
            return;
        }
        unsafe {
            match class {
                "BUTTON" => SetWindowSubclass(hwnd, Some(button_proc), 1, 0),
                "COMBOBOX" => SetWindowSubclass(hwnd, Some(combo_proc), 1, 0),
                "EDIT" => SetWindowSubclass(hwnd, Some(edit_proc), 1, if role == Role::Try { KIND_TRY } else { KIND_SEARCH }),
                _ => 0,
            };
        }
        self.ctls.push(Ctl { id, hwnd, role, row });
    }

    fn field(&mut self, name: &str, id: u16, role: Role, row: usize) {
        let (class, name) = (to_wide("STATIC"), to_wide(name));
        unsafe {
            CreateWindowExW(
                0, class.as_ptr(), name.as_ptr(), WS_CHILD, 0, 0, 0, 0, self.host, ptr::null_mut(),
                GetModuleHandleW(ptr::null()), ptr::null(),
            );
        }
        self.add("EDIT", "", ES_AUTOHSCROLL | WS_TABSTOP | WS_GROUP, id, role, row);
    }

    fn button(&mut self, text: &str, id: u16, role: Role, row: usize) {
        self.add("BUTTON", text, WS_TABSTOP | WS_GROUP, id, role, row);
    }

    fn radios(&mut self, labels: &[String], first: u16, role: impl Fn(usize) -> Role, row: usize) {
        for (at, label) in labels.iter().enumerate() {
            let lead = if at == 0 { WS_GROUP | WS_TABSTOP } else { 0 };
            self.add("BUTTON", label, BS_AUTORADIOBUTTON | lead, first + at as u16, role(at), row);
        }
    }

    fn label(&mut self, text: &str, id: u16, role: Role, row: usize) {
        let style = if ROWS.get(row).is_some_and(|found| found.kind == Kind::Plain(Info::Sync)) && role == Role::Sub {
            SS_PATH
        } else {
            SS_TEXT
        };
        self.add("STATIC", text, style | WS_GROUP, id, role, row);
    }

    fn row(&mut self, idx: usize) {
        let row = &ROWS[idx];
        let main = row_id(idx, PART_MAIN);
        match row.kind {
            Kind::Toggle(toggle) => {
                self.add("BUTTON", row.label, BS_AUTOCHECKBOX | WS_TABSTOP | WS_GROUP, main, Role::Switch(toggle), idx);
                return;
            }
            Kind::Try => {
                self.field(row.label, main, Role::Try, idx);
                return;
            }
            Kind::Segments => {
                let labels = Choice::Method.options(&Config::default());
                self.radios(&labels, row_id(idx, PART_SEGMENT), Role::Segment, idx);
                return;
            }
            _ => {}
        }
        self.label(row.label, row_id(idx, PART_LABEL), Role::Label, idx);
        let dynamic = matches!(row.kind, Kind::Plain(Info::SaveError | Info::Dictionary | Info::Sync | Info::Version));
        if dynamic || !row.sub.is_empty() {
            self.label(row.sub, row_id(idx, PART_SUB), Role::Sub, idx);
        }
        match row.kind {
            Kind::Choice(choice) => {
                self.add("COMBOBOX", "", CBS_LIST | WS_VSCROLL | WS_TABSTOP | WS_GROUP, main, Role::Combo(choice), idx);
            }
            Kind::Keys(action) => self.button("", main, Role::Keys(action), idx),
            Kind::Macro(slot) => self.button("", main, Role::MacroDelete(slot), idx),
            _ => {}
        }
        for (at, cmd) in row.buttons.iter().enumerate() {
            self.button(cmd.label(), row_id(idx, PART_BUTTON + at as u16), Role::Button(*cmd), idx);
        }
    }
}

pub fn create_all(host: HWND) -> Vec<Ctl> {
    let mut maker = Maker { host, ctls: Vec::new() };
    let none = usize::MAX;
    maker.button("", ID_MODE, Role::Mode, none);
    maker.field(SEARCH_HINT, ID_SEARCH, Role::Search, none);
    let pages: Vec<String> = Page::ALL.iter().map(|page| page.title().to_string()).collect();
    maker.radios(&pages, ID_NAV, |at| Role::Nav(Page::ALL[at]), none);
    maker.button("", ID_THEME, Role::Theme, none);
    maker.add("STATIC", NO_MATCH, SS_TEXT | WS_GROUP, ID_EMPTY, Role::Empty, none);
    let mut headings = Vec::new();
    for (idx, row) in ROWS.iter().enumerate() {
        if row.systems & THIS_SYSTEM == 0 {
            continue;
        }
        let heading = heading_row(idx);
        if !row.group.is_empty() && !headings.contains(&heading) {
            headings.push(heading);
            maker.label(row.group, row_id(heading, PART_HEADING), Role::Heading, heading);
        }
        maker.row(idx);
    }
    maker.ctls
}

pub fn set_fonts(ctls: &[Ctl], fonts: &Fonts, dpi: i32) {
    for ctl in ctls {
        let font = match ctl.role {
            Role::Heading => fonts.heading,
            Role::Sub => fonts.small,
            Role::Try => fonts.big,
            Role::Label | Role::Empty | Role::Search | Role::Combo(_) => fonts.text,
            _ => continue,
        };
        unsafe {
            SendMessageW(ctl.hwnd, WM_SETFONT, font as WPARAM, 0);
            match ctl.role {
                Role::Combo(_) => {
                    SendMessageW(ctl.hwnd, CB_SETITEMHEIGHT, usize::MAX, (scale_px(32, dpi) - 6) as LPARAM);
                    SendMessageW(ctl.hwnd, CB_SETITEMHEIGHT, 0, scale_px(32, dpi) as LPARAM);
                }
                Role::Search | Role::Try => {
                    SendMessageW(ctl.hwnd, EM_SETMARGINS, 3, 0);
                }
                _ => {}
            }
        }
    }
}

pub fn retheme(ctls: &[Ctl], pal: ThemePalette) {
    for ctl in ctls.iter().filter(|ctl| matches!(ctl.role, Role::Combo(_))) {
        apply_combo_theme(ctl.hwnd, pal.dark);
    }
}

fn set_text(hwnd: HWND, text: &str) {
    if read_window_text(hwnd) != text {
        write_window_text(hwnd, text);
    }
}

fn set_check(hwnd: HWND, on: bool) {
    let shown = unsafe { SendMessageW(hwnd, BM_GETCHECK, 0, 0) } == 1;
    if shown != on {
        unsafe { SendMessageW(hwnd, BM_SETCHECK, usize::from(on), 0) };
    }
}

pub fn combo_items(hwnd: HWND) -> Vec<String> {
    let count = unsafe { SendMessageW(hwnd, CB_GETCOUNT, 0, 0) }.max(0) as usize;
    (0..count).map(|at| combo_text(hwnd, at)).collect()
}

fn fill_combo(hwnd: HWND, items: &[String], selected: usize) {
    if combo_items(hwnd) != items {
        reset_combo_items(hwnd, items, selected);
    } else if combo_index(hwnd) != selected {
        unsafe { SendMessageW(hwnd, CB_SETCURSEL, selected, 0) };
    }
}

fn set_tab_stop(hwnd: HWND, on: bool) {
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    let wanted = if on { style | WS_TABSTOP } else { style & !WS_TABSTOP };
    if wanted != style {
        unsafe { SetWindowLongW(hwnd, GWL_STYLE, wanted as i32) };
    }
}

pub fn sync_nav() {
    let Some((ctls, page, searching)) = with_view(|view| (view.ctls.clone(), view.page, view.searching())) else {
        return;
    };
    for ctl in ctls.iter() {
        if let Role::Nav(shown) = ctl.role {
            set_check(ctl.hwnd, shown == page && !searching);
            set_tab_stop(ctl.hwnd, shown == page);
        }
    }
}

pub fn sync_values() {
    sync_nav();
    let Some((ctls, cfg, vietnamese, dark)) =
        with_view(|view| (view.ctls.clone(), view.cfg.clone(), view.vietnamese, view.pal.dark))
    else {
        return;
    };
    for ctl in ctls.iter() {
        match ctl.role {
            Role::Switch(toggle) => set_check(ctl.hwnd, toggle.get(&cfg)),
            Role::Segment(at) => set_check(ctl.hwnd, Choice::Method.selected(&cfg) == at),
            Role::Combo(choice) => fill_combo(ctl.hwnd, &choice.options(&cfg), choice.selected(&cfg)),
            Role::Mode => {
                let mode = if vietnamese { "Tiếng Việt" } else { "Tiếng Anh" };
                set_text(ctl.hwnd, &format!("{mode}, {}", switch_shortcut(&cfg)));
            }
            Role::Theme => set_text(ctl.hwnd, if dark { "Giao diện sáng" } else { "Giao diện tối" }),
            _ => {}
        }
    }
}

pub fn apply(host: HWND, ctls: &[Ctl], plan: &Plan, scroll: i32, dpi: i32) {
    for (id, text) in &plan.texts {
        if let Some(ctl) = ctls.iter().find(|ctl| ctl.id == *id) {
            set_text(ctl.hwnd, text);
        }
    }
    let focus = unsafe { GetFocus() };
    unsafe {
        let mut batch = BeginDeferWindowPos(ctls.len() as i32);
        for ctl in ctls {
            if batch.is_null() {
                break;
            }
            let quiet = SWP_NOZORDER | SWP_NOACTIVATE;
            batch = match plan.place_of(ctl.id) {
                Some(rc) => {
                    let top = rc.top - if scrolls(ctl.id) { scroll } else { 0 };
                    let drop = if matches!(ctl.role, Role::Combo(_)) { scale_px(260, dpi) } else { 0 };
                    let (width, height) = (rc.right - rc.left, rc.bottom - rc.top + drop);
                    DeferWindowPos(batch, ctl.hwnd, ptr::null_mut(), rc.left, top, width, height, quiet | SWP_SHOWWINDOW)
                }
                None => DeferWindowPos(
                    batch, ctl.hwnd, ptr::null_mut(), 0, 0, 0, 0, quiet | SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE,
                ),
            };
        }
        if !batch.is_null() {
            EndDeferWindowPos(batch);
        }
    }
    let lost = !focus.is_null() && unsafe { IsChild(host, focus) != 0 && IsWindowVisible(focus) == 0 };
    if lost {
        let selected = ctls.iter().find(|ctl| {
            matches!(ctl.role, Role::Nav(_)) && unsafe { SendMessageW(ctl.hwnd, BM_GETCHECK, 0, 0) } == 1
        });
        let fallback = selected.or_else(|| ctls.iter().find(|ctl| ctl.role == Role::Search));
        if let Some(ctl) = fallback {
            focus_quietly(ctl.hwnd);
        }
    }
}

pub fn focus_quietly(hwnd: HWND) {
    unsafe {
        SendMessageW(hwnd, BM_SETDONTCLICK, 1, 0);
        SetFocus(hwnd);
        SendMessageW(hwnd, BM_SETDONTCLICK, 0, 0);
    }
}

fn draw(hwnd: HWND, target: HDC, paint: impl FnOnce(&View, &mut Canvas)) {
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(hwnd, &mut rc) };
    let Some(mut canvas) = Canvas::new(rc.right, rc.bottom) else {
        return;
    };
    if with_view(|view| paint(view, &mut canvas)).is_some() {
        canvas.present(target, 0, 0);
    }
}

fn paint_message(hwnd: HWND, msg: u32, wp: WPARAM, paint: impl FnOnce(&View, &mut Canvas)) {
    if msg == WM_PAINT && wp == 0 {
        let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
        let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
        draw(hwnd, hdc, paint);
        unsafe { EndPaint(hwnd, &ps) };
    } else {
        draw(hwnd, wp as HDC, paint);
    }
}

fn invalidate(hwnd: HWND) {
    unsafe { InvalidateRect(hwnd, ptr::null(), 0) };
}

fn track_hover(hwnd: HWND, msg: u32) {
    if msg == WM_MOUSEMOVE && HOT.get() != hwnd {
        let previous = HOT.replace(hwnd);
        let mut track = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        unsafe { TrackMouseEvent(&mut track) };
        if !previous.is_null() {
            invalidate(previous);
        }
        invalidate(hwnd);
    } else if msg == WM_MOUSELEAVE && HOT.get() == hwnd {
        HOT.set(ptr::null_mut());
        invalidate(hwnd);
    }
}

fn is_shown(hwnd: HWND) -> bool {
    unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_VISIBLE != 0 }
}

fn announce_focus(hwnd: HWND) {
    unsafe { PostMessageW(GetParent(hwnd), WM_SETTINGS_FOCUS, hwnd as WPARAM, 0) };
}

fn button_state(hwnd: HWND, shown: Option<&str>) -> CtlState {
    let state = unsafe { SendMessageW(hwnd, BM_GETSTATE, 0, 0) } as u32;
    CtlState {
        pushed: state & 0x4 != 0,
        focused: state & 0x8 != 0 && KEYBOARD.get(),
        checked: state & 0x3 == 1,
        hot: HOT.get() == hwnd,
        enabled: unsafe { IsWindowEnabled(hwnd) } != 0,
        text: shown.map_or_else(|| read_window_text(hwnd), str::to_string),
    }
}

fn without_native_drawing(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if !is_shown(hwnd) {
        return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    }
    unsafe {
        DefSubclassProc(hwnd, WM_SETREDRAW, 0, 0);
        let result = DefSubclassProc(hwnd, msg, wp, lp);
        DefSubclassProc(hwnd, WM_SETREDRAW, 1, 0);
        invalidate(hwnd);
        result
    }
}

unsafe extern "system" fn button_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT | WM_PRINTCLIENT => {
            paint_message(hwnd, msg, wp, |view, canvas| {
                if let Some(ctl) = view.ctls.iter().find(|ctl| ctl.hwnd == hwnd) {
                    paint_ctl(view, ctl, canvas, &button_state(hwnd, view.plan.shown_of(ctl.id)));
                }
            });
            return 0;
        }
        WM_MOUSEWHEEL => return unsafe { SendMessageW(GetParent(hwnd), msg, wp, lp) },
        WM_NCDESTROY => unsafe {
            RemoveWindowSubclass(hwnd, Some(button_proc), 1);
        },
        WM_MOUSEMOVE | WM_MOUSELEAVE => track_hover(hwnd, msg),
        WM_SETFOCUS => {
            announce_focus(hwnd);
            if with_view(|view| view.searching() && view.is_nav(hwnd)) == Some(true) {
                unsafe { SendMessageW(hwnd, BM_SETDONTCLICK, 1, 0) };
                let result = without_native_drawing(hwnd, msg, wp, lp);
                unsafe { SendMessageW(hwnd, BM_SETDONTCLICK, 0, 0) };
                return result;
            }
        }
        WM_LBUTTONDOWN if unsafe { GetFocus() } != hwnd => unsafe {
            SetFocus(hwnd);
        },
        _ => {}
    }
    let draws = matches!(
        msg,
        WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_LBUTTONDBLCLK
            | WM_KEYDOWN
            | WM_KEYUP
            | WM_SETFOCUS
            | WM_KILLFOCUS
            | WM_ENABLE
            | WM_SETTEXT
            | BM_SETSTATE
            | BM_SETCHECK
            | BM_SETSTYLE
            | WM_CAPTURECHANGED
            | WM_UPDATEUISTATE
    ) || (msg == WM_MOUSEMOVE && unsafe { GetCapture() } == hwnd);
    if draws { without_native_drawing(hwnd, msg, wp, lp) } else { unsafe { DefSubclassProc(hwnd, msg, wp, lp) } }
}

unsafe extern "system" fn combo_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT | WM_PRINTCLIENT => {
            let text = combo_text(hwnd, combo_index(hwnd));
            let focused = unsafe { GetFocus() } == hwnd && KEYBOARD.get();
            let hot = HOT.get() == hwnd;
            paint_message(hwnd, msg, wp, |view, canvas| paint_combo(view, canvas, &text, focused, hot));
            return 0;
        }
        WM_MOUSEWHEEL if unsafe { SendMessageW(hwnd, CB_GETDROPPEDSTATE, 0, 0) } == 0 => {
            return unsafe { SendMessageW(GetParent(hwnd), msg, wp, lp) };
        }
        WM_NCDESTROY => unsafe {
            RemoveWindowSubclass(hwnd, Some(combo_proc), 1);
        },
        WM_MOUSEMOVE | WM_MOUSELEAVE => track_hover(hwnd, msg),
        WM_SETFOCUS => announce_focus(hwnd),
        _ => {}
    }
    let result = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    if matches!(
        msg,
        WM_SETFOCUS | WM_KILLFOCUS | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_KEYDOWN | WM_KEYUP | WM_ENABLE | CB_SETCURSEL
    ) {
        invalidate(hwnd);
    }
    result
}

fn placeholder(hwnd: HWND, target: HDC, kind: usize) {
    if let Some(ink) = with_view(|view| view.pal.subtle_text) {
        let hint = if kind == KIND_TRY { TRY_HINT } else { SEARCH_HINT };
        draw_hint(hwnd, target, hint, ink, DT_VCENTER | DT_SINGLELINE);
    }
}

unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, kind: usize) -> LRESULT {
    if kind == KIND_TRY
        && let Some(handled) = try_field::filter(hwnd, msg, wp, lp)
    {
        return handled;
    }
    match msg {
        WM_MOUSEWHEEL => return unsafe { SendMessageW(GetParent(hwnd), msg, wp, lp) },
        WM_PAINT | WM_PRINTCLIENT => {
            let result = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
            placeholder(hwnd, wp as HDC, kind);
            return result;
        }
        WM_NCDESTROY => unsafe {
            RemoveWindowSubclass(hwnd, Some(edit_proc), 1);
        },
        _ => {}
    }
    let result = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    if msg == WM_SETFOCUS && kind == KIND_TRY {
        try_field::show_accent_caret(hwnd);
    }
    result
}
