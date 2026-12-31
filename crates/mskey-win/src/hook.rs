use std::cell::Cell;
use std::marker::PhantomData;
use std::ptr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use mskey_core::{EngineAction, HoldEnglishKey, SwitchPreset};
use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::Accessibility::{
    HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent, WINEVENTPROC,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, GetKeyboardState, GetLastInputInfo, LASTINPUTINFO, ToUnicodeEx, VK_APPS,
    VK_BACK, VK_CAPITAL, VK_D, VK_E, VK_K, VK_L, VK_T,
    VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F6, VK_F24, VK_HOME, VK_INSERT,
    VK_LBUTTON, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_NEXT, VK_NUMLOCK,
    VK_PACKET, VK_PRIOR, VK_RCONTROL, VK_SCROLL,
    VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, EVENT_OBJECT_FOCUS, GetForegroundWindow, GetWindowThreadProcessId, HHOOK, HOOKPROC, KBDLLHOOKSTRUCT,
    LLKHF_EXTENDED, LLKHF_INJECTED, KillTimer, PostMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN,
    WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN,
};

use crate::hook_send::{
    Delivery, HookCall, MSKEY_EXTRA_INFO, ReplacePayload, VK_MASK, acknowledge_output,
    dispatch_payload, forward_typing_key, output_pending, own_keys_in_flight, send_capslock_tap,
    send_mask_key, within_hook_budget,
};
use crate::platform::{play_switch_beep, query_foreground_info};
use crate::state::{
    AltTap, AppState, WM_APP_CONVERT_CLIPBOARD, WM_APP_CONVERT_SELECTION, WM_APP_SAVE_CONFIG,
    WM_APP_SYNC_UI, WM_APP_UPDATE_CARET_OSD, key_is_down, with_state,
};

const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
const WINEVENT_SKIPOWNPROCESS: u32 = 0x0002;

struct CapsTapState {
    down_at: Option<Instant>,
    had_other_key: bool,
    toggled_os: bool,
}

impl CapsTapState {
    const fn new() -> Self {
        Self {
            down_at: None,
            had_other_key: false,
            toggled_os: false,
        }
    }

    fn reset(&mut self) {
        self.down_at = None;
        self.had_other_key = false;
        self.toggled_os = false;
    }
}

static CAPS_TAP: Mutex<CapsTapState> = Mutex::new(CapsTapState::new());

const WATCHDOG_PERIOD_MS: u32 = 5000;
const STALL_MS: u64 = 1000;
const SILENT_MS: i32 = 2000;
const SILENT_RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
struct HookHandles {
    keyboard: HHOOK,
    mouse: HHOOK,
    foreground: HWINEVENTHOOK,
    focus: HWINEVENTHOOK,
    timer: usize,
}

impl HookHandles {
    const NONE: Self = Self {
        keyboard: ptr::null_mut(),
        mouse: ptr::null_mut(),
        foreground: ptr::null_mut(),
        focus: ptr::null_mut(),
        timer: 0,
    };
}

#[derive(Clone, Copy)]
struct HookWatch {
    last_check: Instant,
    last_silent_reinstall: Option<Instant>,
}

thread_local! {
    static HOOKS: Cell<HookHandles> = const { Cell::new(HookHandles::NONE) };
    static WATCH: Cell<Option<HookWatch>> = const { Cell::new(None) };
    static LAST_SEEN_INPUT: Cell<u32> = const { Cell::new(0) };
    static READING_CLIPBOARD: Cell<bool> = const { Cell::new(false) };
    static KEY_OVERTOOK_MACRO: Cell<bool> = const { Cell::new(false) };
}

pub struct HookGuard(PhantomData<HHOOK>);

impl Drop for HookGuard {
    fn drop(&mut self) {
        let hooks = HOOKS.replace(HookHandles::NONE);
        WATCH.set(None);
        unsafe {
            if hooks.timer != 0 {
                KillTimer(ptr::null_mut(), hooks.timer);
            }
            for hook in [hooks.keyboard, hooks.mouse] {
                if !hook.is_null() {
                    remove_input_hook(hook);
                }
            }
            for hook in [hooks.foreground, hooks.focus] {
                if !hook.is_null() {
                    stop_watching(hook);
                }
            }
        }
    }
}

fn add_input_hook(kind: i32, callback: HOOKPROC) -> HHOOK {
    #[cfg(test)]
    if crate::state::test_keys::simulated() {
        return test_io::add_input_hook(kind);
    }
    unsafe { SetWindowsHookExW(kind, callback, ptr::null_mut(), 0) }
}

fn remove_input_hook(hook: HHOOK) {
    #[cfg(test)]
    if crate::state::test_keys::simulated() {
        return test_io::remove_input_hook(hook);
    }
    unsafe { UnhookWindowsHookEx(hook) };
}

fn replace_input_hook(slot: &mut HHOOK, kind: i32, callback: HOOKPROC) -> u32 {
    let fresh = add_input_hook(kind, callback);
    if fresh.is_null() {
        return unsafe { GetLastError() };
    }
    let stale = std::mem::replace(slot, fresh);
    if !stale.is_null() {
        remove_input_hook(stale);
    }
    0
}

fn install_input_hooks(reason: &str) {
    let mut hooks = HOOKS.get();
    let only_missing = reason == "missing";
    let (mut keyboard_error, mut mouse_error) = (0, 0);
    if !only_missing || hooks.keyboard.is_null() {
        keyboard_error = replace_input_hook(&mut hooks.keyboard, WH_KEYBOARD_LL, Some(keyboard_proc));
        LAST_SEEN_INPUT.set(unsafe { GetTickCount() });
    }
    if !only_missing || hooks.mouse.is_null() {
        mouse_error = replace_input_hook(&mut hooks.mouse, WH_MOUSE_LL, Some(mouse_proc));
    }
    HOOKS.set(hooks);
    mskey_core::trace_event!(
        "hooks",
        "install={reason} kb_err={keyboard_error} mouse_err={mouse_error}"
    );
}

fn stop_watching(hook: HWINEVENTHOOK) {
    #[cfg(test)]
    if crate::state::test_keys::simulated() {
        return;
    }
    unsafe { UnhookWinEvent(hook) };
}

fn watch_event(event: u32, callback: WINEVENTPROC) -> HWINEVENTHOOK {
    #[cfg(test)]
    if crate::state::test_keys::simulated() {
        return test_io::watch_event(event, callback);
    }
    unsafe {
        SetWinEventHook(
            event,
            event,
            ptr::null_mut(),
            callback,
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    }
}

pub fn install_hooks() -> HookGuard {
    install_input_hooks("start");
    let mut hooks = HOOKS.get();
    hooks.foreground = watch_event(EVENT_SYSTEM_FOREGROUND, Some(win_event_proc));
    hooks.focus = watch_event(EVENT_OBJECT_FOCUS, Some(focus_event_proc));
    WATCH.set(Some(HookWatch { last_check: Instant::now(), last_silent_reinstall: None }));
    hooks.timer = unsafe { SetTimer(ptr::null_mut(), 0, WATCHDOG_PERIOD_MS, Some(watchdog_proc)) };
    HOOKS.set(hooks);
    refresh_foreground();
    HookGuard(PhantomData)
}

fn reinstall_reason(
    missing: bool,
    since_last_check: Duration,
    unseen_ms: i32,
    since_silent_reinstall: Option<Duration>,
) -> Option<&'static str> {
    if since_last_check >= Duration::from_millis(u64::from(WATCHDOG_PERIOD_MS) + STALL_MS) {
        Some("stalled")
    } else if unseen_ms >= SILENT_MS && since_silent_reinstall.is_none_or(|age| age >= SILENT_RETRY) {
        Some("silent")
    } else if missing {
        Some("missing")
    } else {
        None
    }
}

fn unseen_input_ms() -> i32 {
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return 0;
    }
    info.dwTime.wrapping_sub(LAST_SEEN_INPUT.get()) as i32
}

unsafe extern "system" fn watchdog_proc(_hwnd: HWND, _msg: u32, _id: usize, _time: u32) {
    check_hooks(Instant::now(), unseen_input_ms());
}

fn check_hooks(now: Instant, unseen_ms: i32) {
    let Some(mut watch) = WATCH.get() else {
        return;
    };
    let hooks = HOOKS.get();
    let reason = reinstall_reason(
        hooks.keyboard.is_null() || hooks.mouse.is_null(),
        now.duration_since(watch.last_check),
        unseen_ms,
        watch.last_silent_reinstall.map(|at| now.duration_since(at)),
    );
    watch.last_check = now;
    if let Some(reason) = reason {
        if reason == "silent" {
            watch.last_silent_reinstall = Some(now);
        }
        install_input_hooks(reason);
        if keys_went_unseen(reason, hooks.keyboard.is_null()) {
            recover_from_unseen_keys(reason);
        }
    }
    WATCH.set(Some(watch));
}

fn keys_went_unseen(reason: &str, keyboard_was_missing: bool) -> bool {
    reason != "missing" || keyboard_was_missing
}

fn caps_lock_is_settled(reason: &str, own_keys_pending: bool) -> bool {
    reason != "stalled" || !own_keys_pending
}

fn recover_from_unseen_keys(reason: &str) {
    if let Ok(mut caps) = CAPS_TAP.lock() {
        caps.reset();
    }
    let caps_settled = caps_lock_is_settled(reason, own_keys_in_flight());
    let held_english_window = crate::state::try_with_state(|st| {
        st.forget_unseen_keys(caps_settled).then(|| st.main_window())
    })
    .flatten();
    if let Some(hwnd) = held_english_window {
        post_sync_ui(hwnd);
    }
}

unsafe extern "system" fn focus_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    crate::uia::notify_focus_moved();
}

fn post(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) {
    if hwnd.is_null() {
        return;
    }
    #[cfg(test)]
    if crate::state::test_keys::simulated() {
        return test_io::post(msg);
    }
    unsafe { PostMessageW(hwnd, msg, wparam, lparam) };
}

fn post_sync_ui(hwnd: HWND) {
    post(hwnd, WM_APP_SYNC_UI, 0, 0);
}

fn post_caret_osd_if_enabled(hwnd: HWND, is_vi: bool, force_show: bool, caret_enabled: bool) {
    if caret_enabled || force_show {
        post(hwnd, WM_APP_UPDATE_CARET_OSD, usize::from(is_vi), isize::from(force_show));
    }
}

fn refresh_foreground() {
    if crate::state::state_is_held_here() {
        return;
    }
    let (hwnd, proc_name, class_name, is_us) = query_foreground_info();
    mskey_core::trace_event!(
        "focus",
        "proc={} class={} us={}",
        mskey_core::trace::esc(mskey_core::trace::tail(&proc_name, 32)),
        mskey_core::trace::esc(mskey_core::trace::tail(&class_name, 40)),
        u8::from(is_us)
    );
    crate::uia::reset_cached();
    if let Ok(mut caps) = CAPS_TAP.lock() {
        caps.reset();
    }
    let own_keys_pending = own_keys_in_flight();
    let (notify_hw, is_vi, caret_on, was_held_english) = with_state(|st| {
        let was_held_english = st.cancel_hold_english();
        if !own_keys_pending {
            st.sync_caps_lock();
        }
        st.update_foreground(hwnd as usize, proc_name, class_name, is_us);
        (
            st.main_window(),
            st.effective_vietnamese(),
            st.engine.config().show_caret_osd,
            was_held_english,
        )
    });
    if was_held_english {
        post_sync_ui(notify_hw);
    }
    post_caret_osd_if_enabled(notify_hw, is_vi, false, caret_on);
}

