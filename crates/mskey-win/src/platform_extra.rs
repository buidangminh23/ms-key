use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use mskey_core::Config;
use windows_sys::Win32::Foundation::{FILETIME, GlobalFree, HANDLE, HWND, SYSTEMTIME};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardSequenceNumber, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET, RegCloseKey,
    RegNotifyChangeKeyValue, RegOpenKeyExW,
};
use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
use windows_sys::Win32::System::Time::SystemTimeToFileTime;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY,
    OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowLongW, GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_NORMAL, SendMessageTimeoutW,
    WM_NULL,
};

use crate::platform::{from_wide_slice, to_wide};

pub type ClipboardSnapshot = Vec<(u32, Vec<u8>)>;

const CF_UNICODETEXT: u32 = 13;
const PASTE_SETTLE: Duration = Duration::from_millis(250);
const PASTE_GRACE: Duration = Duration::from_millis(100);
const PASTE_TARGET_TIMEOUT_MS: u32 = 5000;
const RESTORE_WINDOW: Duration = Duration::from_secs(3);
const RESTORE_PAUSE: Duration = Duration::from_millis(15);

struct BorrowedClipboard {
    owner_items: ClipboardSnapshot,
    text: String,
    sequence: u32,
}

struct ClipboardLoan {
    current: Option<BorrowedClipboard>,
    generation: u64,
    refused: Option<u32>,
}

static CLIPBOARD_LOAN: Mutex<ClipboardLoan> =
    Mutex::new(ClipboardLoan { current: None, generation: 0, refused: None });

const CLIPBOARD_ATTEMPTS: u32 = 4;
const CLIPBOARD_PAUSE: Duration = Duration::from_millis(3);

fn clipboard_loan(attempts: u32) -> Option<MutexGuard<'static, ClipboardLoan>> {
    for attempt in 1..=attempts {
        match CLIPBOARD_LOAN.try_lock() {
            Ok(loan) => return Some(loan),
            Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) if attempt < attempts => std::thread::sleep(CLIPBOARD_PAUSE),
            Err(TryLockError::WouldBlock) => {}
        }
    }
    None
}

struct ClipboardSession {
    loan: MutexGuard<'static, ClipboardLoan>,
}

impl ClipboardSession {
    fn open(attempts: u32) -> Option<Self> {
        let loan = clipboard_loan(attempts)?;
        for attempt in 1..=attempts {
            if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                return Some(Self { loan });
            }
            if attempt < attempts {
                std::thread::sleep(CLIPBOARD_PAUSE);
            }
        }
        None
    }

    fn close(self) -> MutexGuard<'static, ClipboardLoan> {
        unsafe {
            CloseClipboard();
        }
        let session = std::mem::ManuallyDrop::new(self);
        unsafe { ptr::read(&session.loan) }
    }
}

impl Drop for ClipboardSession {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

fn clipboard_sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

fn ft_to_i64(ft: FILETIME) -> i64 {
    (((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)) as i64
}

pub fn local_utc_offset_secs() -> i64 {
    unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut local: SYSTEMTIME = std::mem::zeroed();
        GetSystemTime(&mut utc);
        GetLocalTime(&mut local);
        let mut utc_ft: FILETIME = std::mem::zeroed();
        let mut local_ft: FILETIME = std::mem::zeroed();
        if SystemTimeToFileTime(&utc, &mut utc_ft) != 0
            && SystemTimeToFileTime(&local, &mut local_ft) != 0
        {
            return (ft_to_i64(local_ft) - ft_to_i64(utc_ft)) / 10_000_000;
        }
    }
    0
}

fn wait_for_key_change(key: HKEY) -> bool {
    unsafe {
        RegNotifyChangeKeyValue(key, 0, REG_NOTIFY_CHANGE_LAST_SET, ptr::null_mut(), 0) == 0
    }
}

pub fn watch_time_zone() {
    let watcher = std::thread::Builder::new()
        .name("mskey-time-zone".into())
        .spawn(|| {
            let path = to_wide("SYSTEM\\CurrentControlSet\\Control\\TimeZoneInformation");
            let mut key: HKEY = ptr::null_mut();
            let opened =
                unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_NOTIFY, &mut key) };
            if opened != 0 {
                crate::crash::log_error(&format!("cannot watch the time zone: error {opened}"));
                return;
            }
            while wait_for_key_change(key) {
                std::thread::sleep(Duration::from_secs(1));
                let offset = local_utc_offset_secs();
                crate::state::with_state(|st| st.engine.set_clock_offset_secs(offset));
            }
            unsafe {
                RegCloseKey(key);
            }
        });
    if let Err(err) = watcher {
        crate::crash::log_error(&format!("cannot watch the time zone: {err}"));
    }
}

