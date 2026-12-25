use std::cell::Cell;
use std::ffi::c_void;
use std::mem::transmute;
use std::ptr::null_mut;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::SysFreeString;
use windows_sys::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows_sys::core::GUID;

const CLSID_CUI_AUTOMATION: GUID = GUID {
    data1: 0xff48dba4,
    data2: 0x60ef,
    data3: 0x4201,
    data4: [0xaa, 0x87, 0x54, 0x10, 0x3e, 0xef, 0x59, 0x4e],
};

const IID_IUI_AUTOMATION: GUID = GUID {
    data1: 0x30cbe57d,
    data2: 0xd9d0,
    data3: 0x452a,
    data4: [0xab, 0x13, 0x7a, 0xc5, 0xac, 0x48, 0x25, 0xee],
};

type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
type GetFocusedElementFn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32;
type GetCurrentControlTypeFn = unsafe extern "system" fn(*mut c_void, *mut i32) -> i32;
type GetCurrentBstrFn = unsafe extern "system" fn(*mut c_void, *mut *const u16) -> i32;
type GetCurrentIsPasswordFn = unsafe extern "system" fn(*mut c_void, *mut i32) -> i32;

const UIA_EDIT_CONTROL_TYPE_ID: i32 = 50004;

static IS_PASSWORD: AtomicBool = AtomicBool::new(false);
static IS_BROWSER_OMNIBOX: AtomicBool = AtomicBool::new(false);
static PENDING: AtomicBool = AtomicBool::new(false);
static FOLLOW_UP: AtomicBool = AtomicBool::new(false);
const RECHECK_AFTER: [Duration; 3] = [
    Duration::from_millis(100),
    Duration::from_millis(400),
    Duration::from_millis(1000),
];
const TYPING_CHECK_INTERVAL: Duration = Duration::from_millis(250);

thread_local! {
    static LAST_TYPING_CHECK: Cell<Option<Instant>> = const { Cell::new(None) };
}
static WORKER: OnceLock<Thread> = OnceLock::new();

pub fn start() {
    if WORKER.get().is_none()
        && let Ok(handle) = thread::Builder::new().name("mskey-uia".to_string()).spawn(worker_loop)
    {
        let _ = WORKER.set(handle.thread().clone());
    }
}

pub fn notify_focus_check() {
    FOLLOW_UP.store(true, Ordering::Release);
    request_check();
}

pub fn notify_focus_moved() {
    request_check();
}

pub fn notify_typing() {
    let now = Instant::now();
    if typing_check_due(LAST_TYPING_CHECK.get(), now) {
        LAST_TYPING_CHECK.set(Some(now));
        request_check();
    }
}

fn typing_check_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|at| now.saturating_duration_since(at) >= TYPING_CHECK_INTERVAL)
}

fn request_check() {
    PENDING.store(true, Ordering::Release);
    if let Some(worker) = WORKER.get() {
        worker.unpark();
    }
}

pub fn reset_cached() {
    IS_PASSWORD.store(false, Ordering::Release);
    IS_BROWSER_OMNIBOX.store(false, Ordering::Release);
    notify_focus_check();
}

pub fn is_password_focused() -> bool {
    IS_PASSWORD.load(Ordering::Acquire)
}

pub fn is_browser_omnibox() -> bool {
    IS_BROWSER_OMNIBOX.load(Ordering::Acquire)
}

#[derive(Default)]
struct RecheckPlan {
    started: Option<Instant>,
    done: usize,
}

impl RecheckPlan {
    fn restart(&mut self, now: Instant) {
        self.started = Some(now);
        self.done = 0;
    }

    fn time_left(&self, now: Instant) -> Option<Duration> {
        let due = self.started? + *RECHECK_AFTER.get(self.done)?;
        Some(due.saturating_duration_since(now))
    }

    fn take_due(&mut self, now: Instant) -> bool {
        let mut due = false;
        while self.time_left(now) == Some(Duration::ZERO) {
            self.done += 1;
            due = true;
        }
        due
    }
}

fn wait_for_check(plan: &mut RecheckPlan) -> bool {
    loop {
        if PENDING.swap(false, Ordering::AcqRel) {
            thread::sleep(Duration::from_millis(8));
            while PENDING.swap(false, Ordering::AcqRel) {
                thread::sleep(Duration::from_millis(10));
            }
            let requested = FOLLOW_UP.swap(false, Ordering::AcqRel);
            if requested {
                plan.restart(Instant::now());
            }
            return requested;
        }
        let now = Instant::now();
        if plan.take_due(now) {
            return false;
        }
        match plan.time_left(now) {
            Some(left) => thread::park_timeout(left),
            None => thread::park(),
        }
    }
}

fn flags_to_store(found: Option<(bool, bool)>, requested: bool) -> Option<(bool, bool)> {
    found.or(requested.then_some((false, false)))
}