fn refresh_keyboard_relay() {
    let relayed = crate::keyboard_relay::keyboard_controls_another_computer();
    let own_keys_pending = own_keys_in_flight();
    let Some((notify_hw, was_held_english)) = with_state(|st| {
        let was_held_english = st.engine.is_temporary_english();
        if !st.update_keyboard_relayed(relayed) {
            return None;
        }
        if !own_keys_pending {
            st.sync_caps_lock();
        }
        Some((st.main_window(), was_held_english))
    }) else {
        return;
    };
    if was_held_english {
        post_sync_ui(notify_hw);
    }
    mskey_core::trace_event!("relay", "on={}", u8::from(relayed));
    if let Ok(mut caps) = CAPS_TAP.lock() {
        caps.reset();
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    refresh_foreground();
}

fn handle_mouse_action(st: &mut AppState, msg: u32) -> Option<(HWND, bool)> {
    st.ctrl_shift = CtrlShiftTap::Idle;
    if st.alt_tap == AltTap::Alone {
        st.alt_tap = AltTap::Used;
    }
    crate::platform_extra::update_shift_tap_state(VK_LBUTTON, true, false, false, false, false);
    if !matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
        return None;
    }
    crate::uia::notify_focus_check();
    st.address_shortcut = None;
    mskey_core::trace_event!("reset", "mouse");
    st.engine.reset_all();
    st.engine.config().show_caret_osd.then(|| (st.main_window(), st.effective_vietnamese()))
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let msg = wparam as u32;
    LAST_SEEN_INPUT.set(unsafe { GetTickCount() });
    if code >= 0
        && matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN
            | WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_XBUTTONDOWN)
        && let Some(Some((hw, is_vi))) = crate::state::try_with_state(|st| handle_mouse_action(st, msg))
    {
        post_caret_osd_if_enabled(hw, is_vi, false, true);
    }
    unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 || lparam == 0 {
        return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) };
    }
    let kb = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
    let now = unsafe { GetTickCount() };
    let _call = HookCall::for_event(kb.time, now, kb.flags & LLKHF_INJECTED != 0);
    LAST_SEEN_INPUT.set(now);
    #[cfg(test)]
    let simulated_hardware = {
        let tag = e2e_gate::TAG.load(std::sync::atomic::Ordering::Relaxed);
        if tag != 0 && kb.dwExtraInfo != tag && (kb.flags & LLKHF_INJECTED) == 0 {
            return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) };
        }
        tag != 0 && kb.dwExtraInfo == tag
    };
    #[cfg(not(test))]
    let simulated_hardware = false;
    let tracing = mskey_core::trace::enabled();
    if !simulated_hardware
        && ((kb.flags & LLKHF_INJECTED) != 0 || kb.dwExtraInfo == MSKEY_EXTRA_INFO)
    {
        acknowledge_output(kb.dwExtraInfo);
        if tracing {
            trace_injected_key(kb, wparam as u32);
        }
        if !crate::hook_send::is_own_output(kb.dwExtraInfo) {
            let pressed = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            crate::state::try_with_state(|st| note_foreign_key(st, kb.vkCode as u16, pressed));
        }
        return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) };
    }
    let msg = wparam as u32;
    let is_down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
    let is_up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
    if crate::state::state_is_held_here() || overtakes_a_macro(kb.vkCode as u16, is_down) {
        if tracing && (is_down || is_up) {
            trace_key(kb, is_down, crate::uia::is_password_focused(), "pass(busy)");
        }
        return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) };
    }
    if !is_down && !is_up {
        return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) };
    }

    let vk = kb.vkCode as u16;
    let decision = handle_key_event(vk, kb.scanCode, is_down, is_up);
    if tracing {
        trace_decision(kb, is_down, trace_focus_is_hidden(), &decision);
    }
    let delivery = match decision {
        KeyDecision::Pass => return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) },
        KeyDecision::Consume => return 1,
        KeyDecision::NeedsClipboard => {
            return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) };
        }
        KeyDecision::Forward(literal) => {
            #[cfg(test)]
            e2e_gate::FORWARDED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            forward_typing_key(vk, literal)
        }
        KeyDecision::Inject(payload) => {
            #[cfg(test)]
            e2e_gate::INJECTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let steps = with_state(|st| st.engine.take_pending_cursor_left());
            dispatch_payload(payload, steps)
        }
    };
    if delivery != Delivery::Complete {
        mskey_core::trace_event!("reset", "delivery={delivery:?}");
        with_state(|st| st.engine.reset_all());
    }
    if delivery == Delivery::Rejected {
        return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) };
    }
    1
}

fn trace_key(kb: &KBDLLHOOKSTRUCT, is_down: bool, hidden: bool, outcome: &str) {
    let direction = if is_down { "dn" } else { "up" };
    let injected = u8::from(kb.flags & LLKHF_INJECTED != 0);
    let age = unsafe { GetTickCount() }.wrapping_sub(kb.time);
    if hidden {
        mskey_core::trace_event!(
            "key",
            "{} {direction} inj={injected} age={age} -> {outcome}",
            mskey_core::trace::HIDDEN_KEY
        );
    } else {
        mskey_core::trace_event!(
            "key",
            "vk={:02X} sc={:02X} {direction} ext={} inj={injected} age={age} -> {outcome}",
            kb.vkCode,
            kb.scanCode,
            u8::from(kb.flags & LLKHF_EXTENDED != 0)
        );
    }
}

fn trace_focus_is_hidden() -> bool {
    crate::platform_extra::is_focused_password_field(crate::platform_extra::focused_control())
}

fn trace_injected_key(kb: &KBDLLHOOKSTRUCT, msg: u32) {
    let is_down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
    if crate::hook_send::is_own_output(kb.dwExtraInfo) {
        if is_down {
            mskey_core::trace_event!(
                "echo",
                "vk={:02X} sc={:04X} seq={:05X}",
                kb.vkCode,
                kb.scanCode,
                kb.dwExtraInfo & 0xF_FFFF
            );
        }
        return;
    }
    if is_down || matches!(msg, WM_KEYUP | WM_SYSKEYUP) {
        let hidden = kb.vkCode == u32::from(VK_PACKET) || trace_focus_is_hidden();
        trace_key(kb, is_down, hidden, "pass(injected)");
    }
}

fn trace_decision(kb: &KBDLLHOOKSTRUCT, is_down: bool, hidden: bool, decision: &KeyDecision) {
    let outcome = match decision {
        KeyDecision::Pass => "pass",
        KeyDecision::Consume => "eat",
        KeyDecision::NeedsClipboard => "clipboard",
        KeyDecision::Forward(_) => "forward",
        KeyDecision::Inject(_) => "replace",
    };
    trace_key(kb, is_down, hidden, outcome);
    if hidden {
        return;
    }
    match decision {
        KeyDecision::Forward(Some(ch)) => {
            let mut utf8 = [0u8; 4];
            mskey_core::trace_event!("out", "forward text={}", mskey_core::trace::esc(ch.encode_utf8(&mut utf8)));
        }
        KeyDecision::Forward(None) => {
            mskey_core::trace_event!("out", "forward vk={:02X}", kb.vkCode);
        }
        KeyDecision::Inject(p) => {
            mskey_core::trace_event!(
                "out",
                "bs={} text={} trail={:02X} clip={} std={} delay={}",
                p.backspaces,
                mskey_core::trace::esc(mskey_core::trace::tail(&p.text, 24)),
                p.trailing_vk.unwrap_or(0),
                u8::from(p.use_clipboard),
                u8::from(p.standard_key_send),
                p.send_delay_ms
            );
        }
        KeyDecision::Pass | KeyDecision::Consume | KeyDecision::NeedsClipboard => {}
    }
}

#[cfg(test)]
pub(crate) mod e2e_gate {
    use std::sync::atomic::{AtomicU64, AtomicUsize};

    pub static TAG: AtomicUsize = AtomicUsize::new(0);
    pub static FORWARDED: AtomicU64 = AtomicU64::new(0);
    pub static INJECTED: AtomicU64 = AtomicU64::new(0);
}

#[cfg(test)]
mod test_io {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        static NEXT: Cell<usize> = const { Cell::new(0) };
        static REFUSED: Cell<i32> = const { Cell::new(0) };
        static ADDED: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
        static REMOVED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
        static WATCHED: RefCell<Vec<(u32, WINEVENTPROC)>> = const { RefCell::new(Vec::new()) };
        static POSTED: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    }

    fn next_handle() -> usize {
        NEXT.set(NEXT.get() + 1);
        NEXT.get()
    }

    pub fn refuse(kind: i32) {
        REFUSED.set(kind);
    }

    pub fn add_input_hook(kind: i32) -> HHOOK {
        if REFUSED.get() == kind {
            return ptr::null_mut();
        }
        ADDED.with_borrow_mut(|added| added.push(kind));
        next_handle() as HHOOK
    }

    pub fn remove_input_hook(hook: HHOOK) {
        REMOVED.with_borrow_mut(|removed| removed.push(hook as usize));
    }

    pub fn watch_event(event: u32, callback: WINEVENTPROC) -> HWINEVENTHOOK {
        WATCHED.with_borrow_mut(|watched| watched.push((event, callback)));
        next_handle() as HWINEVENTHOOK
    }

    pub fn post(msg: u32) {
        POSTED.with_borrow_mut(|posted| posted.push(msg));
    }

    pub fn take_added() -> Vec<i32> {
        ADDED.take()
    }

    pub fn take_removed() -> Vec<usize> {
        REMOVED.take()
    }

    pub fn take_watched() -> Vec<(u32, WINEVENTPROC)> {
        WATCHED.take()
    }

    pub fn take_posted() -> Vec<u32> {
        POSTED.take()
    }
}

enum KeyDecision {
    Pass,
    Consume,
    Forward(Option<char>),
    Inject(ReplacePayload),
    NeedsClipboard,
}

fn note_foreign_key(st: &mut AppState, vk: u16, pressed: bool) {
    if vk == VK_CAPITAL {
        st.note_external_capslock(pressed);
        return;
    }
    if !pressed || !foreign_key_can_edit_text(vk) {
        return;
    }
    if matches!(vk, VK_TAB | VK_RETURN) {
        crate::uia::notify_focus_check();
    }
    st.address_shortcut = None;
    st.engine.reset_all();
}

fn foreign_key_can_edit_text(vk: u16) -> bool {
    const VK_F13: u16 = 0x7C;
    const VK_MEDIA: std::ops::RangeInclusive<u16> = 0xA6..=0xB7;
    !is_modifier_vk(vk)
        && !matches!(vk, 0 | 0x07 | VK_MASK | 0xFF | VK_NUMLOCK | VK_SCROLL)
        && !(VK_F13..=VK_F24).contains(&vk)
        && !VK_MEDIA.contains(&vk)
}

fn is_modifier_vk(vk: u16) -> bool {
    matches!(
        vk,
        VK_CONTROL
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_SHIFT
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_MENU
            | VK_LMENU
            | VK_RMENU
            | VK_LWIN
            | VK_RWIN
    )
}

struct KeySideEffects {
    notify_hwnd: HWND,
    sync_ui: bool,
    should_beep: bool,
    should_save: bool,
    osd_next: Option<bool>,
    caret_osd: Option<(bool, bool)>,
    post_convert_selection: Option<usize>,
    post_convert_clipboard: bool,
    send_os_capslock: bool,
    mask_modifier_tap: bool,
}

impl KeySideEffects {
    fn new() -> Self {
        Self {
            notify_hwnd: ptr::null_mut(),
            sync_ui: false,
            should_beep: false,
            should_save: false,
            osd_next: None,
            caret_osd: None,
            post_convert_selection: None,
            post_convert_clipboard: false,
            send_os_capslock: false,
            mask_modifier_tap: false,
        }
    }
}

