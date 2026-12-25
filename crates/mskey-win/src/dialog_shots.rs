use std::ptr;

use mskey_core::{Config, MacroEntry, ThemeMode};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{MapWindowPoints, SetViewportOrgEx};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, DispatchMessageW, GW_CHILD, GW_HWNDNEXT, GetClientRect, GetDlgItem, GetWindow, GetWindowRect,
    IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, SendMessageW, TranslateMessage,
};

use crate::canvas::Canvas;
use crate::dialog_helpers::tests::on_hidden_desktop;
use crate::dialog_helpers::{create_modal_window, register_tool_class, write_window_text};
use crate::settings::render::save;
use crate::theme::{ThemePalette, palette_for};

type Proc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

const WM_PRINT: u32 = 0x317;
const WM_PRINTCLIENT: u32 = 0x318;
const PRINT_OWN: LPARAM = 0x2 | 0x4 | 0x8;
const LB_SETCURSEL: u32 = 0x186;
const ID_MACRO_LIST: i32 = 6301;
const ID_CONVERT_INPUT: i32 = 6104;

struct Scene {
    name: &'static str,
    class: &'static str,
    proc: Proc,
    title: &'static str,
    size: (i32, i32),
    card: (i32, i32),
}

fn scenes() -> [Scene; 6] {
    [
        Scene {
            name: "macros",
            class: "MSKeyShotMacro",
            proc: crate::dialogs::macro_wnd_proc,
            title: "Bảng gõ tắt",
            size: crate::dialogs::MACRO_SIZE,
            card: (24, 24),
        },
        Scene {
            name: "profile",
            class: "MSKeyShotProfile",
            proc: crate::dialogs::profile_wnd_proc,
            title: "Lưu hồ sơ",
            size: crate::dialogs::PROFILE_SIZE,
            card: (24, 24),
        },
        Scene {
            name: "dictionary",
            class: "MSKeyShotDict",
            proc: crate::ui_extras::dict_wnd_proc,
            title: "Từ điển cá nhân",
            size: crate::ui_extras::DICT_SIZE,
            card: (24, 24),
        },
        Scene {
            name: "convert",
            class: "MSKeyShotConvert",
            proc: crate::dialog_convert::conv_wnd_proc,
            title: "Bảng chuyển mã",
            size: crate::dialog_convert::CONV_SIZE,
            card: (24, 24),
        },
        Scene {
            name: "capture",
            class: "MSKeyShotCapture",
            proc: crate::dialog_convert::cap_wnd_proc,
            title: "Bật/tắt tiếng Việt",
            size: crate::dialog_convert::CAPTURE_SIZE,
            card: (24, 24),
        },
        Scene {
            name: "custom-keys",
            class: "MSKeyShotCustom",
            proc: crate::dialog_custom::custom_wnd_proc,
            title: "Phím của kiểu tự đặt",
            size: crate::dialog_custom::CUSTOM_SIZE,
            card: (24, 24),
        },
    ]
}

fn fixture(theme: ThemeMode) -> Config {
    let entry = |shortcut: &str, expansion: &str, enabled: bool| MacroEntry {
        shortcut: shortcut.into(),
        expansion: expansion.into(),
        enabled,
    };
    Config {
        theme,
        macros: vec![
            entry("vn", "Việt Nam", true),
            entry("dc", "Số 1 đường Nguyễn Văn A, phường Bến Nghé, Quận 1, Thành phố Hồ Chí Minh", true),
            entry("kg", "Kính gửi anh/chị,\nEm xin gửi", false),
            entry("tb", "Trân trọng thông báo", true),
            entry("cc", "Cảm ơn anh/chị rất nhiều", true),
            entry("hn", "Hà Nội, ngày {date}", true),
            entry("sdt", "0900 000 000", true),
        ],
        user_dict_words: ["server", "deadline", "feedback", "online", "team", "review", "sprint"]
            .map(String::from)
            .to_vec(),
        ..Config::default()
    }
}

