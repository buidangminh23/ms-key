use std::cell::Cell;
use std::sync::{Mutex, OnceLock};

use mskey_core::{Config, Engine};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, VK_CAPITAL};

pub const WM_APP_TRAY: u32 = 0x8001;
pub const WM_APP_SYNC_UI: u32 = 0x8002;
pub const WM_APP_TOGGLE_VE: u32 = 0x8003;
pub const WM_APP_OPEN_CONVERT: u32 = 0x8004;
pub const WM_APP_OPEN_MAIN: u32 = 0x8005;
pub const WM_APP_SHOW_OSD: u32 = 0x8006;
pub const WM_APP_CONVERT_SELECTION: u32 = 0x8007;
pub const WM_APP_UPDATE_CARET_OSD: u32 = 0x8008;
pub const WM_APP_UPDATE_RESULT: u32 = 0x8009;
pub const WM_APP_SAVE_CONFIG: u32 = 0x800A;
pub const WM_APP_CONVERT_CLIPBOARD: u32 = 0x800B;
pub const WM_APP_CONFIG_RELOADED: u32 = 0x800E;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AltTap {
    #[default]
    Up,
    Alone,
    Used,
}

pub struct AppState {
    pub engine: Engine,
    pub main_hwnd: usize,
    pub fg_process: String,
    pub fg_class: String,
    pub fg_is_us: bool,
    pub fg_hwnd: usize,
    pub address_shortcut: Option<std::time::Instant>,
    focused_control: usize,
    pub last_typing_hwnd: usize,
    pub suspend_typing_for_hotkey: bool,
    pub ctrl_shift: crate::hook::CtrlShiftTap,
    pub ctrl_down: bool,
    pub shift_down: bool,
    pub alt_down: bool,
    pub win_down: bool,
    pub l_ctrl_down: bool,
    pub r_ctrl_down: bool,
    pub l_shift_down: bool,
    pub r_shift_down: bool,
    pub l_alt_down: bool,
    pub r_alt_down: bool,
    pub l_win_down: bool,
    pub r_win_down: bool,
    pub caps_lock_on: bool,
    pub caps_key_down: bool,
    pub hold_key_swallowed: bool,
    pub external_caps_down: bool,
    pub hotkey_down: Option<(u16, std::time::Instant)>,
    pub keyboard_relayed: bool,
    pub alt_tap: AltTap,
}

pub fn key_is_down(vk: u16) -> bool {
    #[cfg(test)]
    if let Some(held) = test_keys::is_held(vk) {
        return held;
    }
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}

pub fn os_caps_lock_on() -> bool {
    #[cfg(test)]
    if let Some(on) = test_keys::caps_lock() {
        return on;
    }
    unsafe { GetKeyState(VK_CAPITAL as i32) & 1 != 0 }
}

#[cfg(test)]
pub mod test_keys {
    use std::cell::{Cell, RefCell};
    use std::sync::atomic::Ordering;

    thread_local! {
        static HELD: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
        static CAPS: Cell<bool> = const { Cell::new(false) };
    }

    pub fn simulated() -> bool {
        crate::hook::e2e_gate::TAG.load(Ordering::Relaxed) == 0
    }

    pub fn is_held(vk: u16) -> Option<bool> {
        simulated().then(|| HELD.with_borrow(|held| held.contains(&vk)))
    }

    pub fn caps_lock() -> Option<bool> {
        simulated().then(|| CAPS.get())
    }

    pub fn hold(keys: &[u16]) {
        HELD.set(keys.to_vec());
    }

    pub fn set_caps_lock(on: bool) {
        CAPS.set(on);
    }
}

static STATE: OnceLock<Mutex<AppState>> = OnceLock::new();

#[cfg(test)]
pub fn lock_test_state(config: Config) -> std::sync::MutexGuard<'static, ()> {
    static USER: Mutex<()> = Mutex::new(());
    let user = USER.lock().unwrap_or_else(|e| e.into_inner());
    init_state(config.clone());
    with_state(|st| *st = AppState::new(config));
    user
}

