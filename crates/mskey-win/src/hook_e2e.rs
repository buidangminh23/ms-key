use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mskey_core::{Config, Engine, EngineAction, Mechanism};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::Controls::{EM_REPLACESEL, EM_SETSEL};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW,
    SendInput, SetFocus, VK_BACK, VK_LSHIFT, VK_SPACE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, CreateWindowExW, DestroyWindow, DispatchMessageW, GetCursorInfo,
    GetForegroundWindow, GetMessageW,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, MSG, PM_REMOVE, PeekMessageW,
    PostThreadMessageW, SendMessageW, SetForegroundWindow, SetWindowTextW, TranslateMessage,
    WM_NULL, WM_QUIT, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::hook::{e2e_gate, install_hooks};
use crate::state::{init_state, with_state};

const TAG: usize = 0x4D54_E2E0;

static SENDING: AtomicBool = AtomicBool::new(false);

fn send_tagged(vk: u16, up: bool) {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 },
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: TAG,
            },
        },
    };
    unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) };
}

fn spin(gap: Duration) {
    let start = Instant::now();
    while start.elapsed() < gap {
        std::hint::spin_loop();
    }
}

fn key_for(ch: char) -> (u16, bool) {
    match ch {
        ' ' => (VK_SPACE, false),
        '\x08' => (VK_BACK, false),
        ',' => (0xBC, false),
        '.' => (0xBE, false),
        c if c.is_ascii_uppercase() => (c as u16, true),
        c => (c.to_ascii_uppercase() as u16, false),
    }
}

fn pointer_is_on_this_desktop() -> bool {
    let mut cursor: CURSORINFO = unsafe { std::mem::zeroed() };
    cursor.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
    let read = unsafe { GetCursorInfo(&mut cursor) };
    read != 0 && cursor.flags & CURSOR_SHOWING != 0
}

fn keyboard_stays_on_this_desktop(target: usize) -> bool {
    let foreground = unsafe { GetForegroundWindow() };
    foreground as usize == target && !crate::keyboard_relay::live_relay_active()
}

fn type_keys(keys: &str, gap: Duration, rollover: bool, target: usize) -> bool {
    let mut held: Option<u16> = None;
    for ch in keys.chars() {
        if !keyboard_stays_on_this_desktop(target) {
            if let Some(prev) = held {
                send_tagged(prev, true);
            }
            return false;
        }
        let (vk, shift) = key_for(ch);
        if shift {
            send_tagged(VK_LSHIFT, false);
        }
        send_tagged(vk, false);
        if let Some(prev) = held.take() {
            send_tagged(prev, true);
        }
        if rollover && !shift {
            held = Some(vk);
        } else {
            spin(gap / 2);
            send_tagged(vk, true);
        }
        if shift {
            send_tagged(VK_LSHIFT, true);
        }
        spin(gap);
    }
    if let Some(prev) = held {
        send_tagged(prev, true);
    }
    true
}

fn expected(cfg: &Config, keys: &str) -> String {
    let mut engine = Engine::new(cfg.clone());
    let mut screen = String::new();
    for ch in keys.chars() {
        let action = if ch == '\x08' {
            engine.process_backspace()
        } else {
            engine.process_key(ch)
        };
        match action {
            EngineAction::PassThrough if ch == '\x08' => {
                screen.pop();
            }
            EngineAction::PassThrough => screen.push(ch),
            EngineAction::Replace { backspaces, text } => {
                for _ in 0..backspaces {
                    screen.pop();
                }
                screen.push_str(&text);
            }
        }
    }
    screen
}

