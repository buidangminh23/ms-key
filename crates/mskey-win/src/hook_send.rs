use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use mskey_core::{
    CaseTransform, Charset, Config, ConvertEncoding, EngineAction, Mechanism, convert_with_encoding,
    detect_convert_encoding,
};
use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VK_BACK,
    VK_CAPITAL, VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL,
    VK_RETURN, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_TAB,
};

use crate::platform::write_clipboard_text;
use crate::platform_extra::write_clipboard_for_paste_with_restore;

pub const MSKEY_EXTRA_INFO: usize = 0x4D53_4B59;
const SEQUENCE_MASK: usize = 0x000F_FFFF;
const ORDERED_INPUT_MARKER: usize = 0x4D60_0000;
pub const VK_MASK: u16 = 0xE8;
const DEFAULT_HOOK_TIMEOUT_MS: u32 = 300;
const MAX_HOOK_TIMEOUT_MS: u32 = 1000;
const HOOK_REPLY_MARGIN_MS: u32 = 50;
const PACING_BUDGET_MS: usize = 100;
const MAX_EVENT_AGE_MS: u32 = 5000;

static SHORTCUTS_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy)]
struct OutputProgress {
    issued: u64,
    accepted: u64,
    observed: u64,
    submitting: usize,
}

thread_local! {
    static OUTPUT: Cell<OutputProgress> = const { Cell::new(OutputProgress {
        issued: 0,
        accepted: 0,
        observed: 0,
        submitting: 0,
    }) };
}

thread_local! {
    static HOOK_ENTERED: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub struct HookCall(Option<Instant>);

impl HookCall {
    pub fn for_event(event_tick: u32, now_tick: u32, injected: bool) -> Self {
        let now = Instant::now();
        let waited = if injected { Duration::ZERO } else { time_waited(event_tick, now_tick) };
        Self::entered_at(now.checked_sub(waited).unwrap_or(now))
    }

    pub(super) fn entered_at(at: Instant) -> Self {
        Self(HOOK_ENTERED.replace(Some(at)))
    }
}

impl Drop for HookCall {
    fn drop(&mut self) {
        HOOK_ENTERED.set(self.0);
    }
}

fn time_waited(event_tick: u32, now_tick: u32) -> Duration {
    let age = now_tick.wrapping_sub(event_tick);
    if age < MAX_EVENT_AGE_MS { Duration::from_millis(age.into()) } else { Duration::ZERO }
}

fn configured_hook_timeout_ms() -> Option<u32> {
    let mut timeout: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows_sys::w!("Control Panel\\Desktop"),
            windows_sys::w!("LowLevelHooksTimeout"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut timeout).cast(),
            &mut size,
        )
    };
    (status == 0).then_some(timeout)
}

fn budget_for_timeout(configured_ms: Option<u32>) -> Duration {
    let timeout = configured_ms
        .filter(|&ms| ms != 0)
        .unwrap_or(DEFAULT_HOOK_TIMEOUT_MS)
        .min(MAX_HOOK_TIMEOUT_MS);
    Duration::from_millis(u64::from(timeout - HOOK_REPLY_MARGIN_MS.min(timeout / 4)))
}

pub(super) fn hook_budget() -> Duration {
    static BUDGET: OnceLock<Duration> = OnceLock::new();
    *BUDGET.get_or_init(|| budget_for_timeout(configured_hook_timeout_ms()))
}

fn hook_budget_allows(more: Duration) -> bool {
    HOOK_ENTERED.get().is_none_or(|at| at.elapsed() + more < hook_budget())
}

pub fn within_hook_budget() -> bool {
    hook_budget_allows(Duration::ZERO)
}

pub fn output_pending() -> bool {
    let progress = OUTPUT.get();
    progress.submitting != 0 || progress.observed < progress.accepted
}

pub fn own_keys_in_flight() -> bool {
    output_pending() || SHORTCUTS_IN_FLIGHT.load(Ordering::Acquire) != 0
}

pub fn is_own_output(marker: usize) -> bool {
    marker == MSKEY_EXTRA_INFO || marker & !SEQUENCE_MASK == ORDERED_INPUT_MARKER
}

