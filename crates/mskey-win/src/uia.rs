use std::cell::Cell;
use std::ffi::c_void;
use std::mem::transmute;
use std::ptr::null_mut;
use std::sync::{Condvar, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::SysFreeString;
use windows_sys::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::UI::Accessibility::{
    TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, UIA_TextPatternId,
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

const IID_TEXT_PATTERN: GUID = GUID::from_u128(0x32eba289_3583_42c9_9c59_3b6d9a1e9b6a);

type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
type GetObjectFn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32;
type GetIntFn = unsafe extern "system" fn(*mut c_void, *mut i32) -> i32;
type GetPatternAsFn = unsafe extern "system" fn(*mut c_void, i32, *const GUID, *mut *mut c_void) -> i32;
type GetRangeFn = unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> i32;
type CompareEndpointsFn = unsafe extern "system" fn(*mut c_void, i32, *mut c_void, i32, *mut i32) -> i32;
type GetCurrentBstrFn = unsafe extern "system" fn(*mut c_void, *mut *const u16) -> i32;

const UIA_EDIT_CONTROL_TYPE_ID: i32 = 50004;

static IS_PASSWORD: AtomicBool = AtomicBool::new(false);
static OMNIBOX_GENERATION: AtomicUsize = AtomicUsize::new(usize::MAX);
static REQUESTS: CheckRequests = CheckRequests::new();
const RECHECK_AFTER: [Duration; 3] = [
    Duration::from_millis(100),
    Duration::from_millis(400),
    Duration::from_millis(1000),
];
const TYPING_CHECK_INTERVAL: Duration = Duration::from_millis(250);
const PASSIVE_CHECK_INTERVAL: Duration = Duration::from_millis(150);

struct CheckRequests {
    pending: AtomicBool,
    follow_up: AtomicBool,
    generation: AtomicUsize,
    may_wait: AtomicBool,
    completed: Mutex<usize>,
    ready: Condvar,
}

impl CheckRequests {
    const fn new() -> Self {
        Self {
            pending: AtomicBool::new(false),
            follow_up: AtomicBool::new(false),
            generation: AtomicUsize::new(0),
            may_wait: AtomicBool::new(false),
            completed: Mutex::new(0),
            ready: Condvar::new(),
        }
    }

    fn ask(&self, follow_up: bool) {
        if follow_up {
            self.generation.fetch_add(1, Ordering::AcqRel);
            self.may_wait.store(true, Ordering::Release);
            self.follow_up.store(true, Ordering::Release);
        }
        self.pending.store(true, Ordering::Release);
    }

    fn complete(&self, generation: usize) {
        *self.completed.lock().unwrap_or_else(|e| e.into_inner()) = generation;
        self.ready.notify_all();
    }

    fn current(&self, timeout: Duration, startup_timeout: Duration) -> bool {
        let generation = self.generation.load(Ordering::Acquire);
        let Ok(done) = self.completed.try_lock() else { return false };
        if *done == generation {
            return true;
        }
        if !self.may_wait.swap(false, Ordering::AcqRel) {
            return false;
        }
        let timeout = if *done == 0 { startup_timeout } else { timeout };
        let Ok((done, _)) = self.ready.wait_timeout_while(done, timeout, |n| *n != generation)
        else { return false };
        *done == generation && self.generation.load(Ordering::Acquire) == generation
    }
}

#[cfg(test)]
pub mod test_requests {
    use std::cell::RefCell;

    thread_local! {
        static ASKED: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    }

    pub fn note(follow_up: bool) {
        ASKED.with_borrow_mut(|asked| asked.push(follow_up));
    }

    pub fn take() -> Vec<bool> {
        ASKED.take()
    }
}

thread_local! {
    static LAST_TYPING_CHECK: Cell<Option<Instant>> = const { Cell::new(None) };
}
static WORKER: OnceLock<Thread> = OnceLock::new();
static SELECTION: OnceLock<SyncSender<SyncSender<bool>>> = OnceLock::new();
const SELECTION_TIMEOUT: Duration = Duration::from_millis(6);

pub fn start() {
    if WORKER.get().is_none()
        && let Ok(handle) = thread::Builder::new().name("mskey-uia".to_string()).spawn(worker_loop)
    {
        let _ = WORKER.set(handle.thread().clone());
    }
    SELECTION.get_or_init(|| {
        let (tx, rx) = sync_channel(0);
        let _ = thread::Builder::new()
            .name("mskey-selection".into())
            .spawn(move || selection_worker(rx));
        tx
    });
}

pub fn has_selected_text() -> bool {
    !is_password_focused() && SELECTION.get().is_some_and(|tx| request_selection(tx, SELECTION_TIMEOUT))
}

fn request_selection(tx: &SyncSender<SyncSender<bool>>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let (reply, rx) = sync_channel(1);
    tx.try_send(reply).is_ok()
        && rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap_or(false)
        && Instant::now() <= deadline
}

fn selection_worker(rx: Receiver<SyncSender<bool>>) {
    if unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) } < 0 {
        return;
    }
    let automation = create_automation();
    if !automation.is_null() {
        for reply in rx {
            let selected = unsafe { query_selection(automation) }.unwrap_or(false);
            let _ = reply.try_send(selected);
        }
        unsafe { release_com(automation) };
    }
    unsafe { CoUninitialize() };
}

