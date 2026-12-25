use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::time::Duration;

use mskey_core::{
    CaseTransform, ConvertEncoding, apply_case_transform, convert_with_encoding,
    detect_convert_encoding,
};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, DeleteObject, DrawTextW, EndPaint, InvalidateRect, PAINTSTRUCT, SelectObject,
    SetBkMode, SetTextColor,
};
use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SetActiveWindow, SetFocus, VK_DOWN, VK_ESCAPE, VK_NUMPAD1, VK_NUMPAD8, VK_RETURN, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClassNameW, GetClientRect, GetCursorPos,
    GetForegroundWindow, HWND_TOPMOST, PostMessageW, RegisterClassExW, SW_HIDE, SW_SHOW, SetForegroundWindow,
    SetWindowPos, ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::dialog_helpers::{current_palette, scale_px};
use crate::hook_send::{is_terminal_class, send_ctrl_key};
use crate::platform::{from_wide_slice, play_switch_beep, to_wide};
use crate::platform_extra::{
    ClipboardSnapshot, backup_clipboard, clear_clipboard, read_clipboard_text,
    restore_clipboard_now, write_clipboard_text,
};
use crate::theme::{arrow_cursor, create_ui_font, draw_round_box, fill_solid, rgb};
use crate::ui_osd::{monitor_spot, query_caret_screen_point};

const POPUP_CLASS: &str = "MSKeyConvertPopup";
const HEADER_H: i32 = 26;
const ROW_H: i32 = 28;
const POPUP_W: i32 = 212;
const POPUP_PAD: i32 = 6;

pub const WM_SELECTION_COPIED: u32 = 0x800C;
const POLL: Duration = Duration::from_millis(15);
const FRONT_TIMEOUT: Duration = Duration::from_millis(400);
const FOCUS_SETTLE: Duration = Duration::from_millis(45);
const COPY_TIMEOUT: Duration = Duration::from_millis(500);
const PASTE_SETTLE: Duration = Duration::from_millis(800);

const ACTIONS: [(&str, Option<CaseTransform>); 8] = [
    ("1. Chữ HOA", Some(CaseTransform::Upper)),
    ("2. chữ thường", Some(CaseTransform::Lower)),
    ("3. Đầu câu", Some(CaseTransform::Sentence)),
    ("4. Tiêu đề", Some(CaseTransform::Title)),
    ("5. Bỏ dấu", Some(CaseTransform::StripDiacritics)),
    ("6. Dấu mới (hoà)", Some(CaseTransform::NormalizeModernTone)),
    ("7. Dấu cũ (hòa)", Some(CaseTransform::NormalizeClassicTone)),
    ("8. Chuyển → Unicode", None),
];

struct PopupState {
    target_fg: usize,
    selected_text: String,
    backup: ClipboardSnapshot,
    hover_idx: usize,
}

static POPUP_CLASS_READY: AtomicBool = AtomicBool::new(false);
static POPUP_HWND: AtomicUsize = AtomicUsize::new(0);
static POPUP_DPI: AtomicI32 = AtomicI32::new(96);
static POPUP_STATE: Mutex<Option<PopupState>> = Mutex::new(None);
static COPYING: AtomicBool = AtomicBool::new(false);
static COPIED: Mutex<Option<PopupState>> = Mutex::new(None);
static PENDING_RESTORE: Mutex<Option<(u32, ClipboardSnapshot)>> = Mutex::new(None);

trait Desk {
    fn target_in_front(&mut self) -> bool;
    fn bring_target_forward(&mut self);
    fn sequence(&mut self) -> u32;
    fn backup(&mut self) -> Option<ClipboardSnapshot>;
    fn clear(&mut self) -> bool;
    fn read(&mut self) -> Option<String>;
    fn write(&mut self, text: &str) -> bool;
    fn restore(&mut self, items: ClipboardSnapshot);
    fn hold(&mut self, sequence: u32, items: ClipboardSnapshot);
    fn release(&mut self, sequence: u32) -> Option<ClipboardSnapshot>;
    fn press_ctrl(&mut self, key: u8);
    fn pause(&mut self, time: Duration);
}

struct WindowsDesk {
    target: usize,
}

impl Desk for WindowsDesk {
    fn target_in_front(&mut self) -> bool {
        unsafe { GetForegroundWindow() as usize == self.target }
    }

    fn bring_target_forward(&mut self) {
        unsafe {
            SetForegroundWindow(self.target as HWND);
        }
    }