pub fn acknowledge_output(marker: usize) {
    if marker & !SEQUENCE_MASK == ORDERED_INPUT_MARKER {
        let mut progress = OUTPUT.get();
        let distance = marker.wrapping_sub(progress.observed as usize) & SEQUENCE_MASK;
        let ticket = progress.observed + distance as u64;
        if ticket <= progress.issued {
            progress.observed = ticket;
            OUTPUT.set(progress);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Complete,
    Rejected,
    Partial,
}

impl Delivery {
    fn from_counts(complete: bool, inserted: usize) -> Self {
        match (complete, inserted) {
            (true, _) => Self::Complete,
            (false, 0) => Self::Rejected,
            (false, _) => Self::Partial,
        }
    }
}

pub struct ReplacePayload {
    pub backspaces: usize,
    pub text: String,
    pub trailing_vk: Option<u16>,
    pub browser_suggest_1: bool,
    pub browser_suggest_2: bool,
    pub use_clipboard: bool,
    pub standard_key_send: bool,
    pub scan_code_keys: bool,
    pub compatible_hook: bool,
    pub paste_via_shift_insert: bool,
    pub send_delay_ms: u32,
}

const MODIFIER_VKS: &[(u16, bool)] = &[
    (VK_LSHIFT, false),
    (VK_RSHIFT, false),
    (VK_LCONTROL, false),
    (VK_RCONTROL, true),
    (VK_LMENU, false),
    (VK_RMENU, true),
    (VK_LWIN, true),
    (VK_RWIN, true),
];

fn capture_held_modifiers() -> Vec<(u16, bool)> {
    MODIFIER_VKS
        .iter()
        .copied()
        .filter(|&(vk, _)| crate::state::key_is_down(vk))
        .collect()
}

fn opens_a_menu_when_tapped_alone(held: &[(u16, bool)]) -> bool {
    held.iter()
        .any(|&(vk, _)| matches!(vk, VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN))
}

fn push_release(inputs: &mut Vec<INPUT>, held: &[(u16, bool)], scan_mode: bool) {
    if opens_a_menu_when_tapped_alone(held) {
        push_vk_tap(inputs, VK_MASK, false, false);
    }
    for &(vk, extended) in held {
        push_vk(inputs, vk, false, extended, scan_mode);
    }
}

fn push_restore(inputs: &mut Vec<INPUT>, held: &[(u16, bool)], scan_mode: bool) {
    for &(vk, extended) in held {
        push_vk(inputs, vk, true, extended, scan_mode);
    }
    if opens_a_menu_when_tapped_alone(held) {
        push_vk_tap(inputs, VK_MASK, false, false);
    }
}

fn shift_must_be_lifted(
    p: &ReplacePayload,
    held: &[(u16, bool)],
    restore_before_trailing: bool,
    cursor_left: usize,
) -> bool {
    !p.compatible_hook
        || p.use_clipboard
        || p.standard_key_send
        || restore_before_trailing
        || cursor_left > 0
        || held.iter().any(|&(vk, _)| !matches!(vk, VK_LSHIFT | VK_RSHIFT))
}

fn pacing_ms(p: &ReplacePayload) -> u32 {
    if p.send_delay_ms > 2 { p.send_delay_ms.min(10) } else { 0 }
}

fn paced_chunk_len(chars: usize, pause_ms: u32) -> usize {
    (chars * pause_ms as usize).div_ceil(PACING_BUDGET_MS).max(1)
}

pub fn dispatch_payload(p: ReplacePayload, cursor_left: usize) -> Delivery {
    dispatch_payload_with(p, cursor_left, send_slice)
}

pub(super) fn dispatch_payload_with(
    p: ReplacePayload,
    cursor_left: usize,
    submit: impl FnMut(&[INPUT]) -> usize,
) -> Delivery {
    dispatch_payload_via(p, cursor_left, write_clipboard_for_paste_with_restore, submit)
}

fn dispatch_payload_via(
    p: ReplacePayload,
    cursor_left: usize,
    put_on_clipboard: impl FnOnce(&str) -> bool,
    mut submit: impl FnMut(&[INPUT]) -> usize,
) -> Delivery {
    let mut inserted = 0;
    let complete = write_payload(p, cursor_left, put_on_clipboard, |inputs| {
        if inserted == 0 && !within_hook_budget() {
            return false;
        }
        let count = send_ordered_with(inputs, &mut submit);
        inserted += count;
        count == inputs.len()
    });
    Delivery::from_counts(complete, inserted)
}

fn write_payload(
    p: ReplacePayload,
    cursor_left: usize,
    put_on_clipboard: impl FnOnce(&str) -> bool,
    mut send: impl FnMut(&mut [INPUT]) -> bool,
) -> bool {
    let scan_mode = p.scan_code_keys;
    let mut pause = pacing_ms(&p);
    let restore_before_trailing = matches!(p.trailing_vk, Some(VK_RETURN | VK_TAB));
    let mut held_mods = if p.backspaces > 0 || !p.text.is_empty() || cursor_left > 0 {
        capture_held_modifiers()
    } else {
        Vec::new()
    };
    if !shift_must_be_lifted(&p, &held_mods, restore_before_trailing, cursor_left) {
        held_mods.clear();
    }
    let mut pre = Vec::with_capacity(p.backspaces * 2 + held_mods.len() + 6);
    push_release(&mut pre, &held_mods, scan_mode);

    if p.backspaces > 0 {
        if p.browser_suggest_1 {
            push_unicode_char(&mut pre, '\u{200B}');
            push_vk_tap(&mut pre, VK_BACK, false, scan_mode);
        }
        if p.browser_suggest_2 {
            push_unicode_char(&mut pre, '\u{202F}');
            push_vk_tap(&mut pre, VK_BACK, false, scan_mode);
        }
        for _ in 0..p.backspaces {
            push_vk_tap(&mut pre, VK_BACK, false, scan_mode);
        }
    }

    let mut post = Vec::with_capacity(p.text.len() * 2 + held_mods.len() + 4);
    let mut did_clip_paste = false;
    if !p.text.is_empty() && p.use_clipboard {
        did_clip_paste = within_hook_budget() && put_on_clipboard(&p.text);
        if !within_hook_budget() {
            mskey_core::trace_event!("send", "clipboard stalled, key left to Windows");
            return false;
        }
    }
    if !hook_budget_allows(Duration::from_millis(PACING_BUDGET_MS as u64 + u64::from(pause))) {
        pause = 0;
    }
    if did_clip_paste {
        if !send(&mut pre) {
            return false;
        }
        pre.clear();
        sleep_precise_ms(effective_step_delay(&p).clamp(6, 12));
        push_paste_combo(&mut pre, p.paste_via_shift_insert, scan_mode);
        if !send(&mut pre) {
            return false;
        }
        pre.clear();
        if p.trailing_vk.is_some() || !held_mods.is_empty() {
            sleep_precise_ms(8);
        }
    }

    if !did_clip_paste && !p.text.is_empty() {
        if pause > 0 && p.backspaces > 0 {
            if !send(&mut pre) {
                return false;
            }
            pre.clear();
            sleep_precise_ms(pause);
        }
        if pause > 0 && p.standard_key_send {
            let chars: Vec<char> = p.text.chars().collect();
            for chunk in chars.chunks(paced_chunk_len(chars.len(), pause)) {
                for &ch in chunk {
                    push_unicode_char(&mut pre, ch);
                }
                if !send(&mut pre) {
                    return false;
                }
                pre.clear();
                sleep_precise_ms(pause);
            }
        } else {
            for unit in p.text.encode_utf16() {
                push_unicode_u16(&mut post, unit);
            }
        }
    }

    if restore_before_trailing {
        push_restore(&mut post, &held_mods, scan_mode);
    }
    if let Some(vk) = p.trailing_vk {
        push_vk_tap(&mut post, vk, false, scan_mode);
    }
    if cursor_left > 0 {
        if restore_before_trailing {
            push_release(&mut post, &held_mods, scan_mode);
        }
        for _ in 0..cursor_left {
            push_vk_tap(&mut post, VK_LEFT, true, scan_mode);
        }
        if restore_before_trailing {
            push_restore(&mut post, &held_mods, scan_mode);
        }
    }
    if !restore_before_trailing {
        push_restore(&mut post, &held_mods, scan_mode);
    }

    pre.extend_from_slice(&post);
    send(&mut pre)
}

fn sleep_precise_ms(ms: u32) {
    if ms == 0 {
        return;
    }
    unsafe {
        timeBeginPeriod(1);
    }
    std::thread::sleep(Duration::from_millis(ms as u64));
    unsafe {
        timeEndPeriod(1);
    }
}

pub fn forward_typing_key(vk: u16, literal: Option<char>) -> Delivery {
    forward_typing_key_with(vk, literal, send_slice)
}

pub(super) fn forward_typing_key_with(
    vk: u16,
    literal: Option<char>,
    submit: impl FnMut(&[INPUT]) -> usize,
) -> Delivery {
    if !within_hook_budget() {
        return Delivery::Rejected;
    }
    let mut inputs = Vec::with_capacity(2);
    if let Some(ch) = literal {
        push_unicode_char(&mut inputs, ch);
    } else {
        push_vk_tap(&mut inputs, vk, false, false);
    }
    let count = send_ordered_with(&mut inputs, submit);
    Delivery::from_counts(count == inputs.len(), count)
}

pub fn send_capslock_tap() {
    let mut inputs = Vec::with_capacity(2);
    push_vk_tap(&mut inputs, VK_CAPITAL, false, false);
    send_ordered_with(&mut inputs, send_slice);
}

pub fn send_mask_key() {
    let mut inputs = Vec::with_capacity(2);
    push_vk_tap(&mut inputs, VK_MASK, false, false);
    send_ordered_with(&mut inputs, send_slice);
}

pub fn send_ctrl_key(vk: u16) {
    let inputs = ctrl_key_inputs(vk, &capture_held_modifiers());
    SHORTCUTS_IN_FLIGHT.fetch_add(1, Ordering::AcqRel);
    send_slice(&inputs);
    SHORTCUTS_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
}

fn ctrl_key_inputs(vk: u16, held_mods: &[(u16, bool)]) -> Vec<INPUT> {
    let mut inputs = Vec::with_capacity(held_mods.len() * 2 + 8);
    push_release(&mut inputs, held_mods, false);
    push_vk(&mut inputs, VK_LCONTROL, true, false, false);
    push_vk_tap(&mut inputs, vk, false, false);
    push_vk(&mut inputs, VK_LCONTROL, false, false, false);
    push_restore(&mut inputs, held_mods, false);
    inputs
}

fn effective_step_delay(p: &ReplacePayload) -> u32 {
    if p.compatible_hook {
        p.send_delay_ms.clamp(1, 10)
    } else if p.send_delay_ms > 2 {
        p.send_delay_ms.min(10)
    } else {
        0
    }
}

fn push_paste_combo(paste: &mut Vec<INPUT>, shift_insert: bool, scan_mode: bool) {
    if shift_insert {
        push_vk(paste, VK_LSHIFT, true, false, scan_mode);
        push_vk_tap(paste, VK_INSERT, true, scan_mode);
        push_vk(paste, VK_LSHIFT, false, false, scan_mode);
    } else {
        push_vk(paste, VK_LCONTROL, true, false, scan_mode);
        push_vk_tap(paste, b'V' as u16, false, scan_mode);
        push_vk(paste, VK_LCONTROL, false, false, scan_mode);
    }
}

fn send_ordered_with(inputs: &mut [INPUT], mut submit: impl FnMut(&[INPUT]) -> usize) -> usize {
    let mut inserted = 0;
    while inserted < inputs.len() {
        let remaining = &mut inputs[inserted..];
        let mut progress = OUTPUT.get();
        let base = progress.issued;
        for event in remaining.iter_mut() {
            progress.issued += 1;
            event.Anonymous.ki.dwExtraInfo =
                ORDERED_INPUT_MARKER | (progress.issued as usize & SEQUENCE_MASK);
        }
        progress.submitting += 1;
        OUTPUT.set(progress);
        let count = submit(remaining);
        mskey_core::trace_event!(
            "send",
            "n={} ok={count} seq={:05X}",
            remaining.len(),
            (base as usize + 1) & SEQUENCE_MASK
        );
        let mut progress = OUTPUT.get();
        progress.submitting -= 1;
        if progress.issued == base + remaining.len() as u64 {
            progress.issued = base + count as u64;
        }
        if count != 0 {
            progress.accepted = progress.accepted.max(base + count as u64);
        }
        OUTPUT.set(progress);
        if count == 0 {
            break;
        }
        inserted += count;
    }
    inserted
}

fn send_slice(inputs: &[INPUT]) -> usize {
    if inputs.is_empty() {
        return 0;
    }
    #[cfg(test)]
    if crate::state::test_keys::simulated() {
        return test_output::record(inputs);
    }
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        ) as usize
    }
}