pub fn export_config_json(cfg: &Config, path: &Path) -> Result<(), String> {
    let json = cfg.to_json_pretty().map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

pub fn import_config_json(path: &Path) -> Result<(Config, String), String> {
    let raw = crate::ui_actions::read_text_file(path)?;
    match Config::load_json(&raw) {
        Some((config, _)) => Ok((config, raw)),
        None => Err("Tệp này không phải cấu hình MS Key.".to_string()),
    }
}

struct WorkingDirGuard(Option<PathBuf>);

impl WorkingDirGuard {
    fn keep() -> Self {
        Self(std::env::current_dir().ok())
    }
}

impl Drop for WorkingDirGuard {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take()
            && let Err(err) = std::env::set_current_dir(&dir)
        {
            crate::crash::log_error(&format!("cannot return to {}: {err}", dir.display()));
        }
    }
}

fn run_file_dialog(
    owner: HWND,
    save: bool,
    flags: u32,
    filter: &[u16],
    def_ext: &str,
    initial: &str,
) -> Option<PathBuf> {
    let mut file_buf = vec![0u16; 1024];
    if !initial.is_empty() {
        for (i, ch) in initial.encode_utf16().take(file_buf.len() - 1).enumerate() {
            file_buf[i] = ch;
        }
    }
    let ext_w = to_wide(def_ext);
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = file_buf.as_mut_ptr();
    ofn.nMaxFile = file_buf.len() as u32;
    ofn.lpstrDefExt = ext_w.as_ptr();
    ofn.Flags = flags | OFN_NOCHANGEDIR;
    let _working_dir = WorkingDirGuard::keep();
    let ok = unsafe {
        if save {
            GetSaveFileNameW(&mut ofn)
        } else {
            GetOpenFileNameW(&mut ofn)
        }
    };
    if ok == 0 {
        return None;
    }
    let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&file_buf[..end])))
}

pub fn browse_file_dialog(owner: HWND, save: bool, filter: &[u16], def_ext: &str) -> Option<PathBuf> {
    let flags = if save {
        OFN_EXPLORER | OFN_OVERWRITEPROMPT
    } else {
        OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_HIDEREADONLY
    };
    run_file_dialog(owner, save, flags, filter, def_ext, "")
}

pub fn browse_sync_file_dialog(owner: HWND, current: &str) -> Option<PathBuf> {
    let filter = make_win_filter(&[("JSON files (*.json)", "*.json"), ("All files (*.*)", "*.*")]);
    run_file_dialog(owner, false, OFN_EXPLORER | OFN_HIDEREADONLY, &filter, "json", current)
}

pub fn make_win_filter(pairs: &[(&str, &str)]) -> Vec<u16> {
    let mut out = Vec::new();
    for (label, pattern) in pairs {
        out.extend(label.encode_utf16());
        out.push(0);
        out.extend(pattern.encode_utf16());
        out.push(0);
    }
    out.push(0);
    out
}

fn is_safe_clipboard_format(fmt: u32) -> bool {
    !matches!(fmt, 0 | 2 | 3 | 4 | 9 | 14 | 0x0081 | 0x0082 | 0x0083 | 0x008E)
        && !(0x0200..=0x03FF).contains(&fmt)
}

const CLIPBOARD_PASTE_SNAPSHOT_LIMIT: usize = 1024 * 1024;
const CLIPBOARD_BACKUP_LIMIT: usize = 256 * 1024 * 1024;