    fn sequence(&mut self) -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    fn backup(&mut self) -> Option<ClipboardSnapshot> {
        let current = self.sequence();
        self.release(current).or_else(backup_clipboard)
    }

    fn clear(&mut self) -> bool {
        clear_clipboard()
    }

    fn read(&mut self) -> Option<String> {
        read_clipboard_text()
    }

    fn write(&mut self, text: &str) -> bool {
        write_clipboard_text(text)
    }

    fn restore(&mut self, items: ClipboardSnapshot) {
        restore_clipboard_now(items);
    }

    fn hold(&mut self, sequence: u32, items: ClipboardSnapshot) {
        *locked(&PENDING_RESTORE) = Some((sequence, items));
    }

    fn release(&mut self, sequence: u32) -> Option<ClipboardSnapshot> {
        locked(&PENDING_RESTORE)
            .take_if(|(held, _)| *held == sequence)
            .map(|(_, items)| items)
    }

    fn press_ctrl(&mut self, key: u8) {
        send_ctrl_key(key as u16);
    }

    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, PartialEq)]
enum Capture {
    Selected(String, ClipboardSnapshot),
    NothingSelected,
    TargetLost,
    ClipboardBusy,
}

fn wait_for_target(desk: &mut impl Desk) -> bool {
    let mut waited = Duration::ZERO;
    while !desk.target_in_front() {
        if waited >= FRONT_TIMEOUT {
            return false;
        }
        desk.pause(POLL);
        waited += POLL;
    }
    true
}

fn capture_selection(desk: &mut impl Desk) -> Capture {
    if !wait_for_target(desk) {
        return Capture::TargetLost;
    }
    let Some(backup) = desk.backup() else {
        return Capture::ClipboardBusy;
    };
    if !desk.clear() {
        return Capture::ClipboardBusy;
    }
    let cleared = desk.sequence();
    desk.press_ctrl(b'C');
    let mut waited = Duration::ZERO;
    while waited < COPY_TIMEOUT {
        desk.pause(POLL);
        waited += POLL;
        if desk.sequence() != cleared
            && let Some(text) = desk.read().filter(|text| !text.is_empty())
        {
            return Capture::Selected(text, backup);
        }
    }
    desk.restore(backup);
    Capture::NothingSelected
}

fn paste_over_selection(desk: &mut impl Desk, text: &str, backup: ClipboardSnapshot) -> bool {
    desk.bring_target_forward();
    if !wait_for_target(desk) {
        desk.restore(backup);
        return false;
    }
    let written = desk.write(text);
    desk.pause(FOCUS_SETTLE);
    if !written || !desk.target_in_front() {
        desk.restore(backup);
        return false;
    }
    let sequence = desk.sequence();
    desk.hold(sequence, backup);
    desk.press_ctrl(b'V');
    desk.pause(PASTE_SETTLE);
    if let Some(items) = desk.release(sequence)
        && desk.sequence() == sequence
    {
        desk.restore(items);
    }
    true
}

fn class_name_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    from_wide_slice(&buf[..len.max(0) as usize])
}

fn popup_size(scale: impl Fn(i32) -> i32) -> (i32, i32) {
    (
        scale(POPUP_W),
        scale(POPUP_PAD + HEADER_H) + scale(ROW_H) * ACTIONS.len() as i32 + scale(POPUP_PAD),
    )
}

pub fn is_popup_hwnd(hwnd: usize) -> bool {
    hwnd != 0 && POPUP_HWND.load(Ordering::Acquire) == hwnd
}

fn ensure_popup_class() {
    if POPUP_CLASS_READY.swap(true, Ordering::SeqCst) {
        return;
    }
    let hinst = unsafe { GetModuleHandleW(ptr::null()) };
    let cls = to_wide(POPUP_CLASS);
    let mut wc: WNDCLASSEXW = unsafe { std::mem::zeroed() };
    wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
    wc.lpfnWndProc = Some(popup_wnd_proc);
    wc.hInstance = hinst;
    wc.hCursor = arrow_cursor();
    wc.lpszClassName = cls.as_ptr();
    unsafe {
        RegisterClassExW(&wc);
    }
}