#[cfg(test)]
pub mod test_output {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        static SENT: RefCell<Vec<KEYBDINPUT>> = const { RefCell::new(Vec::new()) };
    }

    pub fn record(inputs: &[INPUT]) -> usize {
        SENT.with_borrow_mut(|sent| {
            sent.extend(inputs.iter().map(|event| unsafe { event.Anonymous.ki }));
        });
        inputs.len()
    }

    pub fn take() -> Vec<KEYBDINPUT> {
        SENT.take()
    }

    pub fn acknowledge_all() {
        let progress = OUTPUT.get();
        OUTPUT.set(OutputProgress { observed: progress.accepted, ..progress });
    }
}

fn push_vk(inputs: &mut Vec<INPUT>, vk: u16, down: bool, extended: bool, scan_mode: bool) {
    let mut flags = if down { 0 } else { KEYEVENTF_KEYUP };
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 };
    let layout_dependent = (0x30..=0x5A).contains(&vk);
    if scan_mode && scan != 0 && !layout_dependent {
        flags |= KEYEVENTF_SCANCODE;
    }
    inputs.push(INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: MSKEY_EXTRA_INFO,
            },
        },
    });
}

fn push_vk_tap(inputs: &mut Vec<INPUT>, vk: u16, extended: bool, scan_mode: bool) {
    push_vk(inputs, vk, true, extended, scan_mode);
    push_vk(inputs, vk, false, extended, scan_mode);
}