pub fn init_state(config: Config) {
    let mut state = AppState::new(config);
    state
        .engine
        .set_clock_offset_secs(crate::platform_extra::local_utc_offset_secs());
    let _ = STATE.set(Mutex::new(state));
}

fn own_process_name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default()
    })
}

fn is_shell_or_own_window(class_name: &str, process: &str) -> bool {
    let own = own_process_name();
    matches!(
        class_name,
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "MSKeyMainWindow"
            | "MSKeyConvertPopup"
            | "MSKeyCaretHUD"
            | "MSKeySwitchOSD"
    ) || (!own.is_empty() && process.eq_ignore_ascii_case(own))
}

impl AppState {
    pub fn new(config: Config) -> Self {
        let engine = Engine::new(config);
        AppState {
            engine,
            main_hwnd: 0,
            fg_process: String::new(),
            fg_class: String::new(),
            fg_is_us: true,
            fg_hwnd: 0,
            address_shortcut: None,
            focused_control: 0,
            last_typing_hwnd: 0,
            suspend_typing_for_hotkey: false,
            ctrl_shift: Default::default(),
            ctrl_down: false,
            shift_down: false,
            alt_down: false,
            win_down: false,
            l_ctrl_down: false,
            r_ctrl_down: false,
            l_shift_down: false,
            r_shift_down: false,
            l_alt_down: false,
            r_alt_down: false,
            l_win_down: false,
            r_win_down: false,
            caps_lock_on: os_caps_lock_on(),
            caps_key_down: false,
            hold_key_swallowed: false,
            external_caps_down: false,
            hotkey_down: None,
            keyboard_relayed: false,
            alt_tap: AltTap::Up,
        }
    }
}

thread_local! {
    static HOLDING_STATE: Cell<bool> = const { Cell::new(false) };
}

struct StateHold;

impl StateHold {
    fn enter() -> Self {
        assert!(
            !HOLDING_STATE.replace(true),
            "state lock re-entered on the same thread"
        );
        Self
    }
}

impl Drop for StateHold {
    fn drop(&mut self) {
        HOLDING_STATE.set(false);
    }
}

pub fn state_is_held_here() -> bool {
    HOLDING_STATE.get()
}

pub fn try_with_state<R>(f: impl FnOnce(&mut AppState) -> R) -> Option<R> {
    if HOLDING_STATE.get() || STATE.get().is_none() {
        return None;
    }
    Some(with_state(f))
}