fn pump() {
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn capture(dialog: HWND) -> Canvas {
    pump();
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(dialog, &mut rc) };
    let canvas = Canvas::new(rc.right, rc.bottom).expect("a bitmap for the dialog");
    unsafe {
        SendMessageW(dialog, WM_PRINTCLIENT, canvas.dc() as WPARAM, PRINT_OWN);
        let mut child = GetWindow(dialog, GW_CHILD);
        while !child.is_null() {
            if IsWindowVisible(child) != 0 || IsWindowVisible(dialog) == 0 {
                let mut at = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetWindowRect(child, &mut at);
                MapWindowPoints(ptr::null_mut(), dialog, &mut at as *mut RECT as *mut POINT, 2);
                SetViewportOrgEx(canvas.dc(), at.left, at.top, ptr::null_mut());
                SendMessageW(child, WM_PRINT, canvas.dc() as WPARAM, PRINT_OWN);
            }
            child = GetWindow(child, GW_HWNDNEXT);
        }
        SetViewportOrgEx(canvas.dc(), 0, 0, ptr::null_mut());
    }
    canvas
}

fn to_rgb(color: u32) -> (u8, u8, u8) {
    (color as u8, (color >> 8) as u8, (color >> 16) as u8)
}

fn dress(scene: &Scene, dialog: HWND) {
    match scene.name {
        "macros" => unsafe {
            let list = GetDlgItem(dialog, ID_MACRO_LIST);
            assert!(!list.is_null());
            SendMessageW(list, LB_SETCURSEL, 1, 0);
            SetFocus(list);
        },
        "convert" => {
            let input = unsafe { GetDlgItem(dialog, ID_CONVERT_INPUT) };
            assert!(!input.is_null());
            let lines: Vec<String> = (1..=40).map(|at| format!("Dòng {at}: Tiếng Việt có dấu")).collect();
            write_window_text(input, &lines.join("\r\n"));
        }
        _ => {}
    }
}

fn check_scrollbar(shot: &mut Canvas, pal: ThemePalette) {
    if !pal.dark {
        return;
    }
    for y in 164..296 {
        for x in 440..464 {
            let (r, g, b) = shot.rgb_at(x, y);
            assert!(r < 0xF5 || g < 0xF5 || b < 0xF5, "a system scrollbar shows at {x},{y}");
        }
    }
}

#[test]
fn every_dialog_is_painted_as_a_page_with_cards_in_both_themes() {
    for (theme, tag) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
        on_hidden_desktop("MSKeyTestDialogShots", move || {
            let _state = crate::state::lock_test_state(fixture(theme));
            let pal = palette_for(theme);
            crate::dialog_convert::show_current_keys("Ctrl + Shift");
            crate::dialogs::suggest_profile_name("Soạn thảo");
            for scene in scenes() {
                register_tool_class(scene.class, scene.proc);
                let (width, height) = scene.size;
                let dialog = create_modal_window(ptr::null_mut(), scene.class, scene.title, width, height);
                assert!(!dialog.is_null(), "{}", scene.name);
                dress(&scene, dialog);
                let mut shot = capture(dialog);
                assert_eq!((shot.width(), shot.height()), scene.size, "{}", scene.name);
                assert_eq!(shot.rgb_at(3, 3), to_rgb(pal.window_bg), "{} page", scene.name);
                assert_eq!(shot.rgb_at(scene.size.0 - 4, scene.size.1 - 4), to_rgb(pal.window_bg), "{}", scene.name);
                assert_eq!(shot.rgb_at(scene.card.0, scene.card.1), to_rgb(pal.card_bg), "{} card", scene.name);
                if scene.name == "convert" {
                    check_scrollbar(&mut shot, pal);
                }
                save(&mut shot, &format!("dialog-{}-{tag}", scene.name));
                unsafe { DestroyWindow(dialog) };
                pump();
            }
        });
    }
}