fn push_unicode_char(inputs: &mut Vec<INPUT>, ch: char) {
    let mut buf = [0u16; 2];
    for &u in ch.encode_utf16(&mut buf).iter() {
        push_unicode_u16(inputs, u);
    }
}

fn push_unicode_u16(inputs: &mut Vec<INPUT>, unit: u16) {
    for flags in [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP] {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: unit,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: MSKEY_EXTRA_INFO,
                },
            },
        });
    }
}

pub fn is_browser_process(process_name: &str) -> bool {
    matches!(
        process_name.to_ascii_lowercase().as_str(),
        "chrome.exe"
            | "msedge.exe"
            | "brave.exe"
            | "opera.exe"
            | "vivaldi.exe"
            | "coccoc.exe"
            | "browser.exe"
            | "arc.exe"
            | "firefox.exe"
            | "waterfox.exe"
            | "floorp.exe"
            | "zen.exe"
    )
}

pub fn is_terminal_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "CASCADIA_HOSTING_WINDOW_CLASS" | "ConsoleWindowClass" | "mintty"
    ) || class_name.contains("Alacritty")
        || class_name.contains("wezterm")
}

pub fn build_replace_payload(
    act: EngineAction,
    trailing_vk: Option<u16>,
    cfg: &Config,
    fg_class: &str,
    fg_process: &str,
) -> Option<ReplacePayload> {
    match act {
        EngineAction::PassThrough => None,
        EngineAction::Replace { backspaces, mut text } => {
            let mut send_trailing_vk = None;
            if let Some(vk) = trailing_vk {
                let delim_char = match vk {
                    0x0D => '\n',
                    0x09 => '\t',
                    _ => ' ',
                };
                if text.ends_with(delim_char) {
                    text.pop();
                    send_trailing_vk = Some(vk);
                }
            }
            let browser_omnibox = is_browser_process(fg_process) && crate::uia::is_browser_omnibox();
            let terminal = is_terminal_class(fg_class);
            Some(ReplacePayload {
                backspaces,
                text,
                trailing_vk: send_trailing_vk,
                browser_suggest_1: browser_omnibox && cfg.fix_browser_suggest_1,
                browser_suggest_2: browser_omnibox && cfg.fix_browser_suggest_2,
                use_clipboard: cfg.use_clipboard_send,
                standard_key_send: cfg.standard_key_send || terminal,
                scan_code_keys: cfg.standard_key_send,
                compatible_hook: cfg.mechanism == Mechanism::CompatibleHook || terminal,
                paste_via_shift_insert: cfg.paste_via_shift_insert || terminal,
                send_delay_ms: cfg.send_delay_ms as u32,
            })
        }
    }
}