fn hold_english_vk(key: HoldEnglishKey) -> Option<u16> {
    match key {
        HoldEnglishKey::None => None,
        HoldEnglishKey::RightShift => Some(VK_RSHIFT),
        HoldEnglishKey::LeftShift => Some(VK_LSHIFT),
        HoldEnglishKey::RightAlt => Some(VK_RMENU),
        HoldEnglishKey::RightCtrl => Some(VK_RCONTROL),
        HoldEnglishKey::CapsLock => Some(VK_CAPITAL),
    }
}

fn is_modifier_swallowed_for_hold(hold_key: HoldEnglishKey, vk: u16) -> bool {
    matches!(
        (hold_key, vk),
        (HoldEnglishKey::RightCtrl, VK_RCONTROL) | (HoldEnglishKey::RightAlt, VK_RMENU)
    )
}

fn sync_modifier_flags(st: &mut AppState, vk: u16, is_pressed: impl Fn(u16) -> bool) {
    for (key, either, flag) in [
        (VK_LCONTROL, VK_CONTROL, &mut st.l_ctrl_down),
        (VK_RCONTROL, VK_CONTROL, &mut st.r_ctrl_down),
        (VK_LSHIFT, VK_SHIFT, &mut st.l_shift_down),
        (VK_RSHIFT, VK_SHIFT, &mut st.r_shift_down),
        (VK_LMENU, VK_MENU, &mut st.l_alt_down),
        (VK_RMENU, VK_MENU, &mut st.r_alt_down),
        (VK_LWIN, VK_LWIN, &mut st.l_win_down),
        (VK_RWIN, VK_RWIN, &mut st.r_win_down),
    ] {
        if vk != key && vk != either {
            *flag = is_pressed(key);
        }
    }
    combine_modifier_flags(st);
}

fn combine_modifier_flags(st: &mut AppState) {
    st.ctrl_down = st.l_ctrl_down || st.r_ctrl_down;
    st.shift_down = st.l_shift_down || st.r_shift_down;
    st.alt_down = st.l_alt_down || st.r_alt_down;
    st.win_down = st.l_win_down || st.r_win_down;
}

fn track_modifiers(st: &mut AppState, vk: u16, is_down: bool) {
    if is_down && !own_keys_in_flight() {
        sync_modifier_flags(st, vk, key_is_down);
    }
    let hold_key = st.engine.config().hold_english_key;
    update_modifier_flags(st, hold_key, vk, is_down);
}

fn track_caps_lock_key(st: &mut AppState, vk: u16, is_down: bool) {
    if vk == VK_CAPITAL {
        if is_down && !st.caps_key_down {
            st.caps_lock_on = !st.caps_lock_on;
        }
        st.caps_key_down = is_down;
    }
}

fn track_alt_tap(st: &mut AppState, vk: u16, is_down: bool) {
    let is_alt = matches!(vk, VK_MENU | VK_LMENU | VK_RMENU);
    st.alt_tap = match (st.alt_tap, is_alt, is_down) {
        (AltTap::Up, true, true) => AltTap::Alone,
        (AltTap::Alone, false, true) => AltTap::Used,
        (AltTap::Alone, true, false) => {
            st.engine.reset_word();
            AltTap::Up
        }
        (_, true, false) => AltTap::Up,
        (current, _, _) => current,
    };
}

fn update_modifier_flags(st: &mut AppState, hold_key: HoldEnglishKey, vk: u16, is_down: bool) {
    if is_modifier_swallowed_for_hold(hold_key, vk) {
        if is_down {
            let other_mods = st.shift_down || st.ctrl_down || st.alt_down || st.win_down;
            if !other_mods || (st.hold_key_swallowed && st.engine.is_temporary_english()) {
                return;
            }
            st.hold_key_swallowed = false;
        } else if st.hold_key_swallowed {
            return;
        }
    }
    match vk {
        VK_LCONTROL => st.l_ctrl_down = is_down,
        VK_RCONTROL => st.r_ctrl_down = is_down,
        VK_CONTROL => {
            st.l_ctrl_down = is_down;
            st.r_ctrl_down = is_down;
        }
        VK_LSHIFT => st.l_shift_down = is_down,
        VK_RSHIFT => st.r_shift_down = is_down,
        VK_SHIFT => {
            st.l_shift_down = is_down;
            st.r_shift_down = is_down;
        }
        VK_LMENU => st.l_alt_down = is_down,
        VK_RMENU => st.r_alt_down = is_down,
        VK_MENU => {
            st.l_alt_down = is_down;
            st.r_alt_down = is_down;
        }
        VK_LWIN => st.l_win_down = is_down,
        VK_RWIN => st.r_win_down = is_down,
        _ => {}
    }
    combine_modifier_flags(st);
}

fn trigger_ve_toggle(st: &mut AppState, next: bool, fx: &mut KeySideEffects) {
    let cfg = st.engine.config().clone();
    st.set_user_vietnamese(next);
    fx.notify_hwnd = st.main_window();
    fx.sync_ui = true;
    fx.should_beep = cfg.beep_on_switch;
    fx.should_save = true;
    if cfg.show_switch_osd {
        fx.osd_next = Some(next);
    }
    if cfg.show_caret_osd {
        fx.caret_osd = Some((st.effective_vietnamese(), st.engine.is_temporary_english()));
    }
}

fn handle_hold_english(
    st: &mut AppState,
    hold_key: HoldEnglishKey,
    vk: u16,
    is_down: bool,
    is_up: bool,
    fx: &mut KeySideEffects,
) -> Option<KeyDecision> {
    let target_vk = hold_english_vk(hold_key)?;
    if vk != target_vk {
        return None;
    }
    let swallow = matches!(
        hold_key,
        HoldEnglishKey::RightCtrl | HoldEnglishKey::RightAlt | HoldEnglishKey::CapsLock
    );
    if is_down {
        if swallow && st.hold_key_swallowed && st.engine.is_temporary_english() {
            return Some(KeyDecision::Consume);
        }
        let mods_ok = match hold_key {
            HoldEnglishKey::LeftShift | HoldEnglishKey::RightShift => {
                !st.ctrl_down && !st.alt_down && !st.win_down
            }
            HoldEnglishKey::RightCtrl
            | HoldEnglishKey::RightAlt
            | HoldEnglishKey::CapsLock => {
                !st.shift_down && !st.ctrl_down && !st.alt_down && !st.win_down
            }
            HoldEnglishKey::None => false,
        };
        if mods_ok {
            if !st.engine.is_temporary_english() {
                st.engine.set_temporary_english(true);
                fx.notify_hwnd = st.main_window();
                fx.sync_ui = true;
                fx.caret_osd = Some((st.effective_vietnamese(), true));
            }
            if swallow {
                st.hold_key_swallowed = true;
                return Some(KeyDecision::Consume);
            }
        }
    } else if is_up {
        let was_temp = st.engine.is_temporary_english();
        if was_temp {
            st.engine.set_temporary_english(false);
            fx.notify_hwnd = st.main_window();
            fx.sync_ui = true;
            fx.caret_osd = Some((st.effective_vietnamese(), false));
        }
        if std::mem::take(&mut st.hold_key_swallowed) {
            return Some(KeyDecision::Consume);
        }
    }
    None
}

fn handle_quick_capslock(
    st: &mut AppState,
    vk: u16,
    is_down: bool,
    is_up: bool,
    fx: &mut KeySideEffects,
) -> Option<KeyDecision> {
    let cfg = st.engine.config().clone();
    if !cfg.quick_capslock_switch || cfg.hold_english_key == HoldEnglishKey::CapsLock {
        return None;
    }
    let Ok(mut caps) = CAPS_TAP.lock() else {
        return None;
    };
    if vk != VK_CAPITAL {
        if is_down && caps.down_at.is_some() && !is_modifier_swallowed_for_hold(cfg.hold_english_key, vk)
            && !is_modifier_vk(vk)
        {
            caps.had_other_key = true;
        }
        return None;
    }
    if is_down {
        if caps.down_at.is_none() {
            if st.shift_down || st.ctrl_down || st.alt_down || st.win_down {
                return None;
            }
            caps.down_at = Some(Instant::now());
            caps.had_other_key = false;
            caps.toggled_os = false;
            return Some(KeyDecision::Consume);
        }
        if !caps.toggled_os
            && !caps.had_other_key
            && caps.down_at.is_some_and(|t| t.elapsed().as_millis() >= 250)
        {
            caps.toggled_os = true;
            fx.send_os_capslock = true;
            st.caps_lock_on = !st.caps_lock_on;
        }
        return Some(KeyDecision::Consume);
    }
    if is_up && let Some(down_at) = caps.down_at.take() {
        let had_other = caps.had_other_key;
        let already_os = caps.toggled_os;
        caps.had_other_key = false;
        caps.toggled_os = false;
        drop(caps);
        if !already_os {
            if !had_other && !st.shift_down && down_at.elapsed().as_millis() < 250 {
                trigger_ve_toggle(st, !cfg.vietnamese_enabled, fx);
            } else if !had_other {
                fx.send_os_capslock = true;
                st.caps_lock_on = !st.caps_lock_on;
            }
        }
        return Some(KeyDecision::Consume);
    }
    None
}

#[derive(Default)]
pub enum CtrlShiftTap {
    #[default]
    Idle,
    First(u16, Instant),
    Both(u16, u16, Instant),
    Last(u16, Instant),
}

impl CtrlShiftTap {
    fn update(st: &mut AppState, vk: u16, down: bool, now: Instant) -> bool {
        let previous = std::mem::take(&mut st.ctrl_shift);
        if st.engine.config().switch_preset != SwitchPreset::CtrlShift
            || st.alt_down || st.win_down
            || !matches!(vk, VK_CONTROL | VK_LCONTROL | VK_RCONTROL | VK_SHIFT | VK_LSHIFT | VK_RSHIFT)
        {
            return false;
        }
        st.ctrl_shift = match previous {
            Self::Idle if down && st.ctrl_down != st.shift_down => Self::First(vk, now),
            Self::First(first, start) if down && st.ctrl_down && st.shift_down => {
                Self::Both(first, vk, start)
            }
            Self::Both(first, second, start) if !down && (vk == first || vk == second) => {
                Self::Last(if vk == first { second } else { first }, start)
            }
            Self::Last(last, start) if !down && vk == last => {
                return !st.ctrl_down && !st.shift_down
                    && now.duration_since(start) <= Duration::from_millis(500);
            }
            _ => Self::Idle,
        };
        false
    }
}

