use std::cell::{Cell, RefCell};
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};

use mskey_core::{Config, Engine, EngineAction};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, CreateSolidBrush, DeleteDC, DeleteObject, FillRect, GetDC, HBITMAP,
    ReleaseDC, SelectObject,
};
use windows_sys::Win32::UI::Controls::{EM_GETSEL, EM_REPLACESEL, EM_SETSEL, EM_UNDO};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR,
    VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::Shell::DefSubclassProc;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateCaret, DLGC_WANTTAB, GA_ROOT, GetAncestor, GetCaretPos, GetNextDlgTabItem, GetParent, SendMessageW,
    SetCaretPos, ShowCaret, WM_CHAR, WM_CLEAR, WM_CUT, WM_GETDLGCODE, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_PASTE, WM_UNDO,
};

use super::with_view;
use crate::dialog_helpers::read_window_text;
use crate::platform::to_wide;
use crate::platform_extra::{local_utc_offset_secs, read_clipboard_text};

static ACTIVE: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
    static CARET: Cell<HBITMAP> = const { Cell::new(ptr::null_mut()) };
    static CARET_INK: Cell<Option<u32>> = const { Cell::new(None) };
}

pub fn is_active(foreground: usize) -> bool {
    foreground != 0 && ACTIVE.load(Ordering::Relaxed) == foreground
}

fn window_of(host: HWND) -> usize {
    unsafe { GetAncestor(host, GA_ROOT) as usize }
}

pub fn focus_changed(host: HWND, focused: bool) {
    let window = window_of(host);
    if focused {
        ACTIVE.store(window, Ordering::Relaxed);
        return;
    }
    let _ = ACTIVE.compare_exchange(window, 0, Ordering::Relaxed, Ordering::Relaxed);
    with_engine(Engine::reset_all);
}

pub fn forget(host: HWND) {
    focus_changed(host, false);
    ENGINE.with(|slot| slot.borrow_mut().take());
    let caret = CARET.replace(ptr::null_mut());
    if !caret.is_null() {
        unsafe { DeleteObject(caret) };
    }
}

pub fn set_config(cfg: &Config) {
    ENGINE.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut()
            && slot.as_ref().is_none_or(|engine| engine.config() != cfg)
        {
            *slot = Some(preview_engine(cfg.clone()));
        }
    });
}

fn preview_engine(cfg: Config) -> Engine {
    let mut engine = Engine::new(cfg);
    engine.set_clock_offset_secs(local_utc_offset_secs());
    engine
}

fn with_engine<T>(f: impl FnOnce(&mut Engine) -> T) -> Option<T> {
    ENGINE.with(|slot| slot.try_borrow_mut().ok()?.as_mut().map(f))
}

fn preview_action(engine: &mut Engine, key: usize, clipboard: impl FnOnce() -> Option<String>) -> EngineAction {
    let typed = u32::try_from(key).ok().and_then(char::from_u32);
    let ends_word = typed.is_some_and(|ch| !ch.is_alphanumeric() && !matches!(ch, '\u{8}' | '\u{1b}'));
    let uses_clipboard =
        ends_word && engine.config().macros.iter().any(|m| m.enabled && m.expansion.contains("{clipboard}"));
    if uses_clipboard {
        engine.set_clipboard_text(clipboard());
    }
    let action = match typed {
        Some('\u{8}') => engine.process_backspace(),
        Some('\t') => engine.process_delimiter('\t'),
        Some('\r') => engine.process_delimiter('\n'),
        Some('\u{1b}') => engine.process_escape(),
        Some(ch) if !ch.is_control() => engine.process_key(ch),
        _ => {
            engine.reset_all();
            EngineAction::PassThrough
        }
    };
    if uses_clipboard {
        engine.set_clipboard_text(None);
    }
    action
}

fn units_before_caret_moves(text: &str, steps: usize) -> usize {
    let mut left = steps;
    let mut units = 0;
    let mut chars = text.chars().rev().peekable();
    while left > 0
        && let Some(ch) = chars.next()
    {
        units += ch.len_utf16();
        if ch == '\n' && chars.next_if_eq(&'\r').is_some() {
            units += 1;
        }
        if !('\u{0300}'..='\u{036F}').contains(&ch) {
            left -= 1;
        }
    }
    units
}

fn leave(hwnd: HWND, backwards: bool) {
    unsafe {
        let next = GetNextDlgTabItem(GetParent(hwnd), hwnd, i32::from(backwards));
        if !next.is_null() {
            SetFocus(next);
        }
    }
}

