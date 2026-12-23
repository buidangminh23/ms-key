use std::ptr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use mskey_core::{EngineAction, HoldEnglishKey, SwitchPreset};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, GetKeyboardState, ToUnicodeEx, VK_BACK, VK_CAPITAL,
    VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F6, VK_F24, VK_HOME, VK_INSERT,
    VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PACKET, VK_PRIOR,
    VK_RCONTROL,
    VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetWindowThreadProcessId, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_EXTENDED, LLKHF_INJECTED, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN,
    WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN,
};

use crate::hook_send::{
    Delivery, MSKEY_EXTRA_INFO, ReplacePayload, acknowledge_output,
    dispatch_payload, forward_typing_key, output_pending, send_capslock_tap,
};
use crate::platform::{play_switch_beep, query_foreground_info};
use crate::state::{
    AppState, WM_APP_CONVERT_CLIPBOARD, WM_APP_CONVERT_SELECTION, WM_APP_SAVE_CONFIG,
    WM_APP_SYNC_UI, WM_APP_UPDATE_CARET_OSD, with_state,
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

pub struct HookGuard {
    kb_hook: HHOOK,
    mouse_hook: HHOOK,
    win_event: HWINEVENTHOOK,
}

impl Drop for HookGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.kb_hook.is_null() {
                UnhookWindowsHookEx(self.kb_hook);
            }
            if !self.mouse_hook.is_null() {
                UnhookWindowsHookEx(self.mouse_hook);
            }
            if !self.win_event.is_null() {
                UnhookWinEvent(self.win_event);
            }
        }
    }
}

pub fn install_hooks() -> HookGuard {
    let kb_hook =
        unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), ptr::null_mut(), 0) };
    let mouse_hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), ptr::null_mut(), 0) };
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let win_event = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            ptr::null_mut(),
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    };
    refresh_foreground();
    HookGuard {
        kb_hook,
        mouse_hook,
        win_event,
    }
}

fn post_caret_osd_if_enabled(hwnd: HWND, is_vi: bool, force_show: bool, caret_enabled: bool) {
    if !hwnd.is_null() && (caret_enabled || force_show) {
        unsafe {
            PostMessageW(
                hwnd,
                WM_APP_UPDATE_CARET_OSD,
                if is_vi { 1 } else { 0 },
                if force_show { 1 } else { 0 },
            );
        }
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
    let (notify_hw, is_vi, caret_on) = with_state(|st| {
        st.engine.set_temporary_english(false);
        st.hold_key_swallowed = false;
        st.update_foreground(hwnd as usize, proc_name, class_name, is_us);
        (
            st.main_window(),
            st.effective_vietnamese(),
            st.engine.config().show_caret_osd,
        )
    });
    if !notify_hw.is_null() {
        post_caret_osd_if_enabled(notify_hw, is_vi, false, caret_on);
    }
}

fn refresh_keyboard_relay() {
    let relayed = crate::keyboard_relay::keyboard_controls_another_computer();
    if !with_state(|st| st.update_keyboard_relayed(relayed)) {
        return;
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
    if !matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
        return None;
    }
    crate::uia::notify_focus_check();
    mskey_core::trace_event!("reset", "mouse");
    st.engine.reset_all();
    st.engine.config().show_caret_osd.then(|| (st.main_window(), st.effective_vietnamese()))
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let msg = wparam as u32;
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
        if kb.vkCode as u16 == VK_CAPITAL && !crate::hook_send::is_own_output(kb.dwExtraInfo) {
            let pressed = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            crate::state::try_with_state(|st| st.note_external_capslock(pressed));
        }
        return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) };
    }
    let msg = wparam as u32;
    let is_down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
    let is_up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
    if crate::state::state_is_held_here() {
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
        KeyDecision::Pass | KeyDecision::Consume => {}
    }
}

#[cfg(test)]
pub(crate) mod e2e_gate {
    use std::sync::atomic::{AtomicU64, AtomicUsize};