fn check_hotkey_decision(
    st: &mut AppState,
    vk: u16,
    is_down: bool,
    is_up: bool,
    fx: &mut KeySideEffects,
) -> Option<KeyDecision> {
    let cfg = st.engine.config().clone();
    let double_shift = crate::platform_extra::update_shift_tap_state(
        vk,
        is_down,
        is_up,
        st.ctrl_down,
        st.alt_down,
        st.win_down,
    );
    if cfg.switch_preset == SwitchPreset::ShiftShift && double_shift {
        trigger_ve_toggle(st, !cfg.vietnamese_enabled, fx);
        return Some(KeyDecision::Pass);
    }
    if CtrlShiftTap::update(st, vk, is_down, Instant::now()) {
        trigger_ve_toggle(st, !cfg.vietnamese_enabled, fx);
        return Some(KeyDecision::Pass);
    }
    if !is_down {
        if st.hotkey_down.is_some_and(|(held, _)| held == vk) {
            st.hotkey_down = None;
        }
        return Some(KeyDecision::Pass);
    }
    if is_hotkey_repeat(st, vk, Instant::now()) {
        return Some(KeyDecision::Consume);
    }
    let ctrl_space = cfg.switch_preset == SwitchPreset::CtrlSpace
        && st.ctrl_down
        && !st.alt_down
        && !st.shift_down
        && !st.win_down
        && vk == 0x20;
    if ctrl_space {
        if crate::platform_extra::take_fresh_ctrl_space_press() {
            trigger_ve_toggle(st, !cfg.vietnamese_enabled, fx);
        }
        return Some(KeyDecision::Consume);
    }
    let alt_z = cfg.switch_preset == SwitchPreset::AltZ
        && st.alt_down
        && !st.ctrl_down
        && !st.shift_down
        && !st.win_down
        && vk == b'Z' as u16;
    let custom_sw = cfg.switch_preset == SwitchPreset::Custom
        && combo_matches(
            &cfg.custom_switch_hotkey,
            st.ctrl_down,
            st.alt_down,
            st.shift_down,
            st.win_down,
            vk as u32,
        );
    if alt_z || custom_sw {
        st.hotkey_down = Some((vk, Instant::now()));
        fx.mask_modifier_tap = st.alt_down || st.win_down;
        trigger_ve_toggle(st, !cfg.vietnamese_enabled, fx);
        return Some(KeyDecision::Consume);
    }
    if combo_matches(
        &cfg.clipboard_convert_hotkey,
        st.ctrl_down,
        st.alt_down,
        st.shift_down,
        st.win_down,
        vk as u32,
    ) {
        st.hotkey_down = Some((vk, Instant::now()));
        fx.mask_modifier_tap = st.alt_down || st.win_down;
        fx.notify_hwnd = st.main_window();
        fx.post_convert_clipboard = true;
        fx.should_beep = cfg.beep_on_switch;
        return Some(KeyDecision::Consume);
    }
    if combo_matches(
        &cfg.undo_last_word_hotkey,
        st.ctrl_down,
        st.alt_down,
        st.shift_down,
        st.win_down,
        vk as u32,
    ) {
        let act = st.engine.toggle_last_committed_word();
        if let Some(payload) = crate::hook_send::build_replace_payload(
            act,
            None,
            &cfg,
            &st.fg_class,
            &st.fg_process,
        ) {
            st.hotkey_down = Some((vk, Instant::now()));
            return Some(KeyDecision::Inject(payload));
        }
        return Some(KeyDecision::Pass);
    }
    if combo_matches(
        &cfg.convert_selection_hotkey,
        st.ctrl_down,
        st.alt_down,
        st.shift_down,
        st.win_down,
        vk as u32,
    ) {
        st.hotkey_down = Some((vk, Instant::now()));
        fx.mask_modifier_tap = st.alt_down || st.win_down;
        fx.notify_hwnd = st.main_window();
        fx.post_convert_selection = Some(st.fg_hwnd);
        return Some(KeyDecision::Consume);
    }
    None
}

fn overtakes_a_macro(vk: u16, is_down: bool) -> bool {
    let reading = READING_CLIPBOARD.get();
    if reading && is_down && !is_modifier_vk(vk) {
        KEY_OVERTOOK_MACRO.set(true);
    }
    reading
}

fn read_clipboard_for_macro(read: impl FnOnce() -> Option<String>) -> (Option<String>, bool) {
    if !within_hook_budget() {
        return (None, false);
    }
    KEY_OVERTOOK_MACRO.set(false);
    READING_CLIPBOARD.set(true);
    let text = read();
    READING_CLIPBOARD.set(false);
    (text, within_hook_budget() && !KEY_OVERTOOK_MACRO.get())
}

fn finish_with_clipboard(
    st: &mut AppState,
    vk: u16,
    scan: u32,
    focus: HWND,
    clipboard: Option<String>,
    in_time: bool,
) -> KeyDecision {
    if !in_time {
        st.engine.reset_all();
        return KeyDecision::Pass;
    }
    st.engine.set_clipboard_text(clipboard);
    let decision = dispatch_typing_key(st, vk, scan, focus, true);
    st.engine.set_clipboard_text(None);
    decision
}

fn dispatch_typing_key(
    st: &mut AppState,
    vk: u16,
    scan: u32,
    focus: HWND,
    clipboard_ready: bool,
) -> KeyDecision {
    if !mskey_core::trace::enabled() {
        return dispatch_typing_key_untraced(st, vk, scan, focus, clipboard_ready);
    }
    let before = st.engine.current_word();
    let decision = dispatch_typing_key_untraced(st, vk, scan, focus, clipboard_ready);
    let after = st.engine.current_word();
    if before != after || !matches!(decision, KeyDecision::Pass) {
        mskey_core::trace_event!(
            "eng",
            "word={}->{} vi={} en={} pending={}",
            mskey_core::trace::esc(mskey_core::trace::tail(&before, 16)),
            mskey_core::trace::esc(mskey_core::trace::tail(&after, 16)),
            u8::from(st.effective_vietnamese()),
            u8::from(st.engine.is_temporary_english()),
            u8::from(output_pending())
        );
    }
    decision
}

fn dispatch_typing_key_untraced(
    st: &mut AppState,
    vk: u16,
    scan: u32,
    focus: HWND,
    clipboard_ready: bool,
) -> KeyDecision {
    let cfg = st.engine.config().clone();
    let us_layout = if cfg.disable_on_non_us_layout {
        let live = crate::platform_extra::is_foreground_layout_us();
        st.fg_is_us = live;
        live
    } else {
        true
    };
    if cfg.disable_on_non_us_layout && !us_layout {
        st.engine.reset_all();
        return KeyDecision::Pass;
    }
    if st.ctrl_down || st.alt_down || st.win_down {
        if !is_modifier_vk(vk) {
            st.engine.reset_word();
        }
        return KeyDecision::Pass;
    }
    if crate::uia::is_password_focused() || st.engine.raw_word().is_empty() {
        crate::uia::notify_typing();
    }
    if crate::platform_extra::is_focused_password_field(focus) {
        st.engine.reset_all();
        return KeyDecision::Pass;
    }
    if vk == VK_BACK {
        return map_action(
            st.engine.process_backspace(),
            None,
            None,
            &cfg,
            st,
        );
    }
    if vk == VK_ESCAPE {
        return map_action(
            st.engine.process_escape(),
            None,
            None,
            &cfg,
            st,
        );
    }
    if is_reset_navigation_vk(vk) {
        st.engine.reset_all();
        return KeyDecision::Pass;
    }
    if vk == VK_RETURN {
        if !clipboard_ready && st.engine.macro_needs_clipboard('\n') {
            return KeyDecision::NeedsClipboard;
        }
        return map_action(
            st.engine.process_delimiter('\n'),
            Some(VK_RETURN),
            None,
            &cfg,
            st,
        );
    }
    if vk == VK_TAB {
        if !clipboard_ready && st.engine.macro_needs_clipboard('\t') {
            return KeyDecision::NeedsClipboard;
        }
        return map_action(
            st.engine.process_delimiter('\t'),
            Some(VK_TAB),
            None,
            &cfg,
            st,
        );
    }
    let text = translate_vk_to_char(vk, scan, st.shift_down, st.caps_lock_on);
    dispatch_key_text(st, vk, text, &cfg, clipboard_ready)
}

fn dispatch_key_text(
    st: &mut AppState,
    vk: u16,
    text: KeyText,
    cfg: &mskey_core::Config,
    clipboard_ready: bool,
) -> KeyDecision {
    let ch = match text {
        KeyText::Char(ch) => ch,
        KeyText::Untracked => {
            st.engine.reset_word();
            return KeyDecision::Pass;
        }
        KeyText::None => {
            if vk == VK_APPS {
                st.engine.reset_word();
            }
            return KeyDecision::Pass;
        }
    };
    if !clipboard_ready && st.engine.macro_needs_clipboard(ch) {
        return KeyDecision::NeedsClipboard;
    }
    let trailing = if ch == ' ' { Some(VK_SPACE) } else { None };
    map_action(
        st.engine.process_key(ch),
        trailing,
        trailing.is_none().then_some(ch),
        cfg,
        st,
    )
}

const HOTKEY_REPEAT_WINDOW: Duration = Duration::from_millis(1100);
const ADDRESS_SHORTCUT_WINDOW: Duration = Duration::from_millis(1200);

fn track_address_shortcut(st: &mut AppState, vk: u16, now: Instant) {
    if is_modifier_vk(vk) {
        return;
    }
    if st.ctrl_down || st.alt_down || st.win_down {
        let address = !st.win_down && !st.shift_down
            && matches!((st.ctrl_down, st.alt_down, vk),
                (true, false, VK_L | VK_E | VK_K | VK_T) | (false, true, VK_D));
        st.address_shortcut = (address && st.fg_process.eq_ignore_ascii_case("chrome.exe")).then_some(now);
    } else if matches!(vk, VK_TAB | VK_RETURN | VK_ESCAPE | VK_SPACE) || is_reset_navigation_vk(vk) {
        st.address_shortcut = None;
    }
}

fn needs_selection_check(decision: &KeyDecision, st: &AppState) -> bool {
    let KeyDecision::Inject(p) = decision else { return false };
    let cfg = st.engine.config();
    let mut text = p.text.chars();
    let Some(ch) = text.next() else { return false };
    cfg.fix_browser_suggest_1
        && cfg.charset == mskey_core::Charset::Unicode
        && !p.browser_suggest_1
        && !p.browser_suggest_2
        && p.trailing_vk.is_none()
        && p.backspaces == 1
        && !ch.is_ascii() && text.next().is_none()
        && (matches!(ch, 'đ' | 'Đ') || mskey_core::tables::is_vietnamese_vowel(ch))
        && !crate::hook_send::is_terminal_class(&st.fg_class)
}

fn use_address_shortcut(st: &AppState, focus: HWND, now: Instant) -> bool {
    !focus.is_null() && st.fg_hwnd == focus as usize
        && st.address_shortcut.is_some_and(|at| now.saturating_duration_since(at) < ADDRESS_SHORTCUT_WINDOW)
        && st.fg_class == "Chrome_WidgetWin_1"
}

fn is_hotkey_repeat(st: &mut AppState, vk: u16, now: Instant) -> bool {
    match &mut st.hotkey_down {
        Some((held, at)) if *held == vk && now.duration_since(*at) <= HOTKEY_REPEAT_WINDOW => {
            *at = now;
            true
        }
        _ => false,
    }
}