pub fn with_state<R>(f: impl FnOnce(&mut AppState) -> R) -> R {
    let lock = STATE.get().expect("state initialized");
    let _hold = StateHold::enter();
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

impl AppState {
    pub fn main_window(&self) -> HWND {
        self.main_hwnd as HWND
    }

    pub fn update_input_focus(&mut self, hwnd: HWND) -> bool {
        if self.focused_control == hwnd as usize {
            return false;
        }
        self.focused_control = hwnd as usize;
        self.ctrl_shift = Default::default();
        self.engine.reset_all();
        true
    }

    pub fn note_external_capslock(&mut self, is_down: bool) {
        if is_down && !self.external_caps_down {
            self.caps_lock_on = !self.caps_lock_on;
        }
        self.external_caps_down = is_down;
    }

    pub fn sync_caps_lock(&mut self) {
        self.caps_lock_on = os_caps_lock_on();
        self.caps_key_down &= key_is_down(VK_CAPITAL);
        self.external_caps_down &= key_is_down(VK_CAPITAL);
    }

    pub fn forget_unseen_keys(&mut self, caps_settled: bool) -> bool {
        self.ctrl_shift = Default::default();
        self.hotkey_down = None;
        self.alt_tap = AltTap::Up;
        if caps_settled {
            self.sync_caps_lock();
        }
        self.engine.reset_all();
        self.cancel_hold_english()
    }

    pub fn cancel_hold_english(&mut self) -> bool {
        let was_active = self.engine.is_temporary_english();
        self.engine.set_temporary_english(false);
        self.hold_key_swallowed = false;
        was_active
    }

    pub fn effective_vietnamese(&self) -> bool {
        self.engine.is_vietnamese_active()
    }

    pub fn set_user_vietnamese(&mut self, enabled: bool) {
        self.ctrl_shift = Default::default();
        self.engine.set_vietnamese_enabled(enabled);
    }

    pub fn swap_config(&mut self, expected: &Config, next: &Config) -> bool {
        let current = self.engine.config();
        if current != expected {
            return false;
        }
        let types_differently = current.vietnamese_enabled != next.vietnamese_enabled
            || current.input_method != next.input_method
            || current.charset != next.charset
            || current.custom_keymap != next.custom_keymap;
        self.engine.update_config(next.clone());
        if types_differently {
            self.ctrl_shift = Default::default();
            self.engine.reset_all();
        }
        true
    }

    pub fn update_keyboard_relayed(&mut self, relayed: bool) -> bool {
        if relayed == self.keyboard_relayed {
            return false;
        }
        self.keyboard_relayed = relayed;
        self.address_shortcut = None;
        self.ctrl_shift = Default::default();
        self.hotkey_down = None;
        self.alt_tap = AltTap::Up;
        self.cancel_hold_english();
        self.engine.reset_all();
        true
    }

    pub fn update_foreground(
        &mut self,
        hwnd: usize,
        process: String,
        class_name: String,
        is_us: bool,
    ) {
        if hwnd != self.fg_hwnd {
            self.address_shortcut = None;
            self.ctrl_shift = Default::default();
            self.alt_tap = AltTap::Up;
        }
        if is_shell_or_own_window(&class_name, &process) {
            self.fg_hwnd = hwnd;
            self.engine.reset_all();
            return;
        }
        self.fg_hwnd = hwnd;
        if hwnd != 0
            && hwnd != self.main_hwnd
            && !matches!(
                class_name.as_str(),
                "Shell_TrayWnd"
                    | "NotifyIconOverflowWindow"
                    | "TopLevelWindowForOverflowXamlIsland"
                    | "MSKeyConvertPopup"
                    | "MSKeyCaretHUD"
                    | "MSKeySwitchOSD"
            )
        {
            self.last_typing_hwnd = hwnd;
        }
        self.fg_class = class_name;
        self.fg_is_us = is_us;
        self.engine.reset_all();
        self.fg_process = process;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mskey_core::EngineAction;

    #[test]
    fn first_letter_in_a_new_control_starts_its_own_word() {
        let mut st = AppState::new(Config::default());
        let first = 1 as HWND;
        let second = 2 as HWND;
        st.update_input_focus(first);
        st.engine.process_key('m');
        st.update_input_focus(first);
        st.engine.process_key('a');
        assert_eq!(st.engine.current_word(), "ma");

        st.update_input_focus(second);
        assert_eq!(st.engine.process_key('s'), EngineAction::PassThrough);
        assert_eq!(st.engine.current_word(), "s");
    }

    #[test]
    fn capslock_pressed_by_another_program_is_counted_once_per_press() {
        let mut st = AppState::new(Config::default());
        let before = st.caps_lock_on;
        st.note_external_capslock(true);
        st.note_external_capslock(true);
        st.note_external_capslock(false);
        assert_eq!(st.caps_lock_on, !before);
        st.note_external_capslock(true);
        st.note_external_capslock(false);
        assert_eq!(st.caps_lock_on, before);
    }

    #[test]
    fn capslock_changed_out_of_sight_is_read_back_from_windows() {
        let mut st = AppState::new(Config::default());
        assert!(!st.caps_lock_on);
        st.caps_key_down = true;
        test_keys::set_caps_lock(true);
        st.sync_caps_lock();
        assert!(st.caps_lock_on);
        assert!(!st.caps_key_down);
        test_keys::set_caps_lock(false);
        st.sync_caps_lock();
        assert!(!st.caps_lock_on);
    }

    #[test]
    fn keys_missed_by_a_dead_hook_leave_no_stale_case_or_word() {
        let mut st = AppState::new(Config::default());
        st.engine.process_key('t');
        st.engine.set_temporary_english(true);
        st.alt_tap = AltTap::Alone;
        test_keys::set_caps_lock(true);
        assert!(st.forget_unseen_keys(false));
        assert!(!st.caps_lock_on);
        assert_eq!(st.engine.current_word(), "");
        assert_eq!(st.alt_tap, AltTap::Up);
        assert!(!st.forget_unseen_keys(true));
        assert!(st.caps_lock_on);
        test_keys::set_caps_lock(false);
    }

    #[test]
    fn a_reloaded_config_never_replaces_a_newer_change() {
        let mut st = AppState::new(Config::default());
        let seen = st.engine.config().clone();
        let next = Config { beep_on_switch: !seen.beep_on_switch, ..seen.clone() };
        st.set_user_vietnamese(!seen.vietnamese_enabled);
        assert!(!st.swap_config(&seen, &next));
        assert_eq!(st.engine.config().beep_on_switch, seen.beep_on_switch);

        let seen = st.engine.config().clone();
        assert!(st.swap_config(&seen, &next));
        assert_eq!(*st.engine.config(), next);
    }

    #[test]
    fn a_reloaded_config_drops_the_word_only_when_typing_changes() {
        let mut st = AppState::new(Config::default());
        let seen = st.engine.config().clone();
        st.engine.process_key('t');
        let louder = Config { beep_on_switch: !seen.beep_on_switch, ..seen.clone() };
        assert!(st.swap_config(&seen, &louder));
        assert_eq!(st.engine.current_word(), "t");
        let vni = Config { input_method: mskey_core::InputMethod::Vni, ..louder.clone() };
        assert!(st.swap_config(&louder, &vni));
        assert_eq!(st.engine.current_word(), "");
    }

    #[test]
    fn cancelling_hold_english_reports_whether_it_was_active() {
        let mut st = AppState::new(Config::default());
        assert!(!st.cancel_hold_english());
        st.engine.set_temporary_english(true);
        st.hold_key_swallowed = true;
        assert!(st.cancel_hold_english());
        assert!(!st.engine.is_temporary_english());
        assert!(!st.hold_key_swallowed);
    }

    #[test]
    fn keys_sent_to_another_computer_are_not_composed_here() {
        let mut st = AppState::new(Config::default());
        st.engine.process_key('a');
        assert!(st.update_keyboard_relayed(true));
        assert_eq!(st.engine.current_word(), "");
        st.update_foreground(10, "chrome.exe".into(), "Chrome_WidgetWin_1".into(), true);
        assert!(st.keyboard_relayed);
        assert!(!st.update_keyboard_relayed(true));
        assert!(st.update_keyboard_relayed(false));
        assert!(!st.keyboard_relayed);
    }

    #[test]
    fn switching_windows_never_changes_the_vietnamese_mode() {
        let mut st = AppState::new(Config::default());
        st.set_user_vietnamese(false);
        st.update_foreground(10, "chrome.exe".into(), "Chrome_WidgetWin_1".into(), true);
        assert!(!st.effective_vietnamese());
        st.update_foreground(11, "explorer.exe".into(), "CabinetWClass".into(), true);
        assert!(!st.effective_vietnamese());
        st.set_user_vietnamese(true);
        st.update_foreground(12, "code.exe".into(), "Chrome_WidgetWin_1".into(), true);
        assert!(st.effective_vietnamese());
        st.update_foreground(13, "explorer.exe".into(), "Shell_TrayWnd".into(), true);
        assert!(st.effective_vietnamese());
        assert_eq!(st.fg_process, "code.exe");
    }
}