    pub static TAG: AtomicUsize = AtomicUsize::new(0);
    pub static FORWARDED: AtomicU64 = AtomicU64::new(0);
    pub static INJECTED: AtomicU64 = AtomicU64::new(0);
}

enum KeyDecision {
    Pass,
    Consume,
    Forward(Option<char>),
    Inject(ReplacePayload),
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
        _ if is_down => {
            if st.l_ctrl_down && unsafe { GetAsyncKeyState(VK_LCONTROL as i32) } >= 0 {
                st.l_ctrl_down = false;
            }
            if st.r_ctrl_down && unsafe { GetAsyncKeyState(VK_RCONTROL as i32) } >= 0 {
                st.r_ctrl_down = false;
            }
            if st.l_shift_down && unsafe { GetAsyncKeyState(VK_LSHIFT as i32) } >= 0 {
                st.l_shift_down = false;
            }
            if st.r_shift_down && unsafe { GetAsyncKeyState(VK_RSHIFT as i32) } >= 0 {
                st.r_shift_down = false;
            }
            if st.l_alt_down && unsafe { GetAsyncKeyState(VK_LMENU as i32) } >= 0 {
                st.l_alt_down = false;
            }
            if st.r_alt_down && unsafe { GetAsyncKeyState(VK_RMENU as i32) } >= 0 {
                st.r_alt_down = false;
            }
            if st.l_win_down && unsafe { GetAsyncKeyState(VK_LWIN as i32) } >= 0 {
                st.l_win_down = false;
            }
            if st.r_win_down && unsafe { GetAsyncKeyState(VK_RWIN as i32) } >= 0 {
                st.r_win_down = false;
            }
        }
        _ => {}
    }
    st.ctrl_down = st.l_ctrl_down || st.r_ctrl_down;
    st.shift_down = st.l_shift_down || st.r_shift_down;
    st.alt_down = st.l_alt_down || st.r_alt_down;
    st.win_down = st.l_win_down || st.r_win_down;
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
        fx.notify_hwnd = st.main_window();
        fx.post_convert_selection = Some(st.fg_hwnd);
        return Some(KeyDecision::Consume);
    }
    None
}

fn maybe_preload_macro_clipboard(st: &mut AppState) {
    let cfg = st.engine.config();
    if cfg.macro_enabled
        && !st.engine.raw_word().is_empty()
        && cfg
            .macros
            .iter()
            .any(|m| m.enabled && m.expansion.contains("{clipboard}"))
    {
        st.engine
            .set_clipboard_text(crate::platform_extra::read_clipboard_text());
    }
}

fn dispatch_typing_key(st: &mut AppState, vk: u16, scan: u32, focus: HWND) -> KeyDecision {
    if !mskey_core::trace::enabled() {
        return dispatch_typing_key_untraced(st, vk, scan, focus);
    }
    let before = st.engine.current_word();
    let decision = dispatch_typing_key_untraced(st, vk, scan, focus);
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

fn dispatch_typing_key_untraced(st: &mut AppState, vk: u16, scan: u32, focus: HWND) -> KeyDecision {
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
        maybe_preload_macro_clipboard(st);
        return map_action(
            st.engine.process_delimiter('\n'),
            Some(VK_RETURN),
            None,
            &cfg,
            st,
        );
    }
    if vk == VK_TAB {
        maybe_preload_macro_clipboard(st);
        return map_action(
            st.engine.process_delimiter('\t'),
            Some(VK_TAB),
            None,
            &cfg,
            st,
        );
    }
    let Some(ch) = translate_vk_to_char(vk, scan, st.shift_down, st.caps_lock_on) else {
        return KeyDecision::Pass;
    };
    if st.engine.is_active_delimiter(ch) {
        maybe_preload_macro_clipboard(st);
    }
    let trailing = if ch == ' ' { Some(VK_SPACE) } else { None };
    map_action(
        st.engine.process_key(ch),
        trailing,
        trailing.is_none().then_some(ch),
        &cfg,
        st,
    )
}