fn handle_key_event(vk: u16, scan: u32, is_down: bool, is_up: bool) -> KeyDecision {
    let fg_now = unsafe { GetForegroundWindow() } as usize;
    if crate::ui_popup::is_popup_hwnd(fg_now) {
        with_state(|st| {
            track_modifiers(st, vk, is_down);
            track_caps_lock_key(st, vk, is_down);
            st.ctrl_shift = CtrlShiftTap::Idle;
        });
        return KeyDecision::Pass;
    }
    let cached_fg = with_state(|st| st.fg_hwnd);
    if fg_now != 0 && fg_now != cached_fg {
        refresh_foreground();
    }
    refresh_keyboard_relay();

    let mut fx = KeySideEffects::new();

    let mut typing_focus = ptr::null_mut();
    let mut check_selection = false;
    let mut chrome = false;
    let mut decision = with_state(|st| {
        track_modifiers(st, vk, is_down);
        let hold_key = st.engine.config().hold_english_key;
        if crate::settings::try_field::is_active(fg_now) || st.keyboard_relayed {
            st.ctrl_shift = CtrlShiftTap::Idle;
            track_caps_lock_key(st, vk, is_down);
            return KeyDecision::Pass;
        }
        if is_down
            && (matches!(vk, VK_TAB | VK_RETURN | VK_F6)
                || ((st.ctrl_down || st.alt_down) && !is_modifier_vk(vk)))
        {
            crate::uia::notify_focus_check();
        }
        if st.suspend_typing_for_hotkey {
            st.ctrl_shift = CtrlShiftTap::Idle;
            track_caps_lock_key(st, vk, is_down);
            return KeyDecision::Pass;
        }
        if let Some(d) = handle_hold_english(st, hold_key, vk, is_down, is_up, &mut fx) {
            st.ctrl_shift = CtrlShiftTap::Idle;
            return d;
        }
        if let Some(d) = handle_quick_capslock(st, vk, is_down, is_up, &mut fx) {
            st.ctrl_shift = CtrlShiftTap::Idle;
            return d;
        }
        track_caps_lock_key(st, vk, is_down);
        track_alt_tap(st, vk, is_down);
        if is_down && matches!(vk, VK_TAB | VK_RETURN) && st.engine.config().show_caret_osd {
            fx.notify_hwnd = st.main_window();
            if fx.caret_osd.is_none() {
                fx.caret_osd = Some((st.effective_vietnamese(), st.engine.is_temporary_english()));
            }
        }
        let focus = if is_down || matches!(st.ctrl_shift, CtrlShiftTap::Last(..)) {
            let focus = crate::platform_extra::focused_control();
            if st.update_input_focus(focus) {
                crate::uia::notify_focus_check();
            }
            focus
        } else {
            ptr::null_mut()
        };
        if let Some(d) = check_hotkey_decision(st, vk, is_down, is_up, &mut fx) {
            return d;
        }
        track_address_shortcut(st, vk, Instant::now());
        typing_focus = focus;
        let mut result = dispatch_typing_key(st, vk, scan, focus, false);
        check_selection = is_down && !matches!(vk, VK_BACK | VK_ESCAPE)
            && needs_selection_check(&result, st);
        chrome = check_selection && st.fg_process.eq_ignore_ascii_case("chrome.exe");
        if chrome && use_address_shortcut(st, focus, Instant::now())
            && let KeyDecision::Inject(p) = &mut result
        {
            p.browser_suggest_1 = true;
            check_selection = false;
        }
        result
    });
    if matches!(decision, KeyDecision::NeedsClipboard) {
        let (clipboard, in_time) =
            read_clipboard_for_macro(crate::platform_extra::read_clipboard_text);
        decision = with_state(|st| {
            finish_with_clipboard(st, vk, scan, typing_focus, clipboard, in_time)
        });
    }
    if check_selection && !output_pending() && within_hook_budget()
        && let KeyDecision::Inject(payload) = &mut decision
    {
        let selected = crate::platform_extra::has_selected_suffix(typing_focus)
            || (chrome && crate::uia::recent_omnibox_focus());
        if unsafe { GetForegroundWindow() } as usize != fg_now
            || crate::platform_extra::focused_control() != typing_focus
            || crate::uia::is_password_focused()
        {
            with_state(|st| st.engine.reset_all());
            return KeyDecision::Pass;
        }
        payload.browser_suggest_1 = selected;
    }

    if fx.mask_modifier_tap {
        send_mask_key();
    }

    if fx.send_os_capslock {
        send_capslock_tap();
    }
    if fx.should_beep {
        play_switch_beep();
    }
    if fx.notify_hwnd.is_null() {
        if fx.should_save {
            crate::platform::save_config();
        }
        if fx.post_convert_clipboard {
            let charset = with_state(|st| st.engine.config().charset);
            crate::hook_send::convert_clipboard_now(charset);
        }
    } else {
        if fx.should_save {
            post(fx.notify_hwnd, WM_APP_SAVE_CONFIG, 0, 0);
        }
        if fx.post_convert_clipboard {
            post(fx.notify_hwnd, WM_APP_CONVERT_CLIPBOARD, 0, 0);
        }
        if fx.sync_ui {
            post_sync_ui(fx.notify_hwnd);
        }
        if let Some(is_vi) = fx.osd_next {
            post(fx.notify_hwnd, crate::state::WM_APP_SHOW_OSD, usize::from(is_vi), 0);
        }
        if let Some((is_vi, force_show)) = fx.caret_osd {
            post_caret_osd_if_enabled(fx.notify_hwnd, is_vi, force_show, true);
        }
        if let Some(target_fg) = fx.post_convert_selection {
            post(fx.notify_hwnd, WM_APP_CONVERT_SELECTION, target_fg, 0);
        }
    }
    decision
}

fn combo_matches(
    c: &mskey_core::HotkeyCombo,
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    vk: u32,
) -> bool {
    c.key_code != 0
        && c.ctrl == ctrl
        && c.alt == alt
        && c.shift == shift
        && c.win_cmd == win
        && c.key_code == vk
}

fn is_reset_navigation_vk(vk: u16) -> bool {
    matches!(
        vk,
        VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT | VK_DELETE
            | VK_INSERT
    ) || (VK_F1..=VK_F24).contains(&vk)
}

