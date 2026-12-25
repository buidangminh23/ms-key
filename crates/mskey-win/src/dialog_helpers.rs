use std::ptr;

use mskey_core::HotkeyCombo;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HBRUSH, HFONT, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow,
    RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RedrawWindow, SetBkColor, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    DRAWITEMSTRUCT, ODS_SELECTED, ODT_BUTTON, ODT_COMBOBOX,
};
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, IsWindowEnabled, SetFocus,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BN_CLICKED, BS_OWNERDRAW, CBS_DROPDOWNLIST, CBS_HASSTRINGS, CBS_OWNERDRAWFIXED, CB_ADDSTRING, CB_GETCURSEL,
    CB_GETLBTEXT, CB_GETLBTEXTLEN, CB_RESETCONTENT, CB_SETCURSEL, CB_SETITEMHEIGHT, CreateWindowExW,
    DLGC_BUTTON, DispatchMessageW, ES_AUTOHSCROLL, ES_MULTILINE, ES_WANTRETURN, GW_OWNER, GetDlgCtrlID,
    GetLastActivePopup, GetMessageW, GetNextDlgTabItem, GetWindow, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, HMENU, IDCANCEL, IDOK, IsChild, IsDialogMessageW, IsIconic, IsWindow,
    IsWindowVisible, MSG, PostQuitMessage, RegisterClassExW, SW_SHOW, SWP_HIDEWINDOW,
    SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetWindowPos, SetWindowTextW,
    ShowWindow, TranslateMessage, WINDOWPOS, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT,
    WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_GETDLGCODE, WM_NCDESTROY, WM_SETFONT, WM_SHOWWINDOW,
    WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_EX_DLGMODALFRAME, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL,
};

use crate::platform::to_wide;
use crate::state::with_state;
use crate::theme::{
    ThemePalette, apply_combo_theme, apply_dwm_dark_titlebar, accent_ink, arrow_cursor, draw_item_focus, draw_owner_button, fill_solid,
    palette_for,
};

pub fn scale_px(px: i32, dpi: i32) -> i32 {
    (px * dpi + 48) / 96
}

pub fn window_dpi(hwnd: HWND) -> i32 {
    let d = unsafe { GetDpiForWindow(hwnd) };
    if d == 0 { 96 } else { d as i32 }
}

pub fn register_tool_class(
    class_name: &str,
    wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) {
    let hinst = unsafe { GetModuleHandleW(ptr::null()) };
    let cname = to_wide(class_name);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0x0003,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: crate::tray::app_icon(32),
        hCursor: arrow_cursor(),
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: cname.as_ptr(),
        hIconSm: crate::tray::app_icon(16),
    };
    unsafe {
        RegisterClassExW(&wc);
    }
}

const MODAL_STYLE: u32 = WS_POPUP | WS_CAPTION | WS_SYSMENU;
const MODAL_EX_STYLE: u32 = WS_EX_DLGMODALFRAME;

fn modal_frame_size(client_w: i32, client_h: i32, dpi: i32) -> (i32, i32) {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: scale_px(client_w, dpi),
        bottom: scale_px(client_h, dpi),
    };
    unsafe {
        AdjustWindowRectExForDpi(&mut rc, MODAL_STYLE, 0, MODAL_EX_STYLE, dpi as u32);
    }
    (rc.right - rc.left, rc.bottom - rc.top)
}

fn centered_origin(anchor: &RECT, work: &RECT, width: i32, height: i32) -> (i32, i32) {
    let place = |from: i32, to: i32, first: i32, last: i32, size: i32| {
        ((from + to - size) / 2).min(last - size).max(first)
    };
    (
        place(anchor.left, anchor.right, work.left, work.right, width),
        place(anchor.top, anchor.bottom, work.top, work.bottom, height),
    )
}