fn pump(limit: Duration) {
    let start = Instant::now();
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while start.elapsed() < limit || SENDING.load(Ordering::Acquire) {
        while unsafe { PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn edit_text(hwnd: HWND) -> String {
    unsafe { SendMessageW(hwnd, WM_NULL, 0, 0) };
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    let mut buf = vec![0u16; len as usize + 1];
    let read = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 1) };
    String::from_utf16_lossy(&buf[..read as usize])
}

#[test]
#[ignore = "takes keyboard focus on the interactive desktop for a few seconds"]
fn fast_typing_reaches_a_real_edit_through_the_installed_hook() {
    let cfg = Config {
        mechanism: Mechanism::CompatibleHook,
        ..Config::default()
    };
    init_state(cfg.clone());
    let previous_fg = unsafe { GetForegroundWindow() };

    let (tx, rx) = mpsc::channel::<(usize, u32)>();
    let app = std::thread::spawn(move || {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST,
                windows_sys::w!("EDIT"),
                ptr::null(),
                WS_POPUP | WS_VISIBLE,
                60,
                60,
                900,
                48,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        };
        let tid = unsafe { GetCurrentThreadId() };
        let fg = unsafe { GetForegroundWindow() };
        let fg_tid = unsafe { GetWindowThreadProcessId(fg, ptr::null_mut()) };
        unsafe {
            AttachThreadInput(tid, fg_tid, 1);
            SetForegroundWindow(hwnd);
            SetFocus(hwnd);
            AttachThreadInput(tid, fg_tid, 0);
        }
        tx.send((hwnd as usize, tid)).unwrap();
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        unsafe { DestroyWindow(hwnd) };
    });
    let (edit, app_tid) = rx.recv().unwrap();
    let edit = edit as HWND;
    pump(Duration::from_millis(150));
    let local_pointer = pointer_is_on_this_desktop();
    let focused = keyboard_stays_on_this_desktop(edit as usize);
    if !local_pointer || !focused {
        unsafe { PostThreadMessageW(app_tid, WM_QUIT, 0, 0) };
        app.join().unwrap();
        panic!("cannot start typing: local pointer={local_pointer}, edit focused={focused}");
    }

    let traced = std::env::var_os("MSKEY_E2E_TRACE").is_some();
    let _trace_guard = crate::trace_win::test_guard();
    mskey_core::trace::set_enabled(traced);
    e2e_gate::TAG.store(TAG, Ordering::Release);
    let hooks = install_hooks();

    let phrases = [
        "dd dd DD Dd ddd ddd\x08d ddang dduowcj ddeer",
        "khoong cos gif",
        "tooi ddang gox tieesng vieetj raast nhanh",
        "nguowif dduowcj truwowngf hoocj",
        "Vieetj Nam, DDaats nuwowcs.",
        "mootj hai ba boosn nawm sasu bary tasm chisn muwowif",
        "khoong\x08g dduowjc\x08c",
        "dessskf\x08\x08\x08kflow ",
        "deffine \x08 texxtk\x08 ejject ",
    ];
    let mut failures = Vec::new();
    let mut runs = 0;
    let mut lost_focus = false;
    for _ in 0..8 {
        runs += 1;
        with_state(|st| st.engine.reset_all());
        unsafe { SetWindowTextW(edit, windows_sys::w!("")) };
        pump(Duration::from_millis(25));
        let target = edit as usize;
        SENDING.store(true, Ordering::Release);
        let sender = std::thread::spawn(move || {
            let focused = type_keys("d", Duration::ZERO, false, target);
            std::thread::sleep(Duration::from_millis(60));
            let field = target as HWND;
            if !focused || edit_text(field) != "d" {
                SENDING.store(false, Ordering::Release);
                return false;
            }
            unsafe {
                SendMessageW(field, EM_REPLACESEL, 0, windows_sys::w!("omain") as isize);
                SendMessageW(field, EM_SETSEL, 1, 6);
            }
            let kept = type_keys("d", Duration::ZERO, false, target);
            SENDING.store(false, Ordering::Release);
            kept
        });
        pump(Duration::from_millis(10));
        if !sender.join().unwrap() {
            lost_focus = true;
            break;
        }
        pump(Duration::from_millis(80));
        let got = edit_text(edit);
        if got != "đ" {
            failures.push(format!("inline completion after d: doubled={}", got == "dđ"));
        }
    }
    'runs: for &rollover in &[false, true] {
        if lost_focus || std::env::var_os("MSKEY_E2E_COMPLETION_ONLY").is_some() {
            break;
        }
        for &gap_us in &[0u64, 300, 1500, 6000] {
            for keys in phrases {
                runs += 1;
                with_state(|st| st.engine.reset_all());
                let empty = [0u16];
                unsafe { SetWindowTextW(edit, empty.as_ptr()) };
                pump(Duration::from_millis(20));
                SENDING.store(true, Ordering::Release);
                let owned = keys.to_string();
                let target = edit as usize;
                let sender = std::thread::spawn(move || {
                    let kept_focus = type_keys(&owned, Duration::from_micros(gap_us), rollover, target);
                    SENDING.store(false, Ordering::Release);
                    kept_focus
                });
                pump(Duration::from_millis(10));
                let kept_focus = sender.join().unwrap();
                pump(Duration::from_millis(120));
                if !kept_focus {
                    lost_focus = true;
                    break 'runs;
                }
                let got = edit_text(edit);
                let want = expected(&cfg, keys);
                if got != want {
                    failures.push(format!(
                        "gap {gap_us}us rollover {rollover} keys {keys:?}: got {got:?} want {want:?}"
                    ));
                }
            }
        }
    }

    drop(hooks);
    e2e_gate::TAG.store(0, Ordering::Release);
    unsafe {
        if keyboard_stays_on_this_desktop(edit as usize) {
            SetForegroundWindow(previous_fg);
        }
        PostThreadMessageW(app_tid, WM_QUIT, 0, 0);
    }
    app.join().unwrap();
    let trace = mskey_core::trace::render(env!("CARGO_PKG_VERSION"), "windows", "e2e");
    mskey_core::trace::set_enabled(false);
    if let Some(trace) = &trace {
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/e2e-trace.txt");
        std::fs::write(&out, trace).unwrap();
        println!("trace written to {}", out.display());
    }
    println!(
        "runs {runs} forwarded {} injected {}",
        e2e_gate::FORWARDED.load(Ordering::Relaxed),
        e2e_gate::INJECTED.load(Ordering::Relaxed)
    );
    for f in &failures {
        println!("FAIL {f}");
    }
    assert!(!lost_focus, "the keyboard left the test edit after {runs} runs");
    assert!(failures.is_empty(), "{} of {runs} runs differ", failures.len());
    if let Some(trace) = trace {
        for kind in [" key   vk=", " eng   word=", " out   bs=", " send  n=", " echo  vk="] {
            assert!(trace.contains(kind), "the trace has no {kind:?} line");
        }
    }
}