fn map_action(
    act: EngineAction,
    trailing_vk: Option<u16>,
    literal: Option<char>,
    cfg: &mskey_core::Config,
    st: &AppState,
) -> KeyDecision {
    match crate::hook_send::build_replace_payload(act, trailing_vk, cfg, &st.fg_class, &st.fg_process) {
        Some(p) => KeyDecision::Inject(p),
        None if (literal.is_some() || trailing_vk == Some(VK_SPACE) || !st.shift_down)
            && output_pending() =>
        {
            KeyDecision::Forward(literal)
        }
        None => KeyDecision::Pass,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyText {
    None,
    Char(char),
    Untracked,
}

fn key_text(count: i32, unit: u16) -> KeyText {
    match count {
        0 => KeyText::None,
        1 => match char::from_u32(u32::from(unit)) {
            Some(ch) if ch.is_control() => KeyText::None,
            Some(ch) => KeyText::Char(ch),
            None => KeyText::Untracked,
        },
        _ => KeyText::Untracked,
    }
}

fn translate_vk_to_char(vk: u16, scan: u32, shift_down: bool, caps_on: bool) -> KeyText {
    let mut state = [0u8; 256];
    let _ = unsafe { GetKeyboardState(state.as_mut_ptr()) };
    if shift_down || key_is_down(VK_SHIFT) {
        state[VK_SHIFT as usize] = 0x80;
    } else {
        state[VK_SHIFT as usize] = 0;
    }
    state[VK_CONTROL as usize] = 0;
    state[VK_LCONTROL as usize] = 0;
    state[VK_RCONTROL as usize] = 0;
    state[VK_MENU as usize] = 0;
    state[VK_LMENU as usize] = 0;
    state[VK_RMENU as usize] = 0;
    state[VK_CAPITAL as usize] = if caps_on { 0x01 } else { 0 };
    let fg = unsafe { GetForegroundWindow() };
    let tid = if fg.is_null() {
        0
    } else {
        unsafe { GetWindowThreadProcessId(fg, ptr::null_mut()) }
    };
    let hkl = unsafe { GetKeyboardLayout(tid) };
    let mut out = [0u16; 4];
    let count = unsafe {
        ToUnicodeEx(
            vk as u32,
            scan,
            state.as_ptr(),
            out.as_mut_ptr(),
            out.len() as i32,
            0x04,
            hkl,
        )
    };
    key_text(count, out[0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook_send::{dispatch_payload_with, forward_typing_key_with, test_output};
    use mskey_core::{Config, Mechanism};
    use std::collections::VecDeque;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetWindowTextLengthW, GetWindowTextW, SendMessageW,
        WM_CHAR, WS_POPUP,
    };

    fn hotkey_event(st: &mut AppState, vk: u16, down: bool) -> bool {
        let mut fx = KeySideEffects::new();
        update_modifier_flags(st, HoldEnglishKey::None, vk, down);
        check_hotkey_decision(st, vk, down, !down, &mut fx);
        fx.should_save
    }

    fn letters_touched_here(keys: &str) -> usize {
        with_state(|st| st.engine.reset_all());
        keys.bytes()
            .map(|key| {
                let vk = u16::from(key.to_ascii_uppercase());
                let down = handle_key_event(vk, 0, true, false);
                let up = handle_key_event(vk, 0, false, true);
                [down, up]
                    .iter()
                    .filter(|decision| !matches!(decision, KeyDecision::Pass))
                    .count()
            })
            .sum()
    }

    #[test]
    fn sharing_app_that_cannot_take_the_foreground_still_gets_every_key() {
        let _state = crate::state::lock_test_state(Config {
            mechanism: Mechanism::CompatibleHook,
            ..Config::default()
        });
        let desk = crate::keyboard_relay::test_desk::Desk::new();
        assert_ne!(letters_touched_here("tieesng"), 0);

        desk.pointer_left();
        assert_eq!(letters_touched_here("tieesng"), 0);
        assert_eq!(with_state(|st| st.engine.current_word().to_string()), "");

        desk.pointer_returned();
        assert_ne!(letters_touched_here("tieesng"), 0);

        desk.pointer_left();
        desk.capture_mouse();
        assert_ne!(letters_touched_here("vieejt"), 0);
    }

    fn typing_state(cfg: Config) -> AppState {
        AppState::new(Config { disable_on_non_us_layout: false, ..cfg })
    }

    fn press(st: &mut AppState, vk: u16) -> KeyDecision {
        track_modifiers(st, vk, true);
        dispatch_typing_key(st, vk, 0, ptr::null_mut(), false)
    }

    fn press_letters(st: &mut AppState, keys: &str) {
        for key in keys.bytes() {
            press(st, u16::from(key.to_ascii_uppercase()));
        }
    }

    #[test]
    fn a_remapped_ctrl_shortcut_reaches_the_app_instead_of_adding_a_tone() {
        let mut st = typing_state(Config::default());
        press_letters(&mut st, "to");
        assert_eq!(st.engine.current_word(), "to");
        crate::state::test_keys::hold(&[VK_LCONTROL]);
        assert!(matches!(press(&mut st, b'S'.into()), KeyDecision::Pass));
        assert!(st.ctrl_down);
        assert_eq!(st.engine.current_word(), "");
        crate::state::test_keys::hold(&[]);
        press_letters(&mut st, "to");
        assert!(!st.ctrl_down);
        assert!(matches!(press(&mut st, b'S'.into()), KeyDecision::Inject(_)));
    }

    #[test]
    fn a_win_key_released_on_the_lock_screen_does_not_block_ctrl_shift() {
        let mut st = AppState::new(Config::default());
        track_modifiers(&mut st, VK_LWIN, true);
        assert!(st.win_down);
        let mut switched = false;
        for (vk, down, held) in [
            (VK_LCONTROL, true, &[][..]),
            (VK_LSHIFT, true, &[VK_LCONTROL][..]),
            (VK_LSHIFT, false, &[VK_LCONTROL, VK_LSHIFT][..]),
            (VK_LCONTROL, false, &[VK_LCONTROL][..]),
        ] {
            crate::state::test_keys::hold(held);
            let mut fx = KeySideEffects::new();
            track_modifiers(&mut st, vk, down);
            check_hotkey_decision(&mut st, vk, down, !down, &mut fx);
            switched |= fx.should_save;
        }
        crate::state::test_keys::hold(&[]);
        assert!(switched);
    }

    #[test]
    fn a_swallowed_hold_key_is_not_read_back_as_a_held_modifier() {
        let mut st = AppState::new(Config {
            hold_english_key: HoldEnglishKey::RightCtrl,
            ..Config::default()
        });
        track_modifiers(&mut st, VK_RCONTROL, true);
        assert!(!st.ctrl_down);
        crate::state::test_keys::hold(&[VK_LSHIFT]);
        track_modifiers(&mut st, b'A'.into(), true);
        crate::state::test_keys::hold(&[]);
        assert!(st.shift_down);
        assert!(!st.ctrl_down);
    }

    const TEST_WINDOW: usize = 1;

    fn state_with_window(cfg: Config) -> std::sync::MutexGuard<'static, ()> {
        let guard = crate::state::lock_test_state(Config { beep_on_switch: false, ..cfg });
        with_state(|st| st.main_hwnd = TEST_WINDOW);
        guard
    }

    fn leave_a_key_pending() {
        let sent = forward_typing_key_with(b'A'.into(), None, |events| events.len());
        assert_eq!(sent, Delivery::Complete);
        assert!(own_keys_in_flight());
    }

    #[test]
    fn a_new_foreground_window_reads_caps_lock_and_ends_hold_english() {
        let _state = state_with_window(Config::default());
        crate::state::test_keys::set_caps_lock(true);
        with_state(|st| {
            st.caps_lock_on = false;
            st.engine.set_temporary_english(true);
        });
        leave_a_key_pending();
        refresh_foreground();
        assert!(!with_state(|st| st.caps_lock_on));
        assert!(test_io::take_posted().contains(&WM_APP_SYNC_UI));

        test_output::acknowledge_all();
        refresh_foreground();
        assert!(with_state(|st| st.caps_lock_on));
        assert!(!test_io::take_posted().contains(&WM_APP_SYNC_UI));
        crate::state::test_keys::set_caps_lock(false);
    }

    #[test]
    fn a_hotkey_with_alt_sends_one_mask_key() {
        let _state = state_with_window(Config {
            switch_preset: SwitchPreset::AltZ,
            ..Config::default()
        });
        assert!(matches!(handle_key_event(VK_LMENU, 0, true, false), KeyDecision::Pass));
        assert!(test_output::take().is_empty());
        crate::state::test_keys::hold(&[VK_LMENU]);
        assert!(matches!(handle_key_event(b'Z'.into(), 0, true, false), KeyDecision::Consume));
        crate::state::test_keys::hold(&[]);
        let sent: Vec<_> = test_output::take().iter().map(|key| (key.wVk, key.dwFlags)).collect();
        assert_eq!(sent, [(VK_MASK, 0), (VK_MASK, KEYEVENTF_KEYUP)]);
        assert!(test_io::take_posted().contains(&WM_APP_SAVE_CONFIG));
        test_output::acknowledge_all();
    }

    #[test]
    fn moving_the_focus_and_typing_ask_for_a_password_check() {
        let _state = state_with_window(Config::default());
        let hooks = install_hooks();
        assert_eq!(test_io::take_added(), [WH_KEYBOARD_LL, WH_MOUSE_LL]);
        let watched = test_io::take_watched();
        let (_, focus_moved) = watched
            .iter()
            .find(|(event, _)| *event == EVENT_OBJECT_FOCUS)
            .expect("focus changes are watched");
        crate::uia::test_requests::take();
        unsafe { focus_moved.unwrap()(ptr::null_mut(), EVENT_OBJECT_FOCUS, ptr::null_mut(), 0, 0, 0, 0) };
        assert_eq!(crate::uia::test_requests::take(), [false]);
        drop(hooks);
        assert_eq!(test_io::take_removed().len(), 2);

        press(&mut typing_state(Config::default()), b'A'.into());
        assert_eq!(crate::uia::test_requests::take(), [false]);
    }

    #[test]
    fn the_watchdog_replaces_only_the_hooks_that_need_it() {
        let _state = state_with_window(Config::default());
        test_io::refuse(WH_MOUSE_LL);
        let _hooks = install_hooks();
        let keyboard = HOOKS.get().keyboard;
        assert!(!keyboard.is_null() && HOOKS.get().mouse.is_null());
        test_io::take_added();
        let started = WATCH.get().unwrap().last_check;
        let at = |secs| started + Duration::from_secs(secs);

        with_state(|st| st.engine.process_key('t'));
        test_io::refuse(0);
        check_hooks(at(5), 0);
        assert_eq!(test_io::take_added(), [WH_MOUSE_LL]);
        assert_eq!(HOOKS.get().keyboard, keyboard);
        assert!(test_io::take_removed().is_empty());
        assert_eq!(with_state(|st| st.engine.current_word()), "t");

        check_hooks(at(10), 0);
        assert!(test_io::take_added().is_empty());

        crate::state::test_keys::set_caps_lock(true);
        leave_a_key_pending();
        with_state(|st| st.engine.set_temporary_english(true));
        test_io::take_posted();
        check_hooks(at(20), 0);
        assert_eq!(test_io::take_added(), [WH_KEYBOARD_LL, WH_MOUSE_LL]);
        assert_eq!(test_io::take_removed().len(), 2);
        assert_eq!(test_io::take_posted(), [WM_APP_SYNC_UI]);
        assert_eq!(with_state(|st| st.engine.current_word()), "");
        assert!(!with_state(|st| st.caps_lock_on));

        check_hooks(at(25), SILENT_MS);
        assert_eq!(test_io::take_added().len(), 2);
        assert!(with_state(|st| st.caps_lock_on));
        check_hooks(at(30), SILENT_MS);
        assert!(test_io::take_added().is_empty());

        crate::state::test_keys::set_caps_lock(false);
        with_state(|st| st.engine.process_key('t'));
        HOOKS.set(HookHandles { keyboard: ptr::null_mut(), ..HOOKS.get() });
        check_hooks(at(35), 0);
        assert_eq!(test_io::take_added(), [WH_KEYBOARD_LL]);
        assert_eq!(with_state(|st| st.engine.current_word()), "");
        assert!(!with_state(|st| st.caps_lock_on));
        test_output::acknowledge_all();
    }

    #[test]
    fn keys_typed_by_another_program_end_the_current_word() {
        let mut st = typing_state(Config::default());
        press_letters(&mut st, "ma");
        for harmless in [VK_LSHIFT, VK_MASK, VK_NUMLOCK, VK_F24, 0xAD] {
            note_foreign_key(&mut st, harmless, true);
        }
        note_foreign_key(&mut st, b'X'.into(), false);
        assert_eq!(st.engine.current_word(), "ma");
        note_foreign_key(&mut st, b'X'.into(), true);
        assert_eq!(st.engine.current_word(), "");
        assert!(matches!(press(&mut st, b'S'.into()), KeyDecision::Pass));

        press_letters(&mut st, "baf");
        note_foreign_key(&mut st, VK_BACK, true);
        assert_eq!(st.engine.current_word(), "");
        let caps = st.caps_lock_on;
        note_foreign_key(&mut st, VK_CAPITAL, true);
        assert_ne!(st.caps_lock_on, caps);
    }

    #[test]
    fn two_shift_clicks_do_not_switch_the_mode() {
        let mut st = AppState::new(Config {
            switch_preset: SwitchPreset::ShiftShift,
            ..Config::default()
        });
        for msg in [WM_LBUTTONDOWN, WM_MOUSEWHEEL] {
            for _ in 0..2 {
                assert!(!hotkey_event(&mut st, VK_LSHIFT, true));
                handle_mouse_action(&mut st, msg);
                assert!(!hotkey_event(&mut st, VK_LSHIFT, false));
            }
        }
        assert!(!hotkey_event(&mut st, VK_LSHIFT, true));
        assert!(!hotkey_event(&mut st, VK_LSHIFT, false));
        assert!(!hotkey_event(&mut st, VK_LSHIFT, true));
        assert!(hotkey_event(&mut st, VK_LSHIFT, false));
    }

    #[test]
    fn hotkeys_with_alt_or_win_ask_for_a_mask_key() {
        let combo = |alt, win_cmd, ctrl| mskey_core::HotkeyCombo {
            ctrl,
            alt,
            shift: false,
            win_cmd,
            key_code: u32::from(b'J'),
        };
        for (alt, win, ctrl) in [(true, false, false), (false, true, false), (false, false, true)] {
            for slot in 0..3 {
                let mut cfg = Config { switch_preset: SwitchPreset::Custom, ..Config::default() };
                match slot {
                    0 => cfg.custom_switch_hotkey = combo(alt, win, ctrl),
                    1 => cfg.clipboard_convert_hotkey = combo(alt, win, ctrl),
                    _ => cfg.convert_selection_hotkey = combo(alt, win, ctrl),
                }
                let mut st = AppState::new(cfg);
                (st.alt_down, st.win_down, st.ctrl_down) = (alt, win, ctrl);
                let mut fx = KeySideEffects::new();
                let decision = check_hotkey_decision(&mut st, b'J'.into(), true, false, &mut fx);
                assert!(matches!(decision, Some(KeyDecision::Consume)), "slot {slot}");
                assert_eq!(fx.mask_modifier_tap, !ctrl, "slot {slot}");
            }
        }
    }

    #[test]
    fn the_clipboard_is_read_only_for_a_word_that_needs_it() {
        let macro_entry = |shortcut: &str, expansion: &str| mskey_core::MacroEntry {
            shortcut: shortcut.into(),
            expansion: expansion.into(),
            enabled: true,
        };
        let mut st = typing_state(Config {
            macro_enabled: true,
            macros: vec![macro_entry("dan", "[{clipboard}]"), macro_entry("fn", "x")],
            ..Config::default()
        });
        for word in ["mot", "fn"] {
            press_letters(&mut st, word);
            assert!(!matches!(press(&mut st, VK_SPACE), KeyDecision::NeedsClipboard), "{word}");
        }
        press_letters(&mut st, "dan");
        assert!(matches!(press(&mut st, VK_SPACE), KeyDecision::NeedsClipboard));
        let done = finish_with_clipboard(
            &mut st, VK_SPACE, 0, ptr::null_mut(), Some("abc".into()), true,
        );
        assert!(matches!(done, KeyDecision::Inject(p) if p.text == "[abc]"));

        press_letters(&mut st, "dan");
        assert!(matches!(press(&mut st, VK_SPACE), KeyDecision::NeedsClipboard));
        let late = finish_with_clipboard(&mut st, VK_SPACE, 0, ptr::null_mut(), None, false);
        assert!(matches!(late, KeyDecision::Pass));
        assert_eq!(st.engine.current_word(), "");
    }

    #[test]
    fn backspace_after_tab_or_enter_does_not_bring_back_the_previous_field() {
        for boundary in [VK_TAB, VK_RETURN] {
            let mut st = typing_state(Config::default());
            press_letters(&mut st, "ba");
            press(&mut st, boundary);
            assert!(matches!(press(&mut st, VK_BACK), KeyDecision::Pass));
            press_letters(&mut st, "an");
            assert_eq!(st.engine.current_word(), "an");
        }
    }

    #[test]
    fn dead_keys_the_menu_key_and_a_lone_alt_end_the_word() {
        assert_eq!(key_text(-1, 0x27), KeyText::Untracked);
        assert_eq!(key_text(2, 0x27), KeyText::Untracked);
        assert_eq!(key_text(0, 0), KeyText::None);
        assert_eq!(key_text(1, 0x1B), KeyText::None);
        assert_eq!(key_text(1, 0x61), KeyText::Char('a'));
        assert_eq!(key_text(1, 0xD800), KeyText::Untracked);

        let mut st = typing_state(Config::default());
        let cfg = st.engine.config().clone();
        for (text, word) in [(KeyText::None, "to"), (KeyText::Untracked, "")] {
            st.engine.reset_all();
            press_letters(&mut st, "to");
            let decision = dispatch_key_text(&mut st, 0xDE, text, &cfg, false);
            assert!(matches!(decision, KeyDecision::Pass));
            assert_eq!(st.engine.current_word(), word);
        }
        press_letters(&mut st, "to");
        press(&mut st, VK_APPS);
        assert_eq!(st.engine.current_word(), "");

        press_letters(&mut st, "to");
        track_alt_tap(&mut st, VK_LMENU, true);
        track_alt_tap(&mut st, VK_LMENU, true);
        assert_eq!(st.engine.current_word(), "to");
        track_alt_tap(&mut st, VK_LMENU, false);
        assert_eq!(st.engine.current_word(), "");
        assert!(matches!(press(&mut st, b'F'.into()), KeyDecision::Pass));

        st.engine.reset_all();
        press_letters(&mut st, "to");
        track_alt_tap(&mut st, VK_LMENU, true);
        track_alt_tap(&mut st, b'Z'.into(), true);
        track_alt_tap(&mut st, b'Z'.into(), false);
        track_alt_tap(&mut st, VK_LMENU, false);
        assert_eq!(st.engine.current_word(), "to");
    }

    #[test]
    fn hooks_are_reinstalled_only_when_they_look_dead() {
        let on_time = Duration::from_millis(5010);
        assert_eq!(reinstall_reason(false, on_time, 0, None), None);
        assert_eq!(reinstall_reason(false, on_time, -40, None), None);
        assert_eq!(reinstall_reason(true, on_time, 0, None), Some("missing"));
        assert_eq!(reinstall_reason(true, on_time, 2500, None), Some("silent"));
        assert_eq!(reinstall_reason(false, Duration::from_secs(9), 0, None), Some("stalled"));
        assert_eq!(reinstall_reason(false, on_time, 2500, None), Some("silent"));
        let recent = Some(Duration::from_secs(5));
        assert_eq!(reinstall_reason(false, on_time, 2500, recent), None);
        assert_eq!(reinstall_reason(false, on_time, 2500, Some(SILENT_RETRY)), Some("silent"));
    }

    #[test]
    fn a_macro_does_not_wait_for_the_clipboard_after_the_hook_ran_out_of_time() {
        let _call = HookCall::entered_at(Instant::now() - crate::hook_send::hook_budget());
        let result = read_clipboard_for_macro(|| panic!("clipboard read without time for it"));
        assert_eq!(result, (None, false));
    }

    #[test]
    fn a_key_that_overtakes_a_macro_cancels_the_replacement() {
        let read = |keys: &[(u16, bool)]| {
            read_clipboard_for_macro(|| {
                for &(vk, down) in keys {
                    assert!(overtakes_a_macro(vk, down));
                }
                Some("abc".into())
            })
            .1
        };
        assert!(!read(&[(b'X'.into(), true)]));
        assert!(read(&[(b'N'.into(), false), (VK_LSHIFT, true)]));
        assert!(!overtakes_a_macro(b'X'.into(), true));
    }

    #[test]
    fn caps_lock_is_counted_once_per_press_with_any_modifier() {
        let mut st = AppState::new(Config::default());
        st.ctrl_down = true;
        track_caps_lock_key(&mut st, VK_CAPITAL, true);
        track_caps_lock_key(&mut st, VK_CAPITAL, true);
        assert!(st.caps_lock_on);
        track_caps_lock_key(&mut st, VK_CAPITAL, false);
        track_caps_lock_key(&mut st, VK_CAPITAL, true);
        assert!(!st.caps_lock_on);
    }

    #[test]
    fn ctrl_shift_ignores_other_modifiers_and_shortcut_overlap() {
        for extra in [VK_LMENU, VK_RWIN, VK_RSHIFT, VK_RCONTROL, VK_TAB] {
            let mut st = AppState::new(Config::default());
            for (vk, down) in [
                (VK_LCONTROL, true),
                (VK_LSHIFT, true),
                (extra, true),
                (extra, false),
                (VK_LSHIFT, false),
                (VK_LCONTROL, false),
            ] {
                assert!(!hotkey_event(&mut st, vk, down), "extra key {extra:#x}");
                assert!(st.effective_vietnamese());
            }
        }
    }

    #[test]
    fn ctrl_shift_ignores_mouse_actions_and_preserves_scroll_composition() {
        for msg in [WM_LBUTTONDOWN, WM_RBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEWHEEL, WM_MOUSEHWHEEL, WM_XBUTTONDOWN] {
            let mut st = AppState::new(Config::default());
            hotkey_event(&mut st, VK_LCONTROL, true);
            hotkey_event(&mut st, VK_LSHIFT, true);
            st.engine.process_key('m');
            handle_mouse_action(&mut st, msg);
            if matches!(msg, WM_MOUSEWHEEL | WM_MOUSEHWHEEL) {
                assert_eq!(st.engine.current_word(), "m");
            }
            assert!(!hotkey_event(&mut st, VK_LSHIFT, false));
            assert!(!hotkey_event(&mut st, VK_LCONTROL, false));
            assert!(st.effective_vietnamese());
        }
    }

    #[test]
    fn ctrl_shift_must_be_a_short_uninterrupted_tap() {
        for elapsed in [500, 501] {
            let mut st = AppState::new(Config::default());
            let start = Instant::now();
            for (vk, down, ms) in [(VK_RSHIFT, true, 0), (VK_LCONTROL, true, 10),
                (VK_RSHIFT, false, 30), (VK_LCONTROL, false, elapsed)] {
                update_modifier_flags(&mut st, HoldEnglishKey::None, vk, down);
                assert_eq!(
                    CtrlShiftTap::update(&mut st, vk, down, start + Duration::from_millis(ms)),
                    ms == 500
                );
            }
        }
    }

    #[test]
    fn ctrl_shift_does_not_switch_when_a_shortcut_straddles_the_pair() {
        for events in [
            [(VK_LCONTROL, true), (0x56, true), (0x56, false), (VK_LSHIFT, true), (VK_LSHIFT, false), (VK_LCONTROL, false)],
            [(VK_LCONTROL, true), (VK_LSHIFT, true), (VK_LSHIFT, false), (0x56, true), (0x56, false), (VK_LCONTROL, false)],
        ] {
            let mut st = AppState::new(Config::default());
            for (key, down) in events {
                assert!(!hotkey_event(&mut st, key, down));
            }
            assert!(st.effective_vietnamese());
        }
    }

    #[test]
    fn ctrl_shift_cannot_follow_focus_to_another_window() {
        let mut st = AppState::new(Config::default());
        hotkey_event(&mut st, VK_LCONTROL, true);
        hotkey_event(&mut st, VK_LSHIFT, true);
        st.update_foreground(11, "editor.exe".into(), "Edit".into(), true);
        assert!(!hotkey_event(&mut st, VK_LCONTROL, false));
        assert!(!hotkey_event(&mut st, VK_LSHIFT, false));
        assert!(st.effective_vietnamese());
    }

    #[test]
    fn ctrl_shift_switches_once_after_both_keys_are_released() {
        for (first, second) in [(VK_LCONTROL, VK_RSHIFT), (VK_LSHIFT, VK_RCONTROL)] {
            for (up, last) in [(first, second), (second, first)] {
                let mut st = AppState::new(Config::default());
                for expected in [false, true] {
                    assert!(!hotkey_event(&mut st, first, true));
                    assert!(!hotkey_event(&mut st, second, true));
                    assert!(!hotkey_event(&mut st, up, false));
                    assert!(hotkey_event(&mut st, last, false));
                    assert_eq!(st.effective_vietnamese(), expected);
                }
            }
        }
    }

    #[test]
    fn a_held_hotkey_switches_once_until_released() {
        let mut st = AppState::new(Config {
            switch_preset: SwitchPreset::AltZ,
            ..Config::default()
        });
        let z = b'Z' as u16;
        st.alt_down = true;
        let mut press = |down: bool| {
            let mut fx = KeySideEffects::new();
            check_hotkey_decision(&mut st, z, down, !down, &mut fx);
            fx.should_save
        };
        assert!(press(true));
        assert!(!press(true));
        assert!(!press(true));
        assert!(!press(false));
        assert!(press(true));
        assert!(st.effective_vietnamese());

        let later = Instant::now() + HOTKEY_REPEAT_WINDOW + Duration::from_millis(1);
        assert!(!is_hotkey_repeat(&mut st, z, later));
    }

    fn traced_key(scan: u32) -> KBDLLHOOKSTRUCT {
        KBDLLHOOKSTRUCT {
            vkCode: 0x4F,
            scanCode: scan,
            flags: 0,
            time: unsafe { GetTickCount() },
            dwExtraInfo: 0,
        }
    }

    fn traced_payload(text: &str) -> ReplacePayload {
        ReplacePayload {
            backspaces: 1,
            text: text.to_string(),
            trailing_vk: None,
            browser_suggest_1: false,
            browser_suggest_2: false,
            use_clipboard: false,
            standard_key_send: false,
            scan_code_keys: false,
            compatible_hook: false,
            paste_via_shift_insert: false,
            send_delay_ms: 0,
        }
    }

    #[test]
    fn trace_records_decisions_and_hides_password_keys() {
        let _guard = crate::trace_win::test_guard();
        mskey_core::trace::set_enabled(true);
        trace_decision(
            &traced_key(0xA1B2),
            true,
            false,
            &KeyDecision::Inject(traced_payload("ô-visible")),
        );
        trace_decision(&traced_key(0xA1B3), false, false, &KeyDecision::Forward(Some('n')));
        trace_decision(
            &traced_key(0xC3D4),
            true,
            true,
            &KeyDecision::Inject(traced_payload("ô-secret")),
        );
        let text = mskey_core::trace::render("v", "windows", "now").unwrap();
        mskey_core::trace::set_enabled(false);

        let line = |needle: &str| text.lines().find(|line| line.contains(needle)).map(str::to_string);
        let replaced = line("sc=A1B2").expect("visible key line");
        assert!(replaced.contains(" key   vk=4F sc=A1B2 dn ext=0 inj=0 age="), "{replaced}");
        assert!(replaced.ends_with("-> replace"), "{replaced}");
        let out = line("ô-visible").expect("visible output line");
        assert!(out.contains(" out   bs=1 text=\"ô-visible\" trail=00 clip=0 std=0 delay=0"), "{out}");
        let forwarded = line("sc=A1B3").expect("forwarded key line");
        assert!(forwarded.contains(" up ") && forwarded.ends_with("-> forward"), "{forwarded}");
        assert!(text.contains(" out   forward text=\"n\""));
        assert!(text.lines().any(|line| line.contains(" key   key=hidden dn inj=0 age=") && line.ends_with("-> replace")));
        assert!(!text.contains("sc=C3D4"));
        assert!(!text.contains("ô-secret"));
    }

    struct HiddenEdit(HWND);

    impl HiddenEdit {
        fn new() -> Self {
            let hwnd = unsafe {
                CreateWindowExW(
                    0, windows_sys::w!("EDIT"), ptr::null(), WS_POPUP, 0, 0, 240, 40,
                    ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null(),
                )
            };
            assert!(!hwnd.is_null());
            Self(hwnd)
        }

        fn input(&self, unit: u16) {
            unsafe { SendMessageW(self.0, WM_CHAR, WPARAM::from(unit), 1) };
        }

        fn text(&self) -> String {
            let len = unsafe { GetWindowTextLengthW(self.0) };
            let mut text = vec![0; len as usize + 1];
            let read = unsafe { GetWindowTextW(self.0, text.as_mut_ptr(), len + 1) };
            String::from_utf16(&text[..read as usize]).unwrap()
        }

        fn deliver(&self, events: &mut VecDeque<INPUT>, count: usize) {
            for event in events.drain(..count.min(events.len())) {
                let key = unsafe { event.Anonymous.ki };
                if key.dwFlags & KEYEVENTF_KEYUP == 0 {
                    if key.dwFlags & KEYEVENTF_UNICODE != 0 {
                        self.input(key.wScan);
                    } else if matches!(key.wVk, VK_SPACE | VK_BACK) {
                        self.input(key.wVk);
                    } else {
                        panic!("unexpected virtual key {}", key.wVk);
                    }
                }
                acknowledge_output(key.dwExtraInfo);
            }
        }
    }

    impl Drop for HiddenEdit {
        fn drop(&mut self) {
            unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn chrome_shortcuts_cover_the_first_replacement_while_focus_is_loading() {
        let mut st = AppState::new(Config::default());
        let focus = 42 as HWND;
        let now = Instant::now();
        for (ctrl, alt, vk) in [(true, false, VK_L), (true, false, VK_T), (true, false, VK_E),
            (true, false, VK_K), (false, true, VK_D)] {
            st.update_foreground(42, "Chrome.exe".into(), "Chrome_WidgetWin_1".into(), true);
            st.ctrl_down = ctrl;
            st.alt_down = alt;
            track_address_shortcut(&mut st, vk, now);
            st.ctrl_down = false;
            st.alt_down = false;
            track_address_shortcut(&mut st, VK_D, now);
            assert!(use_address_shortcut(&st, focus, now));
            assert!(!use_address_shortcut(&st, focus, now + ADDRESS_SHORTCUT_WINDOW));
            assert!(!use_address_shortcut(&st, 43 as HWND, now));
            assert!(!use_address_shortcut(&st, ptr::null_mut(), now));
            st.update_foreground(44, "chrome.exe".into(), "Chrome_WidgetWin_1".into(), true);
            assert!(!use_address_shortcut(&st, 44 as HWND, now));
        }
        st.update_foreground(42, "Code.exe".into(), "Chrome_WidgetWin_1".into(), true);
        st.ctrl_down = true;
        track_address_shortcut(&mut st, VK_L, now);
        assert!(st.address_shortcut.is_none());
        st.fg_process = "chrome.exe".into();
        for vk in [VK_RETURN, VK_TAB, VK_ESCAPE, VK_SPACE, VK_F6, VK_LEFT] {
            st.ctrl_down = true;
            track_address_shortcut(&mut st, VK_L, now);
            st.ctrl_down = false;
            track_address_shortcut(&mut st, vk, now);
            assert!(!use_address_shortcut(&st, focus, now));
        }
        st.ctrl_down = true;
        track_address_shortcut(&mut st, VK_L, now);
        handle_mouse_action(&mut st, WM_LBUTTONDOWN);
        assert!(!use_address_shortcut(&st, focus, now));
    }

    #[test]
    fn completion_checks_skip_unrelated_edits_and_opt_outs() {
        let mut st = AppState::new(Config::default());
        let check = |state: &AppState, text| {
            needs_selection_check(&KeyDecision::Inject(traced_payload(text)), state)
        };
        assert!(check(&st, "đ"));
        for text in ["", "dd", "d", "đi", "🚀"] {
            assert!(!check(&st, text));
        }
        st.fg_class = "ConsoleWindowClass".into();
        assert!(!check(&st, "đ"));
        let disabled = AppState::new(Config { fix_browser_suggest_1: false, ..Config::default() });
        assert!(!check(&disabled, "đ"));
    }

    #[test]
    fn inline_completion_after_the_first_letter_does_not_leave_it_behind() {
        use windows_sys::Win32::UI::Controls::EM_SETSEL;

        for (first, second, expected) in [('d', 'd', "đ"), ('D', 'd', "Đ"), ('a', 'a', "â"), ('a', 's', "á")] {
            for suffix in ["omain", "x", ""] {
                let cfg = Config { mechanism: Mechanism::CompatibleHook, ..Config::default() };
                let mut st = AppState::new(cfg.clone());
                let field = HiddenEdit::new();
                assert_eq!(st.engine.process_key(first), EngineAction::PassThrough);
                for unit in format!("ok {first}{suffix}").encode_utf16() {
                    field.input(unit);
                }
                unsafe { SendMessageW(field.0, EM_SETSEL, 4, 4 + suffix.len() as isize) };
                let result = dispatch_key_text(&mut st, second as u16, KeyText::Char(second), &cfg, false);
                assert!(needs_selection_check(&result, &st));
                let KeyDecision::Inject(mut payload) = result else { panic!("no replacement") };
                payload.browser_suggest_1 = crate::platform_extra::has_selected_suffix(field.0);
                assert_eq!(payload.browser_suggest_1, !suffix.is_empty());
                let mut events = VecDeque::new();
                let delivery = dispatch_payload_with(payload, 0, |batch| {
                    events.extend(batch);
                    batch.len()
                });
                assert_eq!(delivery, Delivery::Complete);
                field.deliver(&mut events, usize::MAX);
                assert_eq!(field.text(), format!("ok {expected}"), "{first}{second} suffix={suffix}");
            }
        }
    }

    fn type_into_edit(
        keys: &str,
        shift_on_space: bool,
        mut events_to_deliver: impl FnMut(char) -> usize,
    ) -> String {
        let cfg = Config {
            mechanism: Mechanism::CompatibleHook,
            ..Config::default()
        };
        let mut st = AppState::new(cfg.clone());
        let field = HiddenEdit::new();
        let mut queued = VecDeque::new();
        for ch in keys.chars() {
            st.shift_down = ch.is_ascii_uppercase() || (ch == ' ' && shift_on_space);
            let space = (ch == ' ').then_some(VK_SPACE);
            let backspace = ch == '\x08';
            let literal = (space.is_none() && !backspace).then_some(ch);
            let action = if backspace {
                st.engine.process_backspace()
            } else {
                st.engine.process_key(ch)
            };
            let decision = map_action(action, space, literal, &cfg, &st);
            let mut submit = |events: &[INPUT]| {
                queued.extend(events.iter().copied());
                events.len()
            };
            match decision {
                KeyDecision::Pass => field.input(ch as u16),
                KeyDecision::Inject(payload) => {
                    assert_eq!(dispatch_payload_with(payload, 0, &mut submit), Delivery::Complete);
                }
                KeyDecision::Forward(literal) => {
                    let vk = ch.to_ascii_uppercase() as u16;
                    assert_eq!(forward_typing_key_with(vk, literal, submit), Delivery::Complete);
                }
                KeyDecision::Consume | KeyDecision::NeedsClipboard => {
                    panic!("unexpected swallowed key")
                }
            }
            field.deliver(&mut queued, events_to_deliver(ch));
        }
        field.deliver(&mut queued, usize::MAX);
        assert!(!output_pending());
        field.text()
    }

    #[test]
    fn hold_english_swallows_the_key_up_only_after_swallowing_the_key_down() {
        let hold = HoldEnglishKey::RightCtrl;
        let cfg = Config {
            hold_english_key: hold,
            ..Config::default()
        };
        let mut st = AppState::new(cfg);
        let mut fx = KeySideEffects::new();

        update_modifier_flags(&mut st, hold, VK_LSHIFT, true);
        update_modifier_flags(&mut st, hold, VK_RCONTROL, true);
        assert!(st.ctrl_down);
        assert!(handle_hold_english(&mut st, hold, VK_RCONTROL, true, false, &mut fx).is_none());
        update_modifier_flags(&mut st, hold, VK_RCONTROL, false);
        assert!(!st.ctrl_down);
        assert!(handle_hold_english(&mut st, hold, VK_RCONTROL, false, true, &mut fx).is_none());
        update_modifier_flags(&mut st, hold, VK_LSHIFT, false);

        update_modifier_flags(&mut st, hold, VK_RCONTROL, true);
        assert!(!st.ctrl_down);
        assert!(matches!(
            handle_hold_english(&mut st, hold, VK_RCONTROL, true, false, &mut fx),
            Some(KeyDecision::Consume)
        ));
        assert!(st.engine.is_temporary_english());
        update_modifier_flags(&mut st, hold, VK_LSHIFT, true);
        update_modifier_flags(&mut st, hold, VK_RCONTROL, true);
        assert!(!st.ctrl_down);
        assert!(matches!(
            handle_hold_english(&mut st, hold, VK_RCONTROL, true, false, &mut fx),
            Some(KeyDecision::Consume)
        ));
        update_modifier_flags(&mut st, hold, VK_RCONTROL, false);
        assert!(matches!(
            handle_hold_english(&mut st, hold, VK_RCONTROL, false, true, &mut fx),
            Some(KeyDecision::Consume)
        ));
        assert!(!st.engine.is_temporary_english());
        assert!(!st.ctrl_down);

        update_modifier_flags(&mut st, hold, VK_LSHIFT, false);
        update_modifier_flags(&mut st, hold, VK_RCONTROL, true);
        assert!(matches!(
            handle_hold_english(&mut st, hold, VK_RCONTROL, true, false, &mut fx),
            Some(KeyDecision::Consume)
        ));
        assert!(st.hold_key_swallowed);
        st.engine.set_temporary_english(false);
        update_modifier_flags(&mut st, hold, VK_LSHIFT, true);
        update_modifier_flags(&mut st, hold, VK_RCONTROL, true);
        assert!(st.ctrl_down);
        assert!(handle_hold_english(&mut st, hold, VK_RCONTROL, true, false, &mut fx).is_none());
        update_modifier_flags(&mut st, hold, VK_RCONTROL, false);
        assert!(!st.ctrl_down);
        assert!(handle_hold_english(&mut st, hold, VK_RCONTROL, false, true, &mut fx).is_none());
    }

    #[test]
    fn pending_replacements_reach_a_native_edit_across_delivery_schedules() {
        let cases = [
            ("vaf", "và"),
            ("lafm", "làm"),
            ("lamf", "làm"),
            ("aws aas awf aaj vaf lafm cacs ", "ắ ấ ằ ậ và làm các "),
            ("cacs casc", "các các"),
            ("asb", "áb"),
            ("tieengs vieetj laf ", "tiếng việt là "),
            ("vaf vaf vaf, lafm lamf!", "và và và, làm làm!"),
            ("ma mas maf mar max maj.", "ma má mà mả mã mạ."),
            ("DDi DDoong DDAA", "Đi Đông ĐÂ"),
            ("VAF LAFM LAMF", "VÀ LÀM LÀM"),
            ("truwowngf truwongf", "trường trường"),
            ("Tieesng Vieejt raast tuyeejt vowfi!", "Tiếng Việt rất tuyệt vời!"),
            ("tieesn\x08ng", "tiếng"),
            ("con mefo\x08s", "con mé"),
            ("meo \x08\x08\x08\x08cho", "cho"),
            ("dessskf\x08\x08\x08kflow ", "deskflow "),
            ("deffine \x08 texxtk\x08 ejject ", "define text eject "),
            ("derrivek\x08 sessionk\x08 tieesng ", "derive session tiếng "),
        ];
        for (keys, expected) in cases {
            for rate in [0, 1, 3, usize::MAX] {
                assert_eq!(type_into_edit(keys, false, |_| rate), expected, "{keys:?} at {rate}");
            }
        }
    }

    #[test]
    fn space_with_shift_held_follows_pending_replacements() {
        for rate in [0, 1, 3, usize::MAX] {
            assert_eq!(type_into_edit("AS DD ", true, |_| rate), "Á Đ ", "rate {rate}");
        }
    }

    #[test]
    fn delayed_space_commit_preserves_the_next_words_first_letter() {
        let text = type_into_edit("keep banj", false, |ch| {
            if ch == ' ' {
                std::thread::sleep(std::time::Duration::from_millis(1100));
                0
            } else {
                usize::MAX
            }
        });
        assert_eq!(text, "keep bạn");
    }
}