pub fn convert_clipboard_now(target: Charset) {
    if let Some(src) = crate::platform::read_clipboard_text() {
        let from = detect_convert_encoding(&src);
        let target_enc = ConvertEncoding::from(target);
        let to = if from == target_enc {
            ConvertEncoding::Unicode
        } else {
            target_enc
        };
        let converted = convert_with_encoding(&src, from, to, CaseTransform::None);
        write_clipboard_text(&converted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_records_every_submit_with_its_accepted_count() {
        let _guard = crate::trace_win::test_guard();
        mskey_core::trace::set_enabled(true);
        let payload = ReplacePayload {
            backspaces: 7,
            text: "xyz".to_string(),
            trailing_vk: None,
            browser_suggest_1: false,
            browser_suggest_2: false,
            use_clipboard: false,
            standard_key_send: false,
            scan_code_keys: false,
            compatible_hook: false,
            paste_via_shift_insert: false,
            send_delay_ms: 0,
        };
        let mut calls = 0;
        let result = dispatch_payload_with(payload, 0, |events| {
            calls += 1;
            if calls == 1 { 13 } else { events.len() }
        });
        let text = mskey_core::trace::render("v", "windows", "now").unwrap();
        mskey_core::trace::set_enabled(false);
        assert_eq!(result, Delivery::Complete);
        assert!(text.lines().any(|line| line.contains(" send  n=20 ok=13 seq=")), "{text}");
        assert!(text.lines().any(|line| line.contains(" send  n=7 ok=7 seq=")), "{text}");
        let progress = OUTPUT.get();
        OUTPUT.set(OutputProgress { observed: progress.accepted, ..progress });
    }

    #[test]
    fn failed_delivery_tracks_only_the_accepted_prefix() {
        assert_eq!(
            forward_typing_key_with(0x42, Some('b'), |_| 0),
            Delivery::Rejected
        );
        assert!(!output_pending());

        let mut lengths = Vec::new();
        let mut first = 0;
        let result = forward_typing_key_with(0x42, Some('b'), |events| {
            lengths.push(events.len());
            if events.len() == 2 {
                first = unsafe { events[0].Anonymous.ki.dwExtraInfo };
            }
            usize::from(events.len() == 2)
        });
        assert_eq!(lengths, [2, 1]);
        assert_eq!(result, Delivery::Partial);
        assert!(output_pending());
        acknowledge_output(first);
        assert!(!output_pending());

        let result = forward_typing_key_with(0x42, Some('b'), |events| {
            assert!(output_pending());
            if events.len() == 1 {
                acknowledge_output(unsafe { events[0].Anonymous.ki.dwExtraInfo });
            }
            1
        });
        assert_eq!(result, Delivery::Complete);
        assert!(!output_pending());
    }

    #[test]
    fn later_acknowledgement_covers_missed_callbacks_across_sequence_wrap() {
        let start = SEQUENCE_MASK as u64 - 1;
        OUTPUT.set(OutputProgress {
            issued: start,
            accepted: start,
            observed: start,
            submitting: 0,
        });
        let mut markers = Vec::new();
        for vk in [VK_BACK, 0x42] {
            let delivery = forward_typing_key_with(vk, None, |events| {
                markers.extend(
                    events.iter().map(|event| unsafe { event.Anonymous.ki.dwExtraInfo }),
                );
                events.len()
            });
            assert_eq!(delivery, Delivery::Complete);
        }
        acknowledge_output(MSKEY_EXTRA_INFO);
        assert!(output_pending());
        acknowledge_output(markers[2]);
        assert!(output_pending());
        acknowledge_output(markers[0]);
        assert!(output_pending());
        acknowledge_output(markers[3]);
        assert!(!output_pending());
    }

    #[test]
    fn browser_process_excludes_electron_ides_and_terminals() {
        assert!(is_browser_process("chrome.exe"));
        assert!(is_browser_process("msedge.exe"));
        assert!(is_browser_process("firefox.exe"));
        assert!(!is_browser_process("Antigravity.exe"));
        assert!(!is_browser_process("Code.exe"));
        assert!(!is_browser_process("Claude.exe"));
        assert!(!is_browser_process("WindowsTerminal.exe"));
    }

    #[test]
    fn non_browser_chrome_widget_never_triggers_suggest_zero_width_space() {
        let cfg = Config::default();
        let payload = build_replace_payload(
            EngineAction::Replace {
                backspaces: 2,
                text: "ào".to_string(),
            },
            None,
            &cfg,
            "Chrome_WidgetWin_1",
            "Antigravity.exe",
        )
        .expect("payload");
        assert!(!payload.browser_suggest_1);
        assert!(!payload.browser_suggest_2);
    }

    #[test]
    fn effective_delay_keeps_keyboard_hook_atomic_by_default() {
        let cfg = Config::default();
        let kb = build_replace_payload(
            EngineAction::Replace {
                backspaces: 2,
                text: "ào".to_string(),
            },
            None,
            &cfg,
            "Notepad",
            "notepad.exe",
        )
        .expect("payload");
        assert_eq!(effective_step_delay(&kb), 0);

        let mut compat_cfg = cfg;
        compat_cfg.mechanism = Mechanism::CompatibleHook;
        let compat = build_replace_payload(
            EngineAction::Replace {
                backspaces: 2,
                text: "ào".to_string(),
            },
            None,
            &compat_cfg,
            "Notepad",
            "notepad.exe",
        )
        .expect("payload");
        assert_eq!(effective_step_delay(&compat), 2);
    }

    const NO_KEYS: [u16; 0] = [];

    fn payload_for(cfg: &Config, text: &str) -> ReplacePayload {
        build_replace_payload(
            EngineAction::Replace { backspaces: 2, text: text.to_string() },
            None,
            cfg,
            "Notepad",
            "notepad.exe",
        )
        .expect("payload")
    }

    fn compatible() -> Config {
        Config { mechanism: Mechanism::CompatibleHook, ..Config::default() }
    }

    fn sent_batches(p: ReplacePayload, cursor_left: usize, held: &[u16]) -> Vec<Vec<KEYBDINPUT>> {
        crate::state::test_keys::hold(held);
        let mut batches = Vec::new();
        let delivery = dispatch_payload_with(p, cursor_left, |events| {
            batches.push(events.iter().map(|event| unsafe { event.Anonymous.ki }).collect());
            events.len()
        });
        crate::state::test_keys::hold(&[]);
        assert_eq!(delivery, Delivery::Complete);
        batches
    }

    fn held_during(events: &[KEYBDINPUT], held: &[u16], is_target: impl Fn(&KEYBDINPUT) -> bool) -> Vec<u16> {
        let mut down: Vec<u16> = held.to_vec();
        let mut seen = Vec::new();
        for event in events {
            if is_target(event) {
                seen.extend(down.iter().copied());
            }
            if MODIFIER_VKS.iter().any(|&(vk, _)| vk == event.wVk) {
                down.retain(|&vk| vk != event.wVk);
                if event.dwFlags & KEYEVENTF_KEYUP == 0 {
                    down.push(event.wVk);
                }
            }
        }
        assert_eq!(down.len(), held.len());
        seen
    }

    fn is_edit(event: &KEYBDINPUT) -> bool {
        event.wVk == VK_BACK || event.dwFlags & KEYEVENTF_UNICODE != 0
    }

    #[test]
    fn ctrl_alt_and_win_are_never_down_while_text_is_replaced() {
        for held in [&[VK_LCONTROL, VK_LSHIFT][..], &[VK_LMENU], &[VK_RWIN, VK_LSHIFT]] {
            for delay in [0, 2, 5, 10] {
                for base in [Config::default(), compatible()] {
                    let cfg = Config { send_delay_ms: delay, ..base };
                    let events = sent_batches(payload_for(&cfg, "ào"), 0, held).concat();
                    assert_eq!(held_during(&events, held, is_edit), NO_KEYS, "{held:?} {delay}");
                }
            }
        }
    }

    #[test]
    fn lifted_alt_and_win_are_never_a_lone_tap() {
        for held in [VK_LMENU, VK_LWIN] {
            let events = sent_batches(payload_for(&Config::default(), "ào"), 0, &[held]).concat();
            let at = |up: bool| {
                events
                    .iter()
                    .position(|e| e.wVk == held && (e.dwFlags & KEYEVENTF_KEYUP != 0) == up)
                    .unwrap()
            };
            assert!(events[..at(true)].iter().any(|e| e.wVk == VK_MASK));
            assert!(events[at(false)..].iter().any(|e| e.wVk == VK_MASK));
            let shortcut = ctrl_key_inputs(b'C' as u16, &[(held, false)]);
            assert_eq!(unsafe { shortcut[0].Anonymous.ki.wVk }, VK_MASK);
        }
    }

    #[test]
    fn macro_cursor_moves_without_selecting_when_shift_is_held() {
        for base in [Config::default(), compatible()] {
            for trailing in [None, Some(VK_TAB)] {
                let mut payload = payload_for(&base, "call()");
                payload.trailing_vk = trailing;
                let events = sent_batches(payload, 2, &[VK_LSHIFT]).concat();
                let arrows = |e: &KEYBDINPUT| e.wVk == VK_LEFT;
                assert_eq!(events.iter().filter(|e| arrows(e)).count(), 4);
                assert_eq!(held_during(&events, &[VK_LSHIFT], arrows), NO_KEYS);
                if trailing.is_some() {
                    let tab = |e: &KEYBDINPUT| e.wVk == VK_TAB;
                    assert_eq!(held_during(&events, &[VK_LSHIFT], tab), [VK_LSHIFT; 2]);
                }
            }
        }
    }

    #[test]
    fn the_hook_budget_stays_below_the_timeout_windows_enforces() {
        for (configured, expected) in [
            (None, 250),
            (Some(0), 250),
            (Some(300), 250),
            (Some(1000), 950),
            (Some(5000), 950),
            (Some(100), 75),
            (Some(1), 1),
        ] {
            assert_eq!(budget_for_timeout(configured), Duration::from_millis(expected), "{configured:?}");
        }
    }

    #[test]
    fn a_nested_hook_call_does_not_extend_the_outer_budget() {
        assert!(within_hook_budget());
        let outer = HookCall::entered_at(Instant::now() - hook_budget());
        assert!(!within_hook_budget());
        {
            let _nested = HookCall::for_event(0, 0, false);
            assert!(within_hook_budget());
        }
        assert!(!within_hook_budget());
        drop(outer);
        assert!(within_hook_budget());
    }

    #[test]
    fn an_expired_hook_never_replays_a_key_or_a_replacement() {
        let _call = HookCall::entered_at(Instant::now() - hook_budget());
        let mut payload = payload_for(&compatible(), "đ");
        payload.backspaces = 1;
        let send = |_: &[INPUT]| panic!("Windows may already have forwarded both keys");
        assert_eq!(dispatch_payload_with(payload, 0, send), Delivery::Rejected);
        assert_eq!(forward_typing_key_with(0x44, Some('d'), send), Delivery::Rejected);
    }

    #[test]
    fn a_clipboard_that_outlasts_the_hook_sends_nothing() {
        let cfg = Config { use_clipboard_send: true, ..Config::default() };
        for put_ok in [true, false] {
            let _call = HookCall::for_event(0, 0, false);
            let delivery = dispatch_payload_via(
                payload_for(&cfg, "ào"),
                0,
                |_| {
                    HOOK_ENTERED.set(Some(Instant::now() - hook_budget()));
                    put_ok
                },
                |_| panic!("keys sent after Windows gave up on the hook"),
            );
            assert_eq!(delivery, Delivery::Rejected);
        }
    }

    #[test]
    fn time_already_spent_in_the_hook_counts_against_the_clipboard() {
        let cfg = Config { use_clipboard_send: true, ..Config::default() };
        let _call = HookCall::entered_at(Instant::now() - hook_budget());
        let delivery = dispatch_payload_via(
            payload_for(&cfg, "ào"),
            0,
            |_| panic!("clipboard touched after the budget ran out"),
            |_| panic!("keys sent after the budget ran out"),
        );
        assert_eq!(delivery, Delivery::Rejected);
    }

    #[test]
    fn a_clipboard_that_answers_in_time_is_pasted() {
        crate::state::test_keys::hold(&[]);
        let cfg = Config { use_clipboard_send: true, ..Config::default() };
        let mut keys = Vec::new();
        let delivery = dispatch_payload_via(
            payload_for(&cfg, "ào"),
            0,
            |text| text == "ào",
            |events| {
                keys.extend(events.iter().map(|event| unsafe { event.Anonymous.ki.wVk }));
                events.len()
            },
        );
        assert_eq!(delivery, Delivery::Complete);
        assert_eq!(keys.iter().filter(|&&vk| vk == VK_BACK).count(), 4);
        assert_eq!(keys.iter().filter(|&&vk| vk == u16::from(b'V')).count(), 2);
    }

    #[test]
    fn a_long_send_delay_separates_deleting_from_typing() {
        for delay in [0, 1, 2] {
            let cfg = Config { send_delay_ms: delay, ..Config::default() };
            assert_eq!(sent_batches(payload_for(&cfg, "ào"), 0, &[]).len(), 1);
        }
        let mut cfg = Config { send_delay_ms: 5, ..Config::default() };
        let batches = sent_batches(payload_for(&cfg, "ào"), 0, &[]);
        assert_eq!(batches.len(), 2);
        assert!(batches[0].iter().all(|e| e.wVk == VK_BACK));
        assert!(batches[1].iter().all(|e| e.dwFlags & KEYEVENTF_UNICODE != 0));

        cfg.standard_key_send = true;
        let batches = sent_batches(payload_for(&cfg, "ào"), 0, &[]);
        assert_eq!(batches.iter().map(Vec::len).collect::<Vec<_>>(), [4, 2, 2]);

        assert_eq!(paced_chunk_len(10, 10), 1);
        assert_eq!(paced_chunk_len(500, 10), 50);
    }

    #[test]
    fn a_send_delay_is_dropped_when_the_hook_has_no_time_left_for_it() {
        let cfg = Config { send_delay_ms: 10, standard_key_send: true, ..Config::default() };
        let spent = hook_budget().saturating_sub(Duration::from_millis(10));
        let call = HookCall::entered_at(Instant::now() - spent);
        assert_eq!(sent_batches(payload_for(&cfg, "ào"), 0, &[]).len(), 1);
        drop(call);
        assert_eq!(sent_batches(payload_for(&cfg, "ào"), 0, &[]).len(), 3);
    }

    #[test]
    fn time_a_key_waited_for_the_hook_counts_against_the_budget() {
        assert_eq!(time_waited(1000, 1200), Duration::from_millis(200));
        assert_eq!(time_waited(u32::MAX - 9, 90), Duration::from_millis(100));
        assert_eq!(time_waited(1000, 990), Duration::ZERO);
        assert_eq!(time_waited(0, MAX_EVENT_AGE_MS), Duration::ZERO);

        let budget = hook_budget().as_millis() as u32;
        assert!(budget < MAX_EVENT_AGE_MS);
        let waited = HookCall::for_event(0, budget, false);
        assert!(!within_hook_budget());
        drop(waited);
        let _injected = HookCall::for_event(0, budget, true);
        assert!(within_hook_budget());
    }

    #[test]
    fn standard_send_uses_scan_codes_except_for_layout_dependent_letters() {
        let cfg = Config { standard_key_send: true, ..Config::default() };
        let events = sent_batches(payload_for(&cfg, "ào"), 1, &[]).concat();
        for event in events.iter().filter(|e| matches!(e.wVk, VK_BACK | VK_LEFT)) {
            assert_ne!(event.dwFlags & KEYEVENTF_SCANCODE, 0);
            assert_ne!(event.wScan, 0);
        }
        let mut paste = Vec::new();
        push_paste_combo(&mut paste, false, true);
        assert_eq!(unsafe { paste[1].Anonymous.ki.dwFlags } & KEYEVENTF_SCANCODE, 0);
        let plain = sent_batches(payload_for(&Config::default(), "ào"), 1, &[]).concat();
        assert!(plain.iter().all(|e| e.dwFlags & KEYEVENTF_SCANCODE == 0));
    }

    #[test]
    fn second_suggestion_fix_replaces_the_suggestion_instead_of_accepting_it() {
        let mut payload = payload_for(&Config::default(), "ê");
        payload.browser_suggest_2 = true;
        let events = sent_batches(payload, 0, &[]).concat();
        assert_eq!(events[0].wScan, 0x202F);
        assert_eq!(events[2].wVk, VK_BACK);
        assert!(events.iter().all(|e| e.wVk == 0 || e.wVk == VK_BACK));
        assert_eq!(events.iter().filter(|e| e.wVk == VK_BACK).count(), 6);
    }

    #[test]
    fn compatible_hook_leaves_only_a_held_shift_alone() {
        let events = sent_batches(payload_for(&compatible(), "ÀO"), 0, &[VK_LSHIFT]).concat();
        assert!(events.iter().all(is_edit));
        let events = sent_batches(payload_for(&Config::default(), "ÀO"), 0, &[VK_LSHIFT]).concat();
        assert_eq!(held_during(&events, &[VK_LSHIFT], is_edit), NO_KEYS);
    }
}