fn snapshot_current_clipboard_locked(limit: usize, all_or_nothing: bool) -> Option<ClipboardSnapshot> {
    let mut saved = Vec::new();
    let mut budget = limit;
    let mut fmt = 0u32;
    loop {
        fmt = unsafe { EnumClipboardFormats(fmt) };
        if fmt == 0 {
            break;
        }
        if !is_safe_clipboard_format(fmt) {
            continue;
        }
        let h = unsafe { GetClipboardData(fmt) };
        if h.is_null() {
            continue;
        }
        let sz = unsafe { GlobalSize(h) };
        if sz == 0 {
            continue;
        }
        let mut bytes = Vec::new();
        if sz > budget || bytes.try_reserve_exact(sz).is_err() {
            if all_or_nothing {
                return None;
            }
            continue;
        }
        let ptr_mem = unsafe { GlobalLock(h) } as *const u8;
        if ptr_mem.is_null() {
            continue;
        }
        bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr_mem, sz) });
        unsafe {
            GlobalUnlock(h);
        }
        budget -= sz;
        saved.push((fmt, bytes));
    }
    Some(saved)
}

fn put_on_open_clipboard(format: u32, bytes: &[u8]) -> bool {
    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        if hmem.is_null() {
            return false;
        }
        let dst = GlobalLock(hmem) as *mut u8;
        if dst.is_null() {
            GlobalFree(hmem);
            return false;
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
        GlobalUnlock(hmem);
        let accepted: HANDLE = SetClipboardData(format, hmem);
        if accepted.is_null() {
            GlobalFree(hmem);
        }
        !accepted.is_null()
    }
}

fn write_unicode_clipboard_locked(text: &str) -> bool {
    let bytes: Vec<u8> = to_wide(text).iter().flat_map(|unit| unit.to_ne_bytes()).collect();
    unsafe { EmptyClipboard() != 0 && put_on_open_clipboard(CF_UNICODETEXT, &bytes) }
}

fn write_snapshot_locked(items: &ClipboardSnapshot) {
    if unsafe { EmptyClipboard() } != 0 {
        for (format, bytes) in items {
            put_on_open_clipboard(*format, bytes);
        }
    }
}

fn try_restore(items: &ClipboardSnapshot) -> bool {
    let Some(_session) = ClipboardSession::open(1) else {
        return false;
    };
    write_snapshot_locked(items);
    true
}

pub fn restore_clipboard_now(items: ClipboardSnapshot) {
    if try_restore(&items) {
        return;
    }
    let sequence = clipboard_sequence();
    let worker = std::thread::Builder::new()
        .name("mskey-clipboard-restore".into())
        .spawn(move || {
            let until = Instant::now() + RESTORE_WINDOW;
            while clipboard_sequence() == sequence {
                if try_restore(&items) {
                    return;
                }
                if Instant::now() >= until {
                    crate::crash::log_error("the clipboard stayed locked, its content was not restored");
                    return;
                }
                std::thread::sleep(RESTORE_PAUSE);
            }
        });
    if let Err(err) = worker {
        crate::crash::log_error(&format!("cannot restore the clipboard: {err}"));
    }
}

impl ClipboardLoan {
    fn refuses_current_content(&self) -> bool {
        self.refused.is_some_and(|sequence| sequence == clipboard_sequence())
    }

    fn owner_items(&self) -> Option<&ClipboardSnapshot> {
        self.current
            .as_ref()
            .filter(|borrowed| borrowed.sequence == clipboard_sequence())
            .map(|borrowed| &borrowed.owner_items)
    }
}

fn snapshot_text(items: &ClipboardSnapshot) -> Option<String> {
    let (_, bytes) = items.iter().find(|(format, _)| *format == CF_UNICODETEXT)?;
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_ne_bytes(*pair)).collect();
    Some(from_wide_slice(&units))
}

pub fn backup_clipboard() -> Option<ClipboardSnapshot> {
    if let Some(items) = clipboard_loan(CLIPBOARD_ATTEMPTS)?.owner_items() {
        return Some(items.clone());
    }
    let _session = ClipboardSession::open(CLIPBOARD_ATTEMPTS)?;
    snapshot_current_clipboard_locked(CLIPBOARD_BACKUP_LIMIT, false)
}

pub fn clear_clipboard() -> bool {
    ClipboardSession::open(CLIPBOARD_ATTEMPTS)
        .is_some_and(|_session| unsafe { EmptyClipboard() } != 0)
}

fn read_text_locked() -> Option<String> {
    unsafe {
        let h = GetClipboardData(CF_UNICODETEXT);
        if h.is_null() {
            return None;
        }
        let units = GlobalSize(h) / 2;
        let text = GlobalLock(h) as *const u16;
        if text.is_null() {
            return None;
        }
        let out = (units > 0).then(|| from_wide_slice(std::slice::from_raw_parts(text, units)));
        GlobalUnlock(h);
        out
    }
}