const HOTKEY_REPEAT_WINDOW: Duration = Duration::from_millis(1100);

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
        with_state(|st| st.ctrl_shift = CtrlShiftTap::Idle);
        return KeyDecision::Pass;
    }
    let cached_fg = with_state(|st| st.fg_hwnd);
    if fg_now != 0 && fg_now != cached_fg {
        refresh_foreground();
    }
    refresh_keyboard_relay();

    let mut fx = KeySideEffects::new();

    let decision = with_state(|st| {
        let hold_key = st.engine.config().hold_english_key;
        update_modifier_flags(st, hold_key, vk, is_down);
        if crate::ui_extras::is_typing_preview(fg_now) || st.keyboard_relayed {
            st.ctrl_shift = CtrlShiftTap::Idle;
            if vk == VK_CAPITAL {
                if is_down && !st.caps_key_down {
                    st.caps_lock_on = !st.caps_lock_on;
                }
                st.caps_key_down = is_down;
            }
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
        if vk == VK_CAPITAL {
            if is_down && !st.caps_key_down {
                st.caps_key_down = true;
                if !st.ctrl_down && !st.alt_down && !st.win_down {
                    st.caps_lock_on = !st.caps_lock_on;
                }
            } else if is_up {
                st.caps_key_down = false;
            }
        }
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
        dispatch_typing_key(st, vk, scan, focus)
    });

    if fx.send_os_capslock {
        send_capslock_tap();
    }
    if fx.should_beep {
        play_switch_beep();
    }
    if fx.notify_hwnd.is_null() {
        if fx.should_save {
            let cfg = with_state(|st| st.engine.config().clone());
            crate::platform::save_config(&cfg);
        }
        if fx.post_convert_clipboard {
            let charset = with_state(|st| st.engine.config().charset);
            crate::hook_send::convert_clipboard_now(charset);
        }
    } else {
        unsafe {
            if fx.should_save {
                PostMessageW(fx.notify_hwnd, WM_APP_SAVE_CONFIG, 0, 0);
            }
            if fx.post_convert_clipboard {
                PostMessageW(fx.notify_hwnd, WM_APP_CONVERT_CLIPBOARD, 0, 0);
            }
            if fx.sync_ui {
                PostMessageW(fx.notify_hwnd, WM_APP_SYNC_UI, 0, 0);
            }
            if let Some(is_vi) = fx.osd_next {
                PostMessageW(
                    fx.notify_hwnd,
                    crate::state::WM_APP_SHOW_OSD,
                    if is_vi { 1 } else { 0 },
                    0,
                );
            }
            if let Some((is_vi, force_show)) = fx.caret_osd {
                PostMessageW(
                    fx.notify_hwnd,
                    WM_APP_UPDATE_CARET_OSD,
                    if is_vi { 1 } else { 0 },
                    if force_show { 1 } else { 0 },
                );
            }
            if let Some(target_fg) = fx.post_convert_selection {
                PostMessageW(
                    fx.notify_hwnd,
                    WM_APP_CONVERT_SELECTION,
                    target_fg,
                    0,
                );
            }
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

fn translate_vk_to_char(vk: u16, scan: u32, shift_down: bool, caps_on: bool) -> Option<char> {
    let mut state = [0u8; 256];
    let _ = unsafe { GetKeyboardState(state.as_mut_ptr()) };
    if shift_down || unsafe { GetAsyncKeyState(VK_SHIFT as i32) } < 0 {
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
    if count != 1 {
        return None;
    }
    char::from_u32(out[0] as u32).filter(|c| !c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook_send::{dispatch_payload_with, forward_typing_key_with};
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
        crate::state::init_state(Config {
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
                KeyDecision::Consume => panic!("unexpected swallowed key"),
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