pub fn handle_convert_selection(main: HWND, target_hwnd: HWND) {
    let existing = POPUP_HWND.swap(0, Ordering::AcqRel) as HWND;
    if !existing.is_null() {
        cancel_popup(existing, false);
    }

    let target_fg = if !target_hwnd.is_null() {
        target_hwnd
    } else {
        unsafe { GetForegroundWindow() }
    };
    if is_terminal_class(&class_name_of(target_fg)) {
        play_switch_beep();
        return;
    }
    if COPYING.swap(true, Ordering::AcqRel) {
        return;
    }
    let (main, target) = (main as usize, target_fg as usize);
    let worker = std::thread::Builder::new()
        .name("mskey-selection-copy".into())
        .spawn(move || copy_selection_for(main, target));
    if let Err(err) = worker {
        COPYING.store(false, Ordering::Release);
        crate::crash::log_error(&format!("cannot copy the selection: {err}"));
    }
}

fn copy_selection_for(main: usize, target: usize) {
    match capture_selection(&mut WindowsDesk { target }) {
        Capture::Selected(selected_text, backup) => {
            *locked(&COPIED) = Some(PopupState { target_fg: target, selected_text, backup, hover_idx: 0 });
            if unsafe { PostMessageW(main as HWND, WM_SELECTION_COPIED, 0, 0) } != 0 {
                return;
            }
            crate::crash::log_error("cannot hand the selection to the window");
            let undelivered = locked(&COPIED).take();
            if let Some(state) = undelivered {
                restore_clipboard_now(state.backup);
            }
        }
        Capture::NothingSelected => {}
        Capture::TargetLost => play_switch_beep(),
        Capture::ClipboardBusy => {
            crate::crash::log_error("the clipboard stayed locked, the selection was not copied");
            play_switch_beep();
        }
    }
    COPYING.store(false, Ordering::Release);
}

pub fn show_copied_selection() {
    let copied = locked(&COPIED).take();
    COPYING.store(false, Ordering::Release);
    let Some(state) = copied else {
        return;
    };
    let target_fg = state.target_fg as HWND;
    if unsafe { GetForegroundWindow() } != target_fg {
        restore_clipboard_now(state.backup);
        return;
    }

    let (caret_pt, fg_for_mon) = query_caret_screen_point(Some(target_fg));
    let mut anchor_pt = caret_pt.unwrap_or(POINT { x: 0, y: 0 });
    if caret_pt.is_none() {
        unsafe {
            GetCursorPos(&mut anchor_pt);
        }
    }
    let spot = monitor_spot(anchor_pt, fg_for_mon);
    let gap = spot.scale(if caret_pt.is_some() { 6 } else { 8 });
    let (w, h) = popup_size(|v| spot.scale(v));
    let (x, y) = spot.place(anchor_pt.x + gap, anchor_pt.y + gap, w, h);

    ensure_popup_class();
    let cls = to_wide(POPUP_CLASS);
    let empty = to_wide("");
    let hinst = unsafe { GetModuleHandleW(ptr::null()) };
    POPUP_DPI.store(spot.dpi, Ordering::Release);
    let hw = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            cls.as_ptr(),
            empty.as_ptr(),
            WS_POPUP,
            x,
            y,
            w,
            h,
            ptr::null_mut(),
            ptr::null_mut(),
            hinst,
            ptr::null(),
        )
    };
    if hw.is_null() {
        crate::crash::log_error("cannot open the conversion popup");
        restore_clipboard_now(state.backup);
        return;
    }

    *locked(&POPUP_STATE) = Some(state);
    POPUP_HWND.store(hw as usize, Ordering::Release);
    unsafe {
        SetWindowPos(hw, HWND_TOPMOST, x, y, w, h, 0);
        ShowWindow(hw, SW_SHOW);
        SetForegroundWindow(hw);
        SetActiveWindow(hw);
        SetFocus(hw);
    }
}

fn transform_for_action(text: &str, idx: usize) -> String {
    match ACTIONS[idx].1 {
        Some(case_mode) => apply_case_transform(text, case_mode),
        None => {
            let from = detect_convert_encoding(text);
            convert_with_encoding(text, from, ConvertEncoding::Unicode, CaseTransform::None)
        }
    }
}

fn cancel_popup(hwnd: HWND, refocus_target: bool) {
    POPUP_HWND.compare_exchange(hwnd as usize, 0, Ordering::AcqRel, Ordering::Acquire).ok();
    let taken = POPUP_STATE.lock().ok().and_then(|mut g| g.take());
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
        DestroyWindow(hwnd);
    }
    if let Some(st) = taken {
        restore_clipboard_now(st.backup);
        if refocus_target && st.target_fg != 0 {
            unsafe {
                SetForegroundWindow(st.target_fg as HWND);
            }
        }
    }
}