pub fn read_clipboard_text() -> Option<String> {
    if let Some(items) = clipboard_loan(CLIPBOARD_ATTEMPTS)?.owner_items() {
        return snapshot_text(items);
    }
    let _session = ClipboardSession::open(CLIPBOARD_ATTEMPTS)?;
    read_text_locked()
}

pub fn write_clipboard_text(text: &str) -> bool {
    ClipboardSession::open(CLIPBOARD_ATTEMPTS)
        .is_some_and(|_session| write_unicode_clipboard_locked(text))
}

enum LoanStep {
    Done,
    ClipboardBusy,
}

fn return_clipboard(generation: u64) -> LoanStep {
    let Some(mut loan) = clipboard_loan(1) else {
        return LoanStep::ClipboardBusy;
    };
    if loan.generation != generation {
        return LoanStep::Done;
    }
    if loan.owner_items().is_none() {
        loan.current = None;
        return LoanStep::Done;
    }
    drop(loan);
    let Some(mut session) = ClipboardSession::open(1) else {
        return LoanStep::ClipboardBusy;
    };
    if session.loan.generation != generation {
        return LoanStep::Done;
    }
    let still_ours = session.loan.owner_items().is_some();
    if let Some(borrowed) = session.loan.current.take()
        && still_ours
        && read_text_locked().as_deref() == Some(borrowed.text.as_str())
    {
        write_snapshot_locked(&borrowed.owner_items);
    }
    LoanStep::Done
}

fn wait_until_target_reads_input(target: usize) {
    if target == 0 {
        return;
    }
    let mut reply = 0usize;
    unsafe {
        SendMessageTimeoutW(
            target as HWND,
            WM_NULL,
            0,
            0,
            SMTO_NORMAL,
            PASTE_TARGET_TIMEOUT_MS,
            &mut reply,
        );
    }
}

fn return_clipboard_after_paste(generation: u64, target: usize) {
    std::thread::sleep(PASTE_SETTLE);
    wait_until_target_reads_input(target);
    std::thread::sleep(PASTE_GRACE);
    let until = Instant::now() + RESTORE_WINDOW;
    while matches!(return_clipboard(generation), LoanStep::ClipboardBusy) {
        if Instant::now() >= until {
            crate::crash::log_error("the clipboard stayed locked after a paste, its content was not restored");
            return;
        }
        std::thread::sleep(RESTORE_PAUSE);
    }
}

fn lend_clipboard_to(text: &str) -> Option<u64> {
    if clipboard_loan(1).is_some_and(|loan| loan.refuses_current_content()) {
        return None;
    }
    let mut session = ClipboardSession::open(CLIPBOARD_ATTEMPTS)?;
    let still_lent = session.loan.owner_items().is_some();
    let snapshot = match session.loan.current.take() {
        Some(borrowed) if still_lent => Some(borrowed.owner_items),
        _ => snapshot_current_clipboard_locked(CLIPBOARD_PASTE_SNAPSHOT_LIMIT, true),
    };
    let Some(owner_items) = snapshot else {
        session.close().refused = Some(clipboard_sequence());
        return None;
    };
    if !write_unicode_clipboard_locked(text) {
        write_snapshot_locked(&owner_items);
        return None;
    }
    let mut loan = session.close();
    loan.generation += 1;
    loan.current = Some(BorrowedClipboard {
        owner_items,
        text: text.to_string(),
        sequence: clipboard_sequence(),
    });
    Some(loan.generation)
}

pub fn write_clipboard_for_paste_with_restore(text: &str) -> bool {
    let Some(generation) = lend_clipboard_to(text) else {
        return false;
    };
    let target = unsafe { GetForegroundWindow() } as usize;
    let worker = std::thread::Builder::new()
        .name("mskey-clipboard-return".into())
        .spawn(move || return_clipboard_after_paste(generation, target));
    if let Err(err) = worker {
        crate::crash::log_error(&format!("cannot restore the clipboard: {err}"));
        return_clipboard(generation);
        return false;
    }
    true
}

pub fn focused_control() -> HWND {
    let mut gti: GUITHREADINFO = unsafe { std::mem::zeroed() };
    gti.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    if unsafe { GetGUIThreadInfo(0, &mut gti) } == 0 {
        return ptr::null_mut();
    }
    gti.hwndFocus
}