fn modal_origin(parent: HWND, width: i32, height: i32) -> (i32, i32) {
    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let mut anchor: RECT = unsafe { std::mem::zeroed() };
    unsafe {
        GetMonitorInfoW(MonitorFromWindow(parent, MONITOR_DEFAULTTOPRIMARY), &mut info);
        let on_screen = !parent.is_null() && IsWindowVisible(parent) != 0 && IsIconic(parent) == 0;
        if !on_screen || GetWindowRect(parent, &mut anchor) == 0 {
            anchor = info.rcWork;
        }
    }
    centered_origin(&anchor, &info.rcWork, width, height)
}

fn show_open_modal(parent: HWND) -> bool {
    let blocked = !parent.is_null() && unsafe { IsWindow(parent) != 0 && IsWindowEnabled(parent) == 0 };
    if blocked {
        unsafe {
            SetForegroundWindow(GetLastActivePopup(parent));
        }
    }
    blocked
}

pub fn repaint(hwnd: HWND) {
    unsafe {
        RedrawWindow(hwnd, ptr::null(), ptr::null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN);
    }
}

pub fn repaint_open_dialogs(owner: HWND) {
    let mut dialog = unsafe { GetLastActivePopup(owner) };
    while !dialog.is_null() && dialog != owner {
        repaint(dialog);
        dialog = unsafe { GetWindow(dialog, GW_OWNER) };
    }
}