fn worker_loop() {
    let co_hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) };
    if co_hr < 0 {
        return;
    }

    let mut automation: *mut c_void = null_mut();
    let mut plan = RecheckPlan::default();

    loop {
        let requested = wait_for_check(&mut plan);

        if automation.is_null() {
            automation = create_automation();
        }
        if !automation.is_null() {
            let found = unsafe { query_focused_flags(automation) };
            if let Some((is_pw, is_omni)) = flags_to_store(found, requested) {
                IS_PASSWORD.store(is_pw, Ordering::Release);
                IS_BROWSER_OMNIBOX.store(is_omni, Ordering::Release);
            }
        }
    }
}

fn create_automation() -> *mut c_void {
    let mut ptr: *mut c_void = null_mut();
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_CUI_AUTOMATION,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_IUI_AUTOMATION,
            &mut ptr,
        )
    };
    if hr >= 0 { ptr } else { null_mut() }
}

unsafe fn vtable_slot(obj: *mut c_void, slot: usize) -> *const c_void {
    unsafe {
        let vtbl = *(obj as *const *const *const c_void);
        *vtbl.add(slot)
    }
}

unsafe fn release_com(obj: *mut c_void) {
    if obj.is_null() {
        return;
    }
    unsafe {
        let func = transmute::<*const c_void, ReleaseFn>(vtable_slot(obj, 2));
        let _ = func(obj);
    }
}

unsafe fn read_and_free_bstr(bstr: *const u16) -> String {
    if bstr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while len < 512 && *bstr.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(bstr, len));
        SysFreeString(bstr);
        s
    }
}

unsafe fn query_focused_bstr(element: *mut c_void, slot: usize) -> String {
    let mut bstr: *const u16 = std::ptr::null();
    let hr = unsafe {
        let func = transmute::<*const c_void, GetCurrentBstrFn>(vtable_slot(element, slot));
        func(element, &mut bstr)
    };
    if hr >= 0 {
        unsafe { read_and_free_bstr(bstr) }
    } else {
        if !bstr.is_null() {
            unsafe { SysFreeString(bstr) };
        }
        String::new()
    }
}

unsafe fn query_focused_flags(automation: *mut c_void) -> Option<(bool, bool)> {
    let mut element: *mut c_void = null_mut();
    let hr = unsafe {
        let get_focused = transmute::<*const c_void, GetFocusedElementFn>(vtable_slot(automation, 8));
        get_focused(automation, &mut element)
    };
    if hr < 0 || element.is_null() {
        if !element.is_null() {
            unsafe { release_com(element) };
        }
        return None;
    }

    let mut is_password: i32 = 0;
    let pw_hr = unsafe {
        let get_pw = transmute::<*const c_void, GetCurrentIsPasswordFn>(vtable_slot(element, 35));
        get_pw(element, &mut is_password)
    };
    if pw_hr < 0 {
        unsafe { release_com(element) };
        return None;
    }
    let is_pw = is_password != 0;

    let mut ctrl_type: i32 = 0;
    let ct_hr = unsafe {
        let get_ct = transmute::<*const c_void, GetCurrentControlTypeFn>(vtable_slot(element, 21));
        get_ct(element, &mut ctrl_type)
    };
    let is_omni = if !is_pw && ct_hr >= 0 && ctrl_type == UIA_EDIT_CONTROL_TYPE_ID {
        let cls = unsafe { query_focused_bstr(element, 30) };
        if cls == "OmniboxViewViews" {
            true
        } else {
            let auto_id = unsafe { query_focused_bstr(element, 29) };
            auto_id == "urlbar-input"
        }
    } else {
        false
    };

    unsafe { release_com(element) };
    Some((is_pw, is_omni))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_focus_change_after_a_slow_page_load_is_checked_again() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut plan = RecheckPlan::default();
        assert_eq!(plan.time_left(start), None);
        assert!(!plan.take_due(start));

        plan.restart(start);
        assert_eq!(plan.time_left(start), Some(Duration::from_millis(100)));
        assert!(!plan.take_due(at(99)));
        assert!(plan.take_due(at(100)));
        assert!(!plan.take_due(at(101)));
        assert!(plan.take_due(at(400)));
        assert!(plan.take_due(at(1000)));
        assert_eq!(plan.time_left(at(1001)), None);

        plan.restart(start);
        assert!(plan.take_due(at(5000)));
        assert!(!plan.take_due(at(5001)));
    }

    #[test]
    fn a_failed_repeat_query_keeps_the_known_password_flag() {
        assert_eq!(flags_to_store(None, false), None);
        assert_eq!(flags_to_store(None, true), Some((false, false)));
        assert_eq!(flags_to_store(Some((true, false)), false), Some((true, false)));
    }

    #[test]
    fn typing_asks_for_a_check_at_most_once_per_interval() {
        let start = Instant::now();
        assert!(typing_check_due(None, start));
        assert!(!typing_check_due(Some(start), start + Duration::from_millis(249)));
        assert!(typing_check_due(Some(start), start + TYPING_CHECK_INTERVAL));
    }
}