pub fn notify_focus_check() {
    request_check(true);
}

pub fn notify_focus_moved() {
    request_check(false);
}

pub fn notify_typing() {
    let now = Instant::now();
    if typing_check_due(LAST_TYPING_CHECK.get(), now) {
        LAST_TYPING_CHECK.set(Some(now));
        request_check(false);
    }
}

fn typing_check_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|at| now.saturating_duration_since(at) >= TYPING_CHECK_INTERVAL)
}

fn request_check(follow_up: bool) {
    #[cfg(test)]
    test_requests::note(follow_up);
    REQUESTS.ask(follow_up);
    if let Some(worker) = WORKER.get() {
        worker.unpark();
    }
}

pub fn reset_cached() {
    IS_PASSWORD.store(false, Ordering::Release);
    OMNIBOX_GENERATION.store(usize::MAX, Ordering::Release);
    notify_focus_check();
}

pub fn is_password_focused() -> bool {
    IS_PASSWORD.load(Ordering::Acquire)
}

pub fn is_browser_omnibox() -> bool {
    OMNIBOX_GENERATION.load(Ordering::Acquire) == REQUESTS.generation.load(Ordering::Acquire)
}

pub fn recent_omnibox_focus() -> bool {
    WORKER.get().is_some()
        && REQUESTS.current(Duration::from_millis(30), Duration::from_millis(75))
        && is_browser_omnibox()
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

fn passive_check_wait(last_query: Option<Instant>, now: Instant) -> Duration {
    last_query.map_or(Duration::ZERO, |at| {
        PASSIVE_CHECK_INTERVAL.saturating_sub(now.saturating_duration_since(at))
    })
}

fn wait_for_check(
    requests: &CheckRequests,
    plan: &mut RecheckPlan,
    last_query: Option<Instant>,
) -> bool {
    loop {
        let now = Instant::now();
        let passive_wait = requests
            .pending
            .load(Ordering::Acquire)
            .then(|| passive_check_wait(last_query, now));
        if passive_wait
            .is_some_and(|wait| wait.is_zero() || requests.follow_up.load(Ordering::Acquire))
        {
            thread::sleep(Duration::from_millis(8));
            requests.pending.store(false, Ordering::Release);
            let requested = requests.follow_up.swap(false, Ordering::AcqRel);
            if requested {
                plan.restart(Instant::now());
            }
            return requested;
        }
        if plan.take_due(now) {
            return false;
        }
        match plan.time_left(now).into_iter().chain(passive_wait).min() {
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
    let mut last_query = None;

    loop {
        let requested = wait_for_check(&REQUESTS, &mut plan, last_query);
        let generation = REQUESTS.generation.load(Ordering::Acquire);

        if automation.is_null() {
            automation = create_automation();
        }
        if !automation.is_null() {
            let found = unsafe { query_focused_flags(automation) };
            if generation == REQUESTS.generation.load(Ordering::Acquire)
                && let Some((is_pw, is_omni)) = flags_to_store(found, requested)
            {
                IS_PASSWORD.store(is_pw, Ordering::Release);
                OMNIBOX_GENERATION.store(if is_omni { generation } else { usize::MAX }, Ordering::Release);
            }
            last_query = Some(Instant::now());
        }
        if requested {
            REQUESTS.complete(generation);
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

struct ComPtr(*mut c_void);

impl Drop for ComPtr {
    fn drop(&mut self) {
        unsafe { release_com(self.0) };
    }
}

unsafe fn com_result(query: impl FnOnce(*mut *mut c_void) -> i32) -> Option<ComPtr> {
    let mut ptr = ComPtr(null_mut());
    let hr = query(&mut ptr.0);
    (hr >= 0 && !ptr.0.is_null()).then_some(ptr)
}

unsafe fn focused_element(automation: *mut c_void) -> Option<(ComPtr, bool)> {
    unsafe {
        let get_focused = transmute::<*const c_void, GetObjectFn>(vtable_slot(automation, 8));
        let element = com_result(|out| get_focused(automation, out))?;
        let get_password = transmute::<*const c_void, GetIntFn>(vtable_slot(element.0, 35));
        let mut password = 0;
        (get_password(element.0, &mut password) >= 0).then_some((element, password != 0))
    }
}

unsafe fn query_selection(automation: *mut c_void) -> Option<bool> {
    unsafe {
        let (element, false) = focused_element(automation)? else { return None };
        let get_pattern = transmute::<*const c_void, GetPatternAsFn>(vtable_slot(element.0, 14));
        let pattern = com_result(|out| get_pattern(element.0, UIA_TextPatternId, &IID_TEXT_PATTERN, out))?;
        let get_selection = transmute::<*const c_void, GetObjectFn>(vtable_slot(pattern.0, 5));
        let ranges = com_result(|out| get_selection(pattern.0, out))?;
        let get_length = transmute::<*const c_void, GetIntFn>(vtable_slot(ranges.0, 3));
        let mut count = 0;
        if get_length(ranges.0, &mut count) < 0 || count != 1 {
            return None;
        }
        let get_range = transmute::<*const c_void, GetRangeFn>(vtable_slot(ranges.0, 4));
        let range = com_result(|out| get_range(ranges.0, 0, out))?;
        let compare = transmute::<*const c_void, CompareEndpointsFn>(vtable_slot(range.0, 5));
        let mut order = 0;
        let start = TextPatternRangeEndpoint_Start;
        let hr = compare(range.0, start, range.0, TextPatternRangeEndpoint_End, &mut order);
        if hr < 0 || order >= 0 {
            return None;
        }
        let get_document = transmute::<*const c_void, GetObjectFn>(vtable_slot(pattern.0, 7));
        let document = com_result(|out| get_document(pattern.0, out))?;
        let hr = compare(range.0, start, document.0, start, &mut order);
        (hr >= 0).then_some(order > 0)
    }
}

unsafe fn query_focused_flags(automation: *mut c_void) -> Option<(bool, bool)> {
    let (focused, is_pw) = unsafe { focused_element(automation) }?;
    let element = focused.0;
    let mut ctrl_type: i32 = 0;
    let ct_hr = unsafe {
        let get_ct = transmute::<*const c_void, GetIntFn>(vtable_slot(element, 21));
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

    Some((is_pw, is_omni))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_focus_ignores_old_replies_and_can_only_delay_one_edit() {
        let checks = CheckRequests::new();
        assert!(checks.current(Duration::ZERO, Duration::ZERO));
        checks.ask(true);
        checks.ask(false);
        checks.ask(true);
        checks.complete(1);
        assert!(!checks.current(Duration::ZERO, Duration::ZERO));
        assert!(!checks.may_wait.load(Ordering::Acquire));
        checks.ask(false);
        assert!(!checks.may_wait.load(Ordering::Acquire));
        checks.complete(2);
        assert!(checks.current(Duration::ZERO, Duration::ZERO));
        checks.ask(true);
        thread::scope(|scope| {
            scope.spawn(|| {
                let deadline = Instant::now() + Duration::from_secs(1);
                while checks.may_wait.load(Ordering::Acquire) && Instant::now() < deadline {
                    thread::yield_now();
                }
                checks.complete(3);
            });
            assert!(checks.current(Duration::from_secs(1), Duration::ZERO));
        });
    }

    #[test]
    fn selection_checks_do_not_queue_behind_a_busy_worker_or_reuse_late_replies() {
        let (busy, _idle) = sync_channel(0);
        assert!(!request_selection(&busy, SELECTION_TIMEOUT));

        let (tx, rx) = sync_channel(1);
        assert!(!request_selection(&tx, Duration::ZERO));
        let late = rx.try_recv().unwrap();
        assert!(late.try_send(true).is_err());
        let worker = thread::spawn(move || {
            for selected in [false, true] {
                rx.recv().unwrap().try_send(selected).unwrap();
            }
        });
        assert!(!request_selection(&tx, Duration::from_secs(2)));
        assert!(request_selection(&tx, Duration::from_secs(2)));
        worker.join().unwrap();
        assert!(!request_selection(&tx, SELECTION_TIMEOUT));
    }

    #[test]
    fn selection_requires_one_nonempty_range_after_a_prefix_outside_password_fields() {
        #[repr(C)]
        struct Mock {
            slots: *const *const c_void,
            next: *mut c_void,
            value: i32,
        }
        unsafe extern "system" fn release(_: *mut c_void) -> u32 { 0 }
        unsafe extern "system" fn child(obj: *mut c_void, out: *mut *mut c_void) -> i32 {
            unsafe { *out = (*obj.cast::<Mock>()).next };
            0
        }
        unsafe extern "system" fn value(obj: *mut c_void, out: *mut i32) -> i32 {
            unsafe { *out = (*obj.cast::<Mock>()).value };
            0
        }
        unsafe extern "system" fn pattern(obj: *mut c_void, id: i32, _: *const GUID, out: *mut *mut c_void) -> i32 {
            if id != UIA_TextPatternId { return -1 }
            unsafe { child(obj, out) }
        }
        unsafe extern "system" fn range(obj: *mut c_void, index: i32, out: *mut *mut c_void) -> i32 {
            if index != 0 { return -1 }
            unsafe { child(obj, out) }
        }
        unsafe extern "system" fn document(obj: *mut c_void, out: *mut *mut c_void) -> i32 {
            unsafe {
                let ranges = (*obj.cast::<Mock>()).next;
                let range = (*ranges.cast::<Mock>()).next;
                child(range, out)
            }
        }
        unsafe extern "system" fn compare(obj: *mut c_void, a: i32, other: *mut c_void, b: i32, out: *mut i32) -> i32 {
            match (obj == other, a, b) {
                (true, 0, 1) | (false, 0, 0) => unsafe { value(other, out) },
                _ => -1,
            }
        }
        let mut slots = [std::ptr::null(); 36];
        slots[2] = release as *const c_void;
        slots[3] = value as *const c_void;
        slots[4] = range as *const c_void;
        slots[5] = child as *const c_void;
        slots[7] = document as *const c_void;
        slots[8] = child as *const c_void;
        slots[14] = pattern as *const c_void;
        slots[35] = value as *const c_void;
        let mut endpoints = slots;
        endpoints[5] = compare as *const c_void;
        let check = |password, count, order, prefix| {
            let mut document = Mock { slots: endpoints.as_ptr(), next: null_mut(), value: prefix };
            let mut range = Mock { slots: endpoints.as_ptr(), next: (&raw mut document).cast(), value: order };
            let parent = |next: *mut Mock, value| Mock { slots: slots.as_ptr(), next: next.cast(), value };
            let mut ranges = parent(&mut range, count);
            let mut pattern = parent(&mut ranges, 0);
            let mut element = parent(&mut pattern, password);
            let mut automation = parent(&mut element, 0);
            unsafe { query_selection((&raw mut automation).cast()) }.unwrap_or(false)
        };
        assert!(check(0, 1, -1, 1));
        assert!(!check(1, 1, -1, 1));
        assert!(!check(0, 0, -1, 1));
        assert!(!check(0, 2, -1, 1));
        assert!(!check(0, 1, 0, 1));
        assert!(!check(0, 1, 1, 1));
        assert!(!check(0, 1, -1, 0));
        assert!(!check(0, 1, -1, -1));
    }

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
    fn a_requested_check_is_repeated_three_times_and_then_stops() {
        let requests = CheckRequests::new();
        let mut plan = RecheckPlan::default();
        requests.ask(true);
        assert!(wait_for_check(&requests, &mut plan, Some(Instant::now())));
        let start = plan.started.expect("the plan runs after a requested check");
        assert!(plan.time_left(start).is_some_and(|left| left == RECHECK_AFTER[0]));
        while plan.time_left(Instant::now()).is_some() {
            assert!(!wait_for_check(&requests, &mut plan, None));
            assert!(start.elapsed() >= RECHECK_AFTER[plan.done - 1]);
        }
        assert_eq!(plan.done, RECHECK_AFTER.len());
    }

    #[test]
    fn focus_and_typing_checks_leave_the_running_plan_alone() {
        let requests = CheckRequests::new();
        let mut plan = RecheckPlan::default();
        requests.ask(false);
        assert!(!wait_for_check(&requests, &mut plan, None));
        assert_eq!(plan.started, None);

        let start = Instant::now() - Duration::from_millis(1100);
        plan.restart(start);
        plan.done = 2;
        requests.ask(false);
        assert!(!wait_for_check(&requests, &mut plan, None));
        assert_eq!((plan.started, plan.done), (Some(start), 2));
    }

    #[test]
    fn a_stream_of_focus_events_is_checked_at_a_limited_rate() {
        let last = Instant::now();
        assert_eq!(passive_check_wait(None, last), Duration::ZERO);
        assert_eq!(passive_check_wait(Some(last), last), PASSIVE_CHECK_INTERVAL);
        assert_eq!(passive_check_wait(Some(last), last + PASSIVE_CHECK_INTERVAL), Duration::ZERO);

        let requests = CheckRequests::new();
        let mut plan = RecheckPlan::default();
        requests.ask(false);
        assert!(!wait_for_check(&requests, &mut plan, Some(last)));
        assert!(last.elapsed() >= PASSIVE_CHECK_INTERVAL);

        let recent = Instant::now() + Duration::from_secs(60);
        requests.ask(false);
        requests.ask(true);
        assert!(wait_for_check(&requests, &mut plan, Some(recent)));
        assert!(recent > Instant::now());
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