pub fn create_modal_window(
    parent: HWND,
    class_name: &str,
    title: &str,
    client_w: i32,
    client_h: i32,
) -> HWND {
    if show_open_modal(parent) {
        return ptr::null_mut();
    }
    let hinst = unsafe { GetModuleHandleW(ptr::null()) };
    let cname = to_wide(class_name);
    let wtitle = to_wide(title);
    let dpi = if parent.is_null() { 96 } else { window_dpi(parent) };
    let (width, height) = modal_frame_size(client_w, client_h, dpi);
    let (x, y) = modal_origin(parent, width, height);
    let hwnd = unsafe {
        CreateWindowExW(
            MODAL_EX_STYLE,
            cname.as_ptr(),
            wtitle.as_ptr(),
            MODAL_STYLE,
            x,
            y,
            width,
            height,
            parent,
            ptr::null_mut(),
            hinst,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        crate::crash::log_error(&format!("cannot create the {class_name} window"));
        return hwnd;
    }
    let laid_out_dpi = window_dpi(hwnd);
    if laid_out_dpi != dpi {
        let (width, height) = modal_frame_size(client_w, client_h, laid_out_dpi);
        let (x, y) = modal_origin(parent, width, height);
        unsafe {
            SetWindowPos(hwnd, ptr::null_mut(), x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
    apply_dwm_dark_titlebar(hwnd, current_palette().dark);
    hwnd
}

pub fn clicked_id(wparam: WPARAM) -> Option<usize> {
    ((wparam >> 16) & 0xFFFF == BN_CLICKED as usize).then_some(wparam & 0xFFFF)
}

fn focused_button(dialog: HWND) -> Option<HWND> {
    let focus = unsafe { GetFocus() };
    let is_button = !focus.is_null()
        && unsafe { IsChild(dialog, focus) } != 0
        && unsafe { SendMessageW(focus, WM_GETDLGCODE, 0, 0) } & DLGC_BUTTON as LRESULT != 0;
    is_button.then_some(focus)
}

const MODAL_SUBCLASS_ID: usize = 0x4D53;

unsafe extern "system" fn modal_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    owner: usize,
) -> LRESULT {
    match msg {
        WM_COMMAND if lparam == 0 && wparam == IDCANCEL as usize => unsafe {
            return SendMessageW(hwnd, WM_CLOSE, 0, 0);
        },
        WM_COMMAND if lparam == 0 && wparam == IDOK as usize => {
            if let Some(button) = focused_button(hwnd) {
                let id = unsafe { GetDlgCtrlID(button) } as usize;
                return unsafe { SendMessageW(hwnd, WM_COMMAND, id & 0xFFFF, button as LPARAM) };
            }
        }
        WM_SHOWWINDOW if lparam != 0 && owner != 0 => unsafe {
            SetWindowSubclass(hwnd, Some(modal_subclass_proc), MODAL_SUBCLASS_ID, 0);
            let result = DefSubclassProc(hwnd, msg, wparam, lparam);
            SetWindowSubclass(hwnd, Some(modal_subclass_proc), MODAL_SUBCLASS_ID, owner);
            return result;
        },
        WM_WINDOWPOSCHANGING if lparam != 0 && owner != 0 => {
            let pos = unsafe { &*(lparam as *const WINDOWPOS) };
            if pos.flags & SWP_HIDEWINDOW != 0 {
                unsafe { EnableWindow(owner as HWND, 1) };
            }
        }
        WM_NCDESTROY => unsafe {
            RemoveWindowSubclass(hwnd, Some(modal_subclass_proc), MODAL_SUBCLASS_ID);
        },
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

pub fn run_modal_loop(parent: HWND, modal: HWND) {
    if !modal.is_null() {
        let first = unsafe { GetNextDlgTabItem(modal, ptr::null_mut(), 0) };
        run_modal_loop_with_focus(parent, modal, first);
    }
}

pub fn run_modal_loop_with_focus(parent: HWND, modal: HWND, initial_focus: HWND) {
    if modal.is_null() {
        return;
    }
    if !parent.is_null() {
        unsafe {
            EnableWindow(parent, 0);
        }
    }
    unsafe {
        SetWindowSubclass(modal, Some(modal_subclass_proc), MODAL_SUBCLASS_ID, parent as usize);
        ShowWindow(modal, SW_SHOW);
        if !initial_focus.is_null() {
            SetFocus(initial_focus);
        }
        let mut msg: MSG = std::mem::zeroed();
        while IsWindow(modal) != 0 {
            let received = GetMessageW(&mut msg, ptr::null_mut(), 0, 0);
            if received == 0 {
                PostQuitMessage(msg.wParam as i32);
            }
            if received <= 0 {
                break;
            }
            if IsChild(modal, msg.hwnd) == 0 || IsDialogMessageW(modal, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if !parent.is_null() {
            EnableWindow(parent, 1);
        }
    }
}

pub fn current_palette() -> ThemePalette {
    let mode = with_state(|st| st.engine.config().theme);
    palette_for(mode)
}

#[allow(clippy::too_many_arguments)]
pub fn make_child(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: usize,
    font: HFONT,
    dpi: i32,
) -> HWND {
    let c = to_wide(class);
    let t = to_wide(text);
    let hinst = unsafe { GetModuleHandleW(ptr::null()) };
    let hw = unsafe {
        CreateWindowExW(
            0,
            c.as_ptr(),
            t.as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            scale_px(x, dpi),
            scale_px(y, dpi),
            scale_px(w, dpi),
            scale_px(h, dpi),
            parent,
            id as HMENU,
            hinst,
            ptr::null(),
        )
    };
    if !font.is_null() {
        unsafe {
            SendMessageW(hw, WM_SETFONT, font as WPARAM, 1);
        }
    }
    hw
}

#[allow(clippy::too_many_arguments)]
pub fn make_owner_button(
    parent: HWND,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: usize,
    font: HFONT,
    dpi: i32,
) -> HWND {
    make_child(
        parent,
        "BUTTON",
        text,
        (BS_OWNERDRAW as u32) | WS_TABSTOP,
        x,
        y,
        w,
        h,
        id,
        font,
        dpi,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn make_combo(
    parent: HWND,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: usize,
    items: &[&str],
    selected: usize,
    font: HFONT,
    dpi: i32,
) -> HWND {
    let style = ((CBS_DROPDOWNLIST | CBS_OWNERDRAWFIXED | CBS_HASSTRINGS) as u32)
        | WS_TABSTOP
        | WS_VSCROLL;
    let hw = make_child(parent, "COMBOBOX", "", style, x, y, w, 220, id, font, dpi);
    let ih = scale_px(h - 6, dpi).max(18);
    unsafe {
        SendMessageW(hw, CB_SETITEMHEIGHT, -1i32 as usize, ih as LPARAM);
        SendMessageW(hw, CB_SETITEMHEIGHT, 0, scale_px(h, dpi) as LPARAM);
        for item in items {
            let w_item = to_wide(item);
            SendMessageW(hw, CB_ADDSTRING, 0, w_item.as_ptr() as LPARAM);
        }
        SendMessageW(hw, CB_SETCURSEL, selected, 0);
    }
    apply_combo_theme(hw, current_palette().dark);
    hw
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
    let extra = if multiline {
        (ES_MULTILINE as u32) | (ES_WANTRETURN as u32) | WS_VSCROLL
    } else {
        ES_AUTOHSCROLL as u32
    };
    make_child(
        parent,
        "EDIT",
        text,
        WS_BORDER | WS_TABSTOP | extra,
        x,
        y,
        w,
        h,
        id,
        font,
        dpi,
    )
}

pub fn read_window_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let copied = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..copied.max(0) as usize])
}

pub fn write_window_text(hwnd: HWND, text: &str) {
    let w = to_wide(text);
    unsafe {
        SetWindowTextW(hwnd, w.as_ptr());
    }
}

pub fn set_cue_banner(hwnd: HWND, text: &str) {
    let w = to_wide(text);
    unsafe {
        SendMessageW(hwnd, 0x1501, 1, w.as_ptr() as LPARAM);
    }
}

pub fn reset_combo_items<S: AsRef<str>>(hwnd: HWND, items: &[S], selected: usize) {
    unsafe {
        SendMessageW(hwnd, CB_RESETCONTENT, 0, 0);
        for item in items {
            let w_item = to_wide(item.as_ref());
            SendMessageW(hwnd, CB_ADDSTRING, 0, w_item.as_ptr() as LPARAM);
        }
        if !items.is_empty() {
            SendMessageW(hwnd, CB_SETCURSEL, selected.min(items.len() - 1), 0);
        }
    }
}

pub fn combo_index(hwnd: HWND) -> usize {
    let idx = unsafe { SendMessageW(hwnd, CB_GETCURSEL, 0, 0) };
    idx.max(0) as usize
}

pub fn handle_ctl_color(
    msg: u32,
    hdc: windows_sys::Win32::Graphics::Gdi::HDC,
    pal: ThemePalette,
    bg_brush: HBRUSH,
    input_brush: HBRUSH,
) -> LRESULT {
    let (fg, bg, br) = match msg {
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => (pal.text, pal.input_bg, input_brush),
        WM_CTLCOLORSTATIC => (pal.text, pal.card_bg, bg_brush),
        _ => (pal.text, pal.window_bg, bg_brush),
    };
    unsafe {
        SetTextColor(hdc, fg);
        SetBkColor(hdc, bg);
    }
    br as LRESULT
}

pub fn handle_draw_combo_or_btn(
    lparam: LPARAM,
    primary_ids: &[u32],
    pal: ThemePalette,
    font: HFONT,
) -> Option<LRESULT> {
    if lparam == 0 {
        return None;
    }
    let dis = unsafe { &*(lparam as *const DRAWITEMSTRUCT) };
    if dis.CtlType == ODT_BUTTON {
        let txt = read_window_text(dis.hwndItem);
        let primary = primary_ids.contains(&dis.CtlID);
        draw_owner_button(dis, &txt, primary, pal, font, window_dpi(dis.hwndItem));
        return Some(1);
    }
    if dis.CtlType == ODT_COMBOBOX {
        let in_edit = (dis.itemState & 0x1000) != 0;
        let selected = !in_edit && (dis.itemState & ODS_SELECTED) != 0;
        let fill = if selected { pal.accent } else { pal.input_bg };
        let fg = if selected { accent_ink(pal) } else { pal.text };
        fill_solid(dis.hDC, &dis.rcItem, fill);
        if dis.itemID != u32::MAX {
            let len = unsafe { SendMessageW(dis.hwndItem, CB_GETLBTEXTLEN, dis.itemID as usize, 0) };
            if len < 0 {
                return Some(1);
            }
            let mut buf = vec![0u16; len as usize + 1];
            let len = unsafe {
                SendMessageW(
                    dis.hwndItem,
                    CB_GETLBTEXT,
                    dis.itemID as usize,
                    buf.as_mut_ptr() as LPARAM,
                )
            };
            if len > 0 {
                let s = String::from_utf16_lossy(&buf[..len as usize]);
                let mut tx = dis.rcItem;
                let dpi = window_dpi(dis.hwndItem);
                tx.left += scale_px(8, dpi);
                tx.right -= scale_px(4, dpi);
                unsafe {
                    let old_font = windows_sys::Win32::Graphics::Gdi::SelectObject(dis.hDC, font);
                    SetBkMode(dis.hDC, TRANSPARENT as i32);
                    SetTextColor(dis.hDC, fg);
                    let mut w = to_wide(&s);
                    windows_sys::Win32::Graphics::Gdi::DrawTextW(
                        dis.hDC,
                        w.as_mut_ptr(),
                        -1,
                        &mut tx,
                        0x8824,
                    );
                    windows_sys::Win32::Graphics::Gdi::SelectObject(dis.hDC, old_font);
                }
            }
        }
        draw_item_focus(dis, window_dpi(dis.hwndItem));
        return Some(1);
    }
    None
}

pub fn format_hotkey(c: HotkeyCombo) -> String {
    if c.key_code == 0 {
        return "(Chưa đặt)".into();
    }
    let mut parts = Vec::new();
    if c.ctrl {
        parts.push("Ctrl".to_string());
    }
    if c.alt {
        parts.push("Alt".to_string());
    }
    if c.shift {
        parts.push("Shift".to_string());
    }
    if c.win_cmd {
        parts.push("Win".to_string());
    }
    parts.push(match c.key_code {
        0x70..=0x87 => format!("F{}", c.key_code - 0x6F),
        0x41..=0x5A | 0x30..=0x39 => ((c.key_code as u8) as char).to_string(),
        0x20 => "Space".into(),
        k => format!("VK_{k:02X}"),
    });
    parts.join(" + ")
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;

    use mskey_core::{Config, ThemeMode};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DT_CALCRECT, DT_SINGLELINE, DeleteDC, DeleteObject, DrawTextW, GetObjectW, GetUpdateRect,
        LOGBRUSH, SelectObject, ValidateRect,
    };
    use windows_sys::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, VK_ESCAPE, VK_RETURN};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, DestroyWindow, PostMessageW, SW_MINIMIZE, SW_RESTORE,
        GetClassInfoExW, WM_APP, WM_KEYDOWN, WM_SETTINGCHANGE, WS_OVERLAPPEDWINDOW,
    };

    use super::*;

    const DESKTOP_ALL_ACCESS: u32 = 0x01FF;
    const ID_EDIT: usize = 11;
    const ID_BUTTON: usize = 12;
    const WM_MINIMISE_OWNER: u32 = WM_APP + 1;

    thread_local! {
        static CLICKS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
        static MINIMISED: RefCell<Vec<Snapshot>> = const { RefCell::new(Vec::new()) };
    }

    #[derive(Debug, PartialEq)]
    struct Snapshot {
        modal_is_visible: bool,
        owner_is_blocked: bool,
    }

    fn snapshot(owner: HWND, modal: HWND) -> Snapshot {
        Snapshot {
            modal_is_visible: unsafe { IsWindowVisible(modal) } != 0,
            owner_is_blocked: show_open_modal(owner),
        }
    }

    unsafe extern "system" fn recording_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_COMMAND => {
                if let Some(id) = clicked_id(wp) {
                    CLICKS.with(|c| c.borrow_mut().push(id));
                    unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
                }
                0
            }
            WM_MINIMISE_OWNER => {
                let owner = unsafe { GetWindow(hwnd, GW_OWNER) };
                for _ in 0..2 {
                    for command in [SW_MINIMIZE, SW_RESTORE] {
                        unsafe { ShowWindow(owner, command) };
                        let seen = snapshot(owner, hwnd);
                        MINIMISED.with(|m| m.borrow_mut().push(seen));
                    }
                }
                unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
        }
    }

    fn window(class: &str, style: u32, owner: HWND) -> HWND {
        let class = to_wide(class);
        unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                style,
                0,
                0,
                300,
                200,
                owner,
                ptr::null_mut(),
                GetModuleHandleW(ptr::null()),
                ptr::null(),
            )
        }
    }

    struct Closed {
        owner_is_active: bool,
        owner_is_enabled: bool,
        clicks: Vec<usize>,
    }

    pub(crate) fn on_hidden_desktop<T: Send + 'static>(
        name: &'static str,
        run: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        std::thread::spawn(move || {
            let desktop = to_wide(&format!("{name}-{}", std::process::id()));
            unsafe {
                let handle = CreateDesktopW(
                    desktop.as_ptr(), ptr::null(), ptr::null(), 0, DESKTOP_ALL_ACCESS, ptr::null(),
                );
                assert!(!handle.is_null());
                assert_ne!(SetThreadDesktop(handle), 0);
            }
            run()
        })
        .join()
        .unwrap()
    }

    pub(crate) fn text_width(text: &str, dpi: i32) -> i32 {
        let mut wide = to_wide(text);
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe {
            let hdc = CreateCompatibleDC(ptr::null_mut());
            let font = crate::theme::create_ui_font(scale_px(14, dpi), false);
            let old = SelectObject(hdc, font);
            DrawTextW(hdc, wide.as_mut_ptr(), -1, &mut rc, DT_CALCRECT | DT_SINGLELINE);
            SelectObject(hdc, old);
            DeleteObject(font);
            DeleteDC(hdc);
        }
        rc.right
    }

    pub(crate) fn assert_follows_theme(
        class: &'static str,
        wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    ) {
        on_hidden_desktop(class, move || {
            let _state = crate::state::lock_test_state(Config { theme: ThemeMode::Light, ..Config::default() });
            register_tool_class(class, wnd_proc);
            let dialog = create_modal_window(ptr::null_mut(), class, "", 100, 100);
            assert!(!dialog.is_null(), "{class}");
            let hdc = unsafe { CreateCompatibleDC(ptr::null_mut()) };
            for theme in [ThemeMode::Light, ThemeMode::Dark, ThemeMode::Light] {
                with_state(|st| st.engine.update_config(Config { theme, ..Config::default() }));
                unsafe { SendMessageW(dialog, WM_SETTINGCHANGE, 0, 0) };
                let brush = unsafe { SendMessageW(dialog, WM_CTLCOLORSTATIC, hdc as WPARAM, 0) } as HBRUSH;
                let mut seen: LOGBRUSH = unsafe { std::mem::zeroed() };
                let size = std::mem::size_of::<LOGBRUSH>() as i32;
                assert_eq!(unsafe { GetObjectW(brush, size, &mut seen as *mut LOGBRUSH as *mut _) }, size, "{class}");
                assert_eq!(seen.lbColor, palette_for(theme).card_bg, "{class} {theme:?}");
            }
            unsafe {
                DeleteDC(hdc);
                DestroyWindow(dialog);
            }
        });
    }

    #[test]
    fn dialogs_put_the_arrow_back_over_their_background() {
        const NAME: &str = "MSKeyTestCursor";
        register_tool_class(NAME, recording_proc);
        let mut class: WNDCLASSEXW = unsafe { std::mem::zeroed() };
        class.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        let found = unsafe { GetClassInfoExW(GetModuleHandleW(ptr::null()), to_wide(NAME).as_ptr(), &mut class) };
        assert_ne!(found, 0);
        assert_eq!(class.hCursor, arrow_cursor());
        assert!(!class.hCursor.is_null());
    }

    #[test]
    fn a_change_from_the_tray_repaints_every_open_dialog() {
        const NAME: &str = "MSKeyTestRepaint";
        on_hidden_desktop(NAME, || {
            register_tool_class(NAME, recording_proc);
            let owner = window(NAME, WS_OVERLAPPEDWINDOW | WS_VISIBLE, ptr::null_mut());
            let dialog = window(NAME, MODAL_STYLE | WS_VISIBLE, owner);
            let nested = window(NAME, MODAL_STYLE | WS_VISIBLE, dialog);
            let stale = |hwnd| unsafe { GetUpdateRect(hwnd, ptr::null_mut(), 0) } != 0;
            for hwnd in [owner, dialog, nested] {
                unsafe { ValidateRect(hwnd, ptr::null()) };
                assert!(!stale(hwnd));
            }
            unsafe { SetForegroundWindow(nested) };
            repaint_open_dialogs(owner);
            assert_eq!([owner, dialog, nested].map(stale), [false, true, true]);
            unsafe { DestroyWindow(owner) };
        });
    }

    fn close_modal_with_key(name: &'static str, multiline: bool, focus: usize, key: u16) -> Closed {
        on_hidden_desktop(name, move || {
            register_tool_class(name, recording_proc);
            let bystander = window(name, WS_OVERLAPPEDWINDOW | WS_VISIBLE, ptr::null_mut());
            let owner = window(name, WS_OVERLAPPEDWINDOW | WS_VISIBLE, ptr::null_mut());
            let modal = window(name, MODAL_STYLE, owner);
            let none: HFONT = ptr::null_mut();
            let edit = make_edit(modal, "", 0, 0, 80, 24, ID_EDIT, multiline, none, 96);
            let button = make_owner_button(modal, "Hủy", 0, 40, 80, 24, ID_BUTTON, none, 96);
            assert!([bystander, owner, modal, edit, button].iter().all(|hwnd| !hwnd.is_null()));
            let target = if focus == ID_EDIT { edit } else { button };
            unsafe { PostMessageW(target, WM_KEYDOWN, key as WPARAM, 0) };
            run_modal_loop_with_focus(owner, modal, target);
            let closed = Closed {
                owner_is_active: unsafe { GetActiveWindow() } == owner,
                owner_is_enabled: unsafe { IsWindowEnabled(owner) } != 0,
                clicks: CLICKS.take(),
            };
            unsafe {
                DestroyWindow(owner);
                DestroyWindow(bystander);
            }
            closed
        })
    }

    #[test]
    fn escape_closes_a_dialog_and_gives_the_owner_the_focus_back() {
        for (name, multiline, focus) in [
            ("MSKeyTestEscEdit", false, ID_EDIT),
            ("MSKeyTestEscMultiline", true, ID_EDIT),
            ("MSKeyTestEscButton", false, ID_BUTTON),
        ] {
            let closed = close_modal_with_key(name, multiline, focus, VK_ESCAPE);
            assert!(closed.owner_is_enabled, "{name}");
            assert!(closed.owner_is_active, "{name}");
            assert!(closed.clicks.is_empty(), "{name} {:?}", closed.clicks);
        }
    }

    #[test]
    fn enter_presses_the_focused_button_and_otherwise_the_default_one() {
        let on_button = close_modal_with_key("MSKeyTestEnterButton", false, ID_BUTTON, VK_RETURN);
        assert_eq!(on_button.clicks, [ID_BUTTON]);
        let in_edit = close_modal_with_key("MSKeyTestEnterEdit", false, ID_EDIT, VK_RETURN);
        assert_eq!(in_edit.clicks, [IDOK as usize]);
    }

    #[test]
    fn a_second_dialog_is_refused_while_the_owner_is_blocked() {
        on_hidden_desktop("MSKeyTestBlockedOwner", || {
            let owner = window("STATIC", WS_OVERLAPPEDWINDOW, ptr::null_mut());
            assert!(!show_open_modal(owner));
            assert!(!show_open_modal(ptr::null_mut()));
            unsafe { EnableWindow(owner, 0) };
            assert!(show_open_modal(owner));
            assert!(create_modal_window(owner, "STATIC", "", 100, 100).is_null());
            unsafe { DestroyWindow(owner) };
        });
    }

    #[test]
    fn minimising_the_owner_keeps_it_blocked_until_the_dialog_closes() {
        const NAME: &str = "MSKeyTestMinimisedOwner";
        let (seen, enabled, active) = on_hidden_desktop(NAME, || {
            register_tool_class(NAME, recording_proc);
            let bystander = window(NAME, WS_OVERLAPPEDWINDOW | WS_VISIBLE, ptr::null_mut());
            let owner = window(NAME, WS_OVERLAPPEDWINDOW | WS_VISIBLE, ptr::null_mut());
            let modal = window(NAME, MODAL_STYLE, owner);
            assert!([bystander, owner, modal].iter().all(|hwnd| !hwnd.is_null()));
            unsafe { PostMessageW(modal, WM_MINIMISE_OWNER, 0, 0) };
            run_modal_loop(owner, modal);
            let enabled = unsafe { IsWindowEnabled(owner) } != 0;
            let active = unsafe { GetActiveWindow() } == owner;
            unsafe {
                DestroyWindow(owner);
                DestroyWindow(bystander);
            }
            (MINIMISED.take(), enabled, active)
        });
        let blocked = |modal_is_visible| Snapshot { modal_is_visible, owner_is_blocked: true };
        assert_eq!(seen, [blocked(false), blocked(true), blocked(false), blocked(true)]);
        assert!(enabled);
        assert!(active);
    }

    #[test]
    fn dialogs_open_over_their_owner_and_stay_on_its_screen() {
        let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
        let left_screen = rect(-1920, 0, 0, 1040);
        assert_eq!(centered_origin(&rect(-1500, 200, -900, 800), &left_screen, 400, 300), (-1400, 350));
        assert_eq!(centered_origin(&rect(-1900, 900, -1700, 1000), &left_screen, 400, 300), (-1920, 740));
        assert_eq!(centered_origin(&left_screen, &left_screen, 400, 300), (-1160, 370));
        assert_eq!(centered_origin(&left_screen, &left_screen, 3000, 1200), (-1920, 0));
    }

    #[test]
    fn a_double_click_is_not_a_second_click() {
        const BN_DOUBLECLICKED: usize = 5;
        assert_eq!(clicked_id(6106), Some(6106));
        assert_eq!(clicked_id(6106 | (BN_DOUBLECLICKED << 16)), None);
    }

    #[test]
    fn every_accepted_function_key_has_a_name() {
        let combo = |key_code| HotkeyCombo { ctrl: false, alt: false, shift: false, win_cmd: false, key_code };
        assert_eq!(format_hotkey(combo(0x70)), "F1");
        assert_eq!(format_hotkey(combo(0x87)), "F24");
    }

    #[test]
    fn a_hotkey_without_a_key_is_shown_as_unset() {
        let combo = |ctrl, key_code| HotkeyCombo { ctrl, alt: false, shift: ctrl, win_cmd: false, key_code };
        assert_eq!(format_hotkey(combo(false, 0)), "(Chưa đặt)");
        assert_eq!(format_hotkey(combo(true, 0)), "(Chưa đặt)");
        assert_eq!(format_hotkey(combo(true, 0x5A)), "Ctrl + Shift + Z");
    }
}