fn apply_popup_choice(hwnd: HWND, idx: usize) {
    if idx >= ACTIONS.len() {
        return;
    }
    POPUP_HWND.compare_exchange(hwnd as usize, 0, Ordering::AcqRel, Ordering::Acquire).ok();
    let taken = POPUP_STATE.lock().ok().and_then(|mut g| g.take());
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
        DestroyWindow(hwnd);
    }
    let Some(st) = taken else {
        return;
    };
    let worker = std::thread::Builder::new()
        .name("mskey-selection-paste".into())
        .spawn(move || {
            let out = transform_for_action(&st.selected_text, idx);
            let mut desk = WindowsDesk { target: st.target_fg };
            if !paste_over_selection(&mut desk, &out, st.backup) {
                crate::crash::log_error("the converted text was not pasted");
                play_switch_beep();
            }
        });
    if let Err(err) = worker {
        crate::crash::log_error(&format!("cannot paste the converted text: {err}"));
    }
}

fn popup_dpi() -> i32 {
    POPUP_DPI.load(Ordering::Acquire)
}

fn row_index_at_y(dpi: i32, y_px: i32) -> Option<usize> {
    let s = |v: i32| scale_px(v, dpi);
    let top = s(POPUP_PAD + HEADER_H);
    let row_h = s(ROW_H);
    if y_px < top || row_h <= 0 {
        return None;
    }
    let idx = ((y_px - top) / row_h) as usize;
    if idx < ACTIONS.len() { Some(idx) } else { None }
}