pub fn has_selected_suffix(focus: HWND) -> bool {
    if focus.is_null() || crate::uia::is_password_focused() {
        return false;
    }
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(focus, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return false;
    }
    let class = String::from_utf16_lossy(&buf[..len as usize]).to_ascii_lowercase();
    if class != "edit" && !class.starts_with("richedit") {
        return crate::uia::has_selected_text();
    }
    if unsafe { GetWindowLongW(focus, GWL_STYLE) } as u32 & 0x0020 != 0 {
        return false;
    }
    let mut range = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            focus,
            windows_sys::Win32::UI::Controls::EM_GETSEL,
            0,
            0,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            5,
            &mut range,
        )
    };
    let start = range as u16;
    let end = (range >> 16) as u16;
    ok != 0 && start > 0 && end > start
}

pub fn is_focused_password_field(focus: HWND) -> bool {
    if crate::uia::is_password_focused() {
        return true;
    }
    if focus.is_null() {
        return false;
    }
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(focus, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return false;
    }
    let cls = String::from_utf16_lossy(&buf[..len as usize]).to_ascii_lowercase();
    if !cls.contains("edit") {
        return false;
    }
    let style = unsafe { GetWindowLongW(focus, GWL_STYLE) } as u32;
    if (style & 0x0020) != 0 {
        return true;
    }
    let mut pw_char: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            focus,
            0x00D2,
            0,
            0,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            15,
            &mut pw_char,
        )
    };
    ok != 0 && pw_char != 0
}

pub fn is_foreground_layout_us() -> bool {
    let fg = unsafe { GetForegroundWindow() };
    let tid = if fg.is_null() {
        0
    } else {
        unsafe { GetWindowThreadProcessId(fg, ptr::null_mut()) }
    };
    let hkl = unsafe { GetKeyboardLayout(tid) } as usize;
    let primary = (hkl as u16) & 0x03FF;
    primary == 0 || primary == 0x09
}

#[derive(Clone, Copy)]
struct TapHotkeyState {
    shift_held: bool,
    down_alone: bool,
    press_at: Option<Instant>,
    last_tap_at: Option<Instant>,
    ctrl_space_held: bool,
}

impl TapHotkeyState {
    const fn new() -> Self {
        Self {
            shift_held: false,
            down_alone: false,
            press_at: None,
            last_tap_at: None,
            ctrl_space_held: false,
        }
    }
}

thread_local! {
    static TAP_STATE: RefCell<TapHotkeyState> = const { RefCell::new(TapHotkeyState::new()) };
}

pub fn update_shift_tap_state(
    vk: u16,
    is_down: bool,
    is_up: bool,
    ctrl: bool,
    alt: bool,
    win: bool,
) -> bool {
    let is_shift = matches!(vk, 0x10 | 0xA0 | 0xA1);
    TAP_STATE.with(|cell| {
        let mut t = cell.borrow_mut();
        if vk == 0x20 && is_up || matches!(vk, 0x11 | 0xA2 | 0xA3) && is_up {
            t.ctrl_space_held = false;
        }
        if is_down {
            if is_shift && !ctrl && !alt && !win {
                if !t.shift_held {
                    t.shift_held = true;
                    t.down_alone = true;
                    t.press_at = Some(Instant::now());
                }
            } else {
                t.down_alone = false;
                t.last_tap_at = None;
            }
            return false;
        }
        if is_up && is_shift {
            let held_ok = t.press_at.is_some_and(|p| p.elapsed().as_millis() <= 350);
            let valid = t.down_alone && held_ok && !ctrl && !alt && !win;
            t.shift_held = false;
            t.down_alone = false;
            t.press_at = None;
            if valid {
                if t.last_tap_at.is_some_and(|prev| prev.elapsed().as_millis() <= 400) {
                    t.last_tap_at = None;
                    return true;
                }
                t.last_tap_at = Some(Instant::now());
            } else {
                t.last_tap_at = None;
            }
        }
        false
    })
}