fn apply_key(hwnd: HWND, key: usize) -> bool {
    let mut start = 0u32;
    let mut end = 0u32;
    unsafe { SendMessageW(hwnd, EM_GETSEL, &mut start as *mut u32 as WPARAM, &mut end as *mut u32 as LPARAM) };
    if unsafe { GetKeyState(VK_CONTROL as i32) } < 0 || start != end {
        with_engine(Engine::reset_all);
        return false;
    }
    let action = with_engine(|engine| {
        let action = preview_action(engine, key, read_clipboard_text);
        (action, engine.take_pending_cursor_left())
    });
    let Some((EngineAction::Replace { backspaces, text }, cursor_left)) = action else { return false };
    let current = read_window_text(hwnd);
    let before: Vec<u16> = current.encode_utf16().take(start as usize).collect();
    let mut from = before.len();
    for _ in 0..backspaces {
        if from == 0 {
            break;
        }
        from -= 1;
        if from > 0 && (0xDC00..=0xDFFF).contains(&before[from]) && (0xD800..=0xDBFF).contains(&before[from - 1]) {
            from -= 1;
        }
    }
    let shown: String = text.replace("\r\n", "\n").replace('\n', " ");
    let caret = from + shown.encode_utf16().count() - units_before_caret_moves(&shown, cursor_left);
    let text = to_wide(&shown);
    unsafe {
        SendMessageW(hwnd, EM_SETSEL, from, end as LPARAM);
        SendMessageW(hwnd, EM_REPLACESEL, 1, text.as_ptr() as LPARAM);
        SendMessageW(hwnd, EM_SETSEL, caret, caret as LPARAM);
    }
    true
}

pub fn escape(hwnd: HWND) -> bool {
    apply_key(hwnd, VK_ESCAPE as usize)
}

pub fn filter(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if msg == WM_GETDLGCODE {
        return Some(unsafe { DefSubclassProc(hwnd, msg, wp, lp) } | DLGC_WANTTAB as LRESULT);
    }
    let tab = wp == VK_TAB as usize && unsafe { GetKeyState(VK_CONTROL as i32) } >= 0;
    if msg == WM_KEYDOWN && tab {
        return Some(0);
    }
    if msg == WM_CHAR && tab {
        let backwards = unsafe { GetKeyState(VK_SHIFT as i32) } < 0;
        if backwards || !apply_key(hwnd, wp) {
            leave(hwnd, backwards);
        }
        return Some(0);
    }
    if msg == WM_CHAR {
        return apply_key(hwnd, wp).then_some(0);
    }
    let moves = msg == WM_KEYDOWN
        && matches!(wp as u16, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT | VK_DELETE);
    if moves || matches!(msg, WM_LBUTTONDOWN | WM_KILLFOCUS | WM_PASTE | WM_CUT | WM_CLEAR | WM_UNDO | EM_UNDO) {
        with_engine(Engine::reset_all);
    }
    None
}

#[cfg(test)]
pub fn caret_ink() -> Option<u32> {
    CARET_INK.get()
}

pub fn show_accent_caret(hwnd: HWND) {
    let Some((ink, width, height)) = with_view(|view| {
        (view.pal.mode_accent(view.vietnamese) ^ view.pal.input_bg, view.s(2).max(1), view.lines.big)
    }) else {
        return;
    };
    let mut at = POINT { x: 0, y: 0 };
    unsafe {
        GetCaretPos(&mut at);
        let screen = GetDC(hwnd);
        let memory = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let previous = SelectObject(memory, bitmap);
        let brush = CreateSolidBrush(ink);
        FillRect(memory, &RECT { left: 0, top: 0, right: width, bottom: height }, brush);
        DeleteObject(brush);
        SelectObject(memory, previous);
        DeleteDC(memory);
        ReleaseDC(hwnd, screen);
        CARET_INK.set(Some(ink));
        if CreateCaret(hwnd, bitmap, width, height) != 0 {
            SetCaretPos(at.x, at.y);
            ShowCaret(hwnd);
        }
        let old = CARET.replace(bitmap);
        if !old.is_null() {
            DeleteObject(old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mskey_core::MacroEntry;

    fn engine_with_macro(expansion: &str, tab_only: bool) -> Engine {
        preview_engine(Config {
            macro_trigger_tab_only: tab_only,
            macros: vec![MacroEntry { shortcut: "zz".into(), expansion: expansion.into(), enabled: true }],
            ..Config::default()
        })
    }

    fn type_then(engine: &mut Engine, end: char) -> EngineAction {
        for ch in "zz".chars() {
            preview_action(engine, ch as usize, || panic!("letters never read the clipboard"));
        }
        preview_action(engine, end as usize, || Some("đã chép".into()))
    }

    #[test]
    fn the_preview_expands_the_clipboard_like_real_typing() {
        let action = type_then(&mut engine_with_macro("[{clipboard}]", false), ' ');
        assert_eq!(action, EngineAction::Replace { backspaces: 2, text: "[đã chép] ".into() });
    }

    #[test]
    fn the_preview_runs_macros_that_wait_for_tab() {
        let mut engine = engine_with_macro("Hà Nội", true);
        assert_eq!(type_then(&mut engine, ' '), EngineAction::PassThrough);
        let action = type_then(&mut engine, '\t');
        assert_eq!(action, EngineAction::Replace { backspaces: 2, text: "Hà Nội".into() });
    }

    #[test]
    fn the_preview_caret_lands_where_the_macro_asks() {
        assert_eq!(units_before_caret_moves("<b></b> ", 5), 5);
        assert_eq!(units_before_caret_moves("a\r\nb", 1), 1);
        assert_eq!(units_before_caret_moves("a\r\nb", 2), 3);
        assert_eq!(units_before_caret_moves("e\u{0301}", 1), 2);
        assert_eq!(units_before_caret_moves("😀", 1), 2);
        assert_eq!(units_before_caret_moves("ab", 9), 2);
        assert_eq!(units_before_caret_moves("ab", 0), 0);
    }
}