unsafe extern "system" fn popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_DPICHANGED => 0,
        WM_ACTIVATE => {
            if ((wparam & 0xFFFF) as u32) == WA_INACTIVE && is_popup_hwnd(hwnd as usize) {
                cancel_popup(hwnd, false);
            }
            0
        }
        WM_MOUSEMOVE => {
            let y_px = ((lparam >> 16) as i16) as i32;
            if let Some(idx) = row_index_at_y(popup_dpi(), y_px) {
                let changed = POPUP_STATE
                    .lock()
                    .ok()
                    .and_then(|mut g| {
                        g.as_mut().map(|st| {
                            let prev = st.hover_idx;
                            st.hover_idx = idx;
                            prev != idx
                        })
                    })
                    .unwrap_or(false);
                if changed {
                    unsafe {
                        InvalidateRect(hwnd, ptr::null(), 0);
                    }
                }
            }
            0
        }
        WM_LBUTTONUP => {
            let y_px = ((lparam >> 16) as i16) as i32;
            if let Some(idx) = row_index_at_y(popup_dpi(), y_px) {
                apply_popup_choice(hwnd, idx);
            }
            0
        }
        WM_KEYDOWN => {
            let vk = wparam as u16;
            if vk == VK_ESCAPE {
                cancel_popup(hwnd, true);
                return 0;
            }
            if vk == VK_RETURN {
                let idx = POPUP_STATE
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|s| s.hover_idx))
                    .unwrap_or(0);
                apply_popup_choice(hwnd, idx);
                return 0;
            }
            if vk == VK_UP || vk == VK_DOWN {
                let changed = POPUP_STATE
                    .lock()
                    .ok()
                    .and_then(|mut g| {
                        g.as_mut().map(|st| {
                            st.hover_idx = if vk == VK_UP {
                                if st.hover_idx == 0 {
                                    ACTIONS.len() - 1
                                } else {
                                    st.hover_idx - 1
                                }
                            } else {
                                (st.hover_idx + 1) % ACTIONS.len()
                            };
                            true
                        })
                    })
                    .unwrap_or(false);
                if changed {
                    unsafe {
                        InvalidateRect(hwnd, ptr::null(), 0);
                    }
                }
                return 0;
            }
            let num_idx = if (b'1' as u16..=b'8' as u16).contains(&vk) {
                Some((vk - b'1' as u16) as usize)
            } else if (VK_NUMPAD1..=VK_NUMPAD8).contains(&vk) {
                Some((vk - VK_NUMPAD1) as usize)
            } else {
                None
            };
            if let Some(idx) = num_idx {
                apply_popup_choice(hwnd, idx);
                return 0;
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rc: RECT = unsafe { std::mem::zeroed() };
            unsafe {
                GetClientRect(hwnd, &mut rc);
            }
            let pal = current_palette();
            let dpi = popup_dpi();
            let s = |v: i32| scale_px(v, dpi);
            let hover = POPUP_STATE
                .lock()
                .ok()
                .and_then(|g| g.as_ref().map(|st| st.hover_idx))
                .unwrap_or(0);

            fill_solid(hdc, &rc, pal.window_bg);
            draw_round_box(hdc, &rc, s(8), pal.card_bg, pal.border);

            let hdr_font = create_ui_font(s(12), true);
            let row_font = create_ui_font(s(14), false);
            let mut hdr_txt = to_wide("Chuyển đổi vùng chọn");
            let mut hdr_rc = RECT {
                left: rc.left + s(12),
                top: rc.top + s(POPUP_PAD),
                right: rc.right - s(10),
                bottom: rc.top + s(POPUP_PAD + HEADER_H),
            };
            unsafe {
                SetBkMode(hdc, 1);
                let of = SelectObject(hdc, hdr_font);
                SetTextColor(hdc, pal.subtle_text);
                DrawTextW(hdc, hdr_txt.as_mut_ptr(), -1, &mut hdr_rc, 0x0824);
                SelectObject(hdc, row_font);
                for (idx, (label, _)) in ACTIONS.iter().enumerate() {
                    let top = rc.top + s(POPUP_PAD + HEADER_H) + (idx as i32) * s(ROW_H);
                    let item_rc = RECT {
                        left: rc.left + s(6),
                        top,
                        right: rc.right - s(6),
                        bottom: top + s(ROW_H - 2),
                    };
                    let selected = idx == hover;
                    if selected {
                        draw_round_box(hdc, &item_rc, s(6), pal.accent, pal.accent);
                        SetTextColor(hdc, rgb(255, 255, 255));
                    } else {
                        SetTextColor(hdc, pal.text);
                    }
                    let mut txt_rc = RECT {
                        left: item_rc.left + s(10),
                        top: item_rc.top,
                        right: item_rc.right - s(8),
                        bottom: item_rc.bottom,
                    };
                    let mut wtxt = to_wide(label);
                    DrawTextW(hdc, wtxt.as_mut_ptr(), -1, &mut txt_rc, 0x0824);
                }
                SelectObject(hdc, of);
                DeleteObject(hdr_font);
                DeleteObject(row_font);
                EndPaint(hwnd, &ps);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeDesk {
        now: Duration,
        in_front_at: Option<Duration>,
        leaves_at: Option<Duration>,
        sequence: u32,
        text: Option<String>,
        locked: bool,
        copies: Option<(Duration, String)>,
        other_copy_at: Option<Duration>,
        held: Option<(u32, ClipboardSnapshot)>,
        restored_at: Option<Duration>,
        pasted: Option<String>,
        keys: Vec<u8>,
    }

    impl FakeDesk {
        fn new() -> Self {
            Self {
                now: Duration::ZERO,
                in_front_at: Some(Duration::ZERO),
                leaves_at: None,
                sequence: 7,
                text: Some("cũ".into()),
                locked: false,
                copies: None,
                other_copy_at: None,
                held: None,
                restored_at: None,
                pasted: None,
                keys: Vec::new(),
            }
        }

        fn change(&mut self, text: Option<String>) {
            self.sequence += 1;
            self.text = text;
        }
    }

    fn owner_items() -> ClipboardSnapshot {
        vec![(13, vec![1, 2])]
    }

    impl Desk for FakeDesk {
        fn target_in_front(&mut self) -> bool {
            self.in_front_at.is_some_and(|at| self.now >= at)
                && self.leaves_at.is_none_or(|at| self.now < at)
        }
        fn bring_target_forward(&mut self) {}
        fn sequence(&mut self) -> u32 {
            self.sequence
        }
        fn backup(&mut self) -> Option<ClipboardSnapshot> {
            (!self.locked).then(owner_items)
        }
        fn clear(&mut self) -> bool {
            if !self.locked {
                self.change(None);
            }
            !self.locked
        }
        fn read(&mut self) -> Option<String> {
            self.text.clone()
        }
        fn write(&mut self, text: &str) -> bool {
            if !self.locked {
                self.change(Some(text.into()));
            }
            !self.locked
        }
        fn restore(&mut self, items: ClipboardSnapshot) {
            assert_eq!(items, owner_items());
            self.restored_at = Some(self.now);
            self.change(Some("cũ".into()));
        }
        fn hold(&mut self, sequence: u32, items: ClipboardSnapshot) {
            self.held = Some((sequence, items));
        }
        fn release(&mut self, sequence: u32) -> Option<ClipboardSnapshot> {
            self.held.take_if(|(held, _)| *held == sequence).map(|(_, items)| items)
        }
        fn press_ctrl(&mut self, key: u8) {
            self.keys.push(key);
            if key == b'V' {
                self.pasted = self.text.clone();
            }
        }
        fn pause(&mut self, time: Duration) {
            self.now += time;
            if let Some((_, text)) = self.copies.take_if(|(at, _)| self.now >= *at) {
                self.change(Some(text));
            }
            if self.other_copy_at.take_if(|at| self.now >= *at).is_some() {
                self.change(Some("người dùng".into()));
            }
        }
    }

    #[test]
    fn a_locked_clipboard_is_left_alone() {
        let mut desk = FakeDesk { locked: true, ..FakeDesk::new() };
        assert_eq!(capture_selection(&mut desk), Capture::ClipboardBusy);
        assert!(desk.keys.is_empty());
        assert_eq!(desk.text.as_deref(), Some("cũ"));
    }

    #[test]
    fn a_slow_copy_is_still_taken() {
        let mut desk = FakeDesk {
            copies: Some((Duration::from_millis(400), "chậm".into())),
            ..FakeDesk::new()
        };
        assert_eq!(capture_selection(&mut desk), Capture::Selected("chậm".into(), owner_items()));
    }

    #[test]
    fn old_clipboard_text_is_never_taken_for_the_selection() {
        let mut desk = FakeDesk::new();
        assert_eq!(capture_selection(&mut desk), Capture::NothingSelected);
        assert!(desk.restored_at.is_some());
        assert_eq!(desk.text.as_deref(), Some("cũ"));
    }

    #[test]
    fn nothing_is_copied_from_a_window_that_is_not_the_target() {
        let mut desk = FakeDesk { in_front_at: None, ..FakeDesk::new() };
        assert_eq!(capture_selection(&mut desk), Capture::TargetLost);
        assert!(desk.keys.is_empty());
        assert_eq!(desk.sequence, 7);
    }

    #[test]
    fn the_original_clipboard_returns_only_after_a_slow_paste() {
        let mut desk = FakeDesk { in_front_at: Some(Duration::from_millis(100)), ..FakeDesk::new() };
        assert!(paste_over_selection(&mut desk, "MỚI", owner_items()));
        assert_eq!(desk.pasted.as_deref(), Some("MỚI"));
        assert!(desk.restored_at.unwrap() >= Duration::from_millis(600));
    }

    #[test]
    fn a_copy_made_after_the_paste_is_not_overwritten() {
        let mut desk = FakeDesk { other_copy_at: Some(Duration::from_millis(500)), ..FakeDesk::new() };
        assert!(paste_over_selection(&mut desk, "MỚI", owner_items()));
        assert_eq!(desk.restored_at, None);
        assert_eq!(desk.text.as_deref(), Some("người dùng"));
    }

    #[test]
    fn nothing_is_pasted_into_another_window() {
        for desk in [
            FakeDesk { in_front_at: None, ..FakeDesk::new() },
            FakeDesk { leaves_at: Some(Duration::from_millis(20)), ..FakeDesk::new() },
            FakeDesk { locked: true, ..FakeDesk::new() },
        ] {
            let mut desk = desk;
            assert!(!paste_over_selection(&mut desk, "MỚI", owner_items()));
            assert!(desk.keys.is_empty());
            assert!(desk.restored_at.is_some());
        }
    }

    #[test]
    fn every_row_fits_and_is_hit_at_every_scale() {
        for dpi in [96, 120, 144, 168, 192, 288] {
            let (_, height) = popup_size(|v| scale_px(v, dpi));
            let top = scale_px(POPUP_PAD + HEADER_H, dpi);
            let row = scale_px(ROW_H, dpi);
            for idx in 0..ACTIONS.len() {
                let y = top + row * idx as i32;
                assert_eq!(row_index_at_y(dpi, y), Some(idx));
                assert!(y + row <= height);
            }
            assert_eq!(row_index_at_y(dpi, height), None);
        }
    }
}