pub fn take_fresh_ctrl_space_press() -> bool {
    TAP_STATE.with(|c| {
        let mut t = c.borrow_mut();
        let fresh = !t.ctrl_space_held;
        t.ctrl_space_held = true;
        fresh
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_ALL_ACCESS, REG_DWORD, REG_OPTION_VOLATILE, RegCreateKeyExW,
        RegDeleteKeyW, RegSetValueExW,
    };
    use windows_sys::Win32::System::StationsAndDesktops::{
        CreateDesktopW, CreateWindowStationW, SetProcessWindowStation, SetThreadDesktop,
    };

    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};

    const CLIPBOARD_CHILD: &str = "MSKEY_TEST_PRIVATE_CLIPBOARD";
    const FULL_ACCESS: u32 = 0x1000_0000;

    fn enter_private_clipboard() {
        unsafe {
            let station = CreateWindowStationW(ptr::null(), 0, FULL_ACCESS, ptr::null());
            assert!(!station.is_null());
            assert_ne!(SetProcessWindowStation(station), 0);
            let name = to_wide("mskey-test");
            let desktop =
                CreateDesktopW(name.as_ptr(), ptr::null(), ptr::null(), 0, FULL_ACCESS, ptr::null());
            assert!(!desktop.is_null());
            assert_ne!(SetThreadDesktop(desktop), 0);
        }
    }

    fn clipboard_text_on_screen() -> Option<String> {
        let _session = ClipboardSession::open(50).unwrap();
        read_text_locked()
    }

    fn put_raw_text(units: &[u16]) {
        let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_ne_bytes()).collect();
        let _session = ClipboardSession::open(50).unwrap();
        assert_ne!(unsafe { EmptyClipboard() }, 0);
        assert!(put_on_open_clipboard(CF_UNICODETEXT, &bytes));
    }

    fn exercise_private_clipboard() {
        enter_private_clipboard();
        assert!(write_clipboard_text("đoạn văn"));

        assert!(write_clipboard_for_paste_with_restore("ê"));
        assert_eq!(clipboard_text_on_screen().as_deref(), Some("ê"));
        assert_eq!(read_clipboard_text().as_deref(), Some("đoạn văn"));
        assert!(write_clipboard_for_paste_with_restore("ế"));
        assert_eq!(clipboard_text_on_screen().as_deref(), Some("ế"));
        std::thread::sleep(PASTE_SETTLE / 2);
        assert_eq!(clipboard_text_on_screen().as_deref(), Some("ế"));
        std::thread::sleep(PASTE_SETTLE + PASTE_GRACE * 4);
        assert_eq!(clipboard_text_on_screen().as_deref(), Some("đoạn văn"));

        assert!(write_clipboard_for_paste_with_restore("á"));
        put_raw_text(&to_wide("mới chép"));
        assert_eq!(read_clipboard_text().as_deref(), Some("mới chép"));
        let generation = lend_clipboard_to("à").unwrap();
        assert!(matches!(return_clipboard(generation), LoanStep::Done));
        assert_eq!(clipboard_text_on_screen().as_deref(), Some("mới chép"));

        let generation = lend_clipboard_to("ạ").unwrap();
        let (opened, wait_opened) = std::sync::mpsc::channel();
        let (release, wait_release) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let class = to_wide("STATIC");
            unsafe {
                let window = CreateWindowExW(
                    0, class.as_ptr(), ptr::null(), 0, 0, 0, 0, 0, HWND_MESSAGE,
                    ptr::null_mut(), ptr::null_mut(), ptr::null(),
                );
                assert!(!window.is_null());
                assert_ne!(OpenClipboard(window), 0);
                opened.send(()).unwrap();
                wait_release.recv().unwrap();
                CloseClipboard();
                DestroyWindow(window);
            }
        });
        wait_opened.recv().unwrap();
        assert!(matches!(return_clipboard(generation), LoanStep::ClipboardBusy));
        assert_eq!(read_clipboard_text().as_deref(), Some("mới chép"));
        release.send(()).unwrap();
        holder.join().unwrap();
        assert!(matches!(return_clipboard(generation), LoanStep::Done));
        assert_eq!(clipboard_text_on_screen().as_deref(), Some("mới chép"));

        let generation = lend_clipboard_to("ã").unwrap();
        let busy = clipboard_loan(1).unwrap();
        assert!(read_clipboard_text().is_none());
        assert!(lend_clipboard_to("ả").is_none());
        drop(busy);
        assert!(matches!(return_clipboard(generation), LoanStep::Done));
        assert_eq!(clipboard_text_on_screen().as_deref(), Some("mới chép"));

        let too_long = vec![0x0061; 1024 * 1024 / 2 + 1];
        put_raw_text(&too_long);
        assert!(!clipboard_loan(1).unwrap().refuses_current_content());
        assert!(!write_clipboard_for_paste_with_restore("ả"));
        assert!(clipboard_loan(1).unwrap().refuses_current_content());
        {
            let _reader = ClipboardSession::open(50).unwrap();
            assert_eq!(unsafe { GlobalSize(GetClipboardData(CF_UNICODETEXT)) }, too_long.len() * 2);
        }
        assert!(lend_clipboard_to("ả").is_none());
        put_raw_text(&to_wide("ngắn"));
        let generation = lend_clipboard_to("ả").unwrap();
        assert!(matches!(return_clipboard(generation), LoanStep::Done));
        assert_eq!(clipboard_text_on_screen().as_deref(), Some("ngắn"));

        put_raw_text(&[0x0061; 64]);
        let text = read_clipboard_text().unwrap();
        assert!(text.len() < 4096 && text.starts_with(&"a".repeat(63)), "{}", text.len());
    }

    #[test]
    fn a_paste_through_the_clipboard_gives_the_copied_content_back() {
        if std::env::var_os(CLIPBOARD_CHILD).is_some() {
            exercise_private_clipboard();
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "platform_extra::tests::a_paste_through_the_clipboard_gives_the_copied_content_back",
                "--nocapture",
            ])
            .env(CLIPBOARD_CHILD, "1")
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success() && log.contains("1 passed"), "{log}");
    }

    #[test]
    fn a_registry_change_wakes_the_time_zone_watcher() {
        let path = to_wide(&format!("Software\\MSKeyTest-{}", std::process::id()));
        let mut key: HKEY = ptr::null_mut();
        let created = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                path.as_ptr(),
                0,
                ptr::null(),
                REG_OPTION_VOLATILE,
                KEY_ALL_ACCESS,
                ptr::null(),
                &mut key,
                ptr::null_mut(),
            )
        };
        assert_eq!(created, 0);
        let watched = key as usize;
        let (done, woke) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(wait_for_key_change(watched as HKEY)));
        std::thread::sleep(Duration::from_millis(100));
        assert!(woke.try_recv().is_err());
        let name = to_wide("Bias");
        unsafe {
            RegSetValueExW(key, name.as_ptr(), 0, REG_DWORD, [1u8, 0, 0, 0].as_ptr(), 4);
        }
        let signalled = woke.recv_timeout(Duration::from_secs(5));
        unsafe {
            RegDeleteKeyW(HKEY_CURRENT_USER, path.as_ptr());
            RegCloseKey(key);
        }
        assert_eq!(signalled, Ok(true));
    }

    #[test]
    fn json_import_uses_the_tolerant_loader_and_migrates() {
        let path = std::env::temp_dir().join(format!("mskey-import-{}.json", std::process::id()));
        let old = "\u{FEFF}{\"show_switch_osd\":true,\"input_method\":\"FutureMethod\",\
            \"macros\":[{\"shortcut\":\"vn\",\"expansion\":\"Việt Nam\"}]}";
        std::fs::write(&path, old).unwrap();
        let imported = import_config_json(&path);
        std::fs::write(&path, "not json").unwrap();
        let rejected = import_config_json(&path);
        std::fs::remove_file(&path).unwrap();
        let (imported, _) = imported.unwrap();
        assert!(!imported.show_switch_osd);
        assert_eq!(imported.config_version, Config::default().config_version);
        assert_eq!(imported.macros.len(), 1);
        assert_eq!(rejected.unwrap_err(), "Tệp này không phải cấu hình MS Key.");
        assert!(import_config_json(&path).is_err());
    }

    #[test]
    fn a_click_while_shift_is_held_is_not_a_shift_tap() {
        let shift = |down: bool| update_shift_tap_state(0xA0, down, !down, false, false, false);
        let click = || update_shift_tap_state(0x01, true, false, false, false, false);
        for _ in 0..3 {
            assert!(!shift(true));
            assert!(!click());
            assert!(!shift(false));
        }
        assert!(!shift(true));
        assert!(!shift(false));
        assert!(!shift(true));
        assert!(shift(false));
    }
}
