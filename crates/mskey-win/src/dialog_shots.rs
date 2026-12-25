use std::ptr;

use mskey_core::{Config, MacroEntry, ThemeMode};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{MapWindowPoints, SetViewportOrgEx};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, DispatchMessageW, GW_CHILD, GW_HWNDNEXT, GetClassNameW, GetClientRect, GetDlgItem, GetWindow,
    GetWindowRect, IDOK, IsWindow, IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
    SendMessageW, SetWindowPos, TranslateMessage, WM_COMMAND,
};

use crate::canvas::{Canvas, line_height, text_width};
use crate::dialog_helpers::tests::on_hidden_desktop;
use crate::dialog_helpers::{
    create_modal_window, force_dpi, is_main_button, read_window_text, register_tool_class, scale_px, write_window_text,
};
use crate::dialog_kit::{client_of, rect_in, surface_of};
use crate::state::with_state;
use crate::settings::render::save;
use crate::theme::{ThemePalette, create_ui_font, palette_for};

type Proc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

const WM_PRINT: u32 = 0x317;
const WM_PRINTCLIENT: u32 = 0x318;
const PRINT_OWN: LPARAM = 0x2 | 0x4 | 0x8;
const LB_SETCURSEL: u32 = 0x186;
const ID_MACRO_LIST: i32 = 6301;
const ID_MACRO_KEY: i32 = 6302;
const ID_MACRO_VALUE: i32 = 6303;
const ID_MACRO_SEARCH: i32 = 6310;
const ID_CONVERT_INPUT: i32 = 6104;
const ID_PROFILE_NAME: i32 = 6501;
const ID_FIRST_CUSTOM_KEY: i32 = 6510;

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

fn open(scene: &Scene, dpi: i32) -> HWND {
    register_tool_class(scene.class, scene.proc);
    force_dpi(Some(dpi));
    let dialog = create_modal_window(ptr::null_mut(), scene.class, scene.title, scene.size.0, scene.size.1);
    assert!(!dialog.is_null(), "{}", scene.name);
    let (outer, inner) = (rect_in(ptr::null_mut(), dialog), client_of(dialog));
    let width = outer.right - outer.left - inner.right + scale_px(scene.size.0, dpi);
    let height = outer.bottom - outer.top - inner.bottom + scale_px(scene.size.1, dpi);
    let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
    unsafe { SetWindowPos(dialog, ptr::null_mut(), 0, 0, width, height, flags) };
    dialog
}

fn close(dialog: HWND) {
    unsafe { DestroyWindow(dialog) };
    pump();
    force_dpi(None);
}

fn controls(dialog: HWND) -> Vec<(HWND, String)> {
    let mut found = Vec::new();
    let mut child = unsafe { GetWindow(dialog, GW_CHILD) };
    while !child.is_null() {
        let mut name = [0u16; 32];
        let length = unsafe { GetClassNameW(child, name.as_mut_ptr(), name.len() as i32) };
        found.push((child, String::from_utf16_lossy(&name[..length.max(0) as usize]).to_lowercase()));
        child = unsafe { GetWindow(child, GW_HWNDNEXT) };
    }
    found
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
    let themes = [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")];
    let runs = themes.into_iter().flat_map(|(theme, tag)| [(theme, tag, 96, ""), (theme, tag, 144, "-150")]);
    for (theme, tag, dpi, size) in runs {
        on_hidden_desktop("MSKeyTestDialogShots", move || {
            let _state = crate::state::lock_test_state(fixture(theme));
            let pal = palette_for(theme);
            crate::dialog_convert::show_current_keys("Ctrl + Shift");
            crate::dialogs::suggest_profile_name("Soạn thảo");
            for scene in scenes() {
                let dialog = open(&scene, dpi);
                let (width, height) = (scale_px(scene.size.0, dpi), scale_px(scene.size.1, dpi));
                dress(&scene, dialog);
                let mut shot = capture(dialog);
                assert_eq!((shot.width(), shot.height()), (width, height), "{}", scene.name);
                assert_eq!(shot.rgb_at(3, 3), to_rgb(pal.window_bg), "{} page", scene.name);
                assert_eq!(shot.rgb_at(width - 4, height - 4), to_rgb(pal.window_bg), "{}", scene.name);
                assert_eq!(shot.rgb_at(scale_px(scene.card.0, dpi), scale_px(scene.card.1, dpi)), to_rgb(pal.card_bg), "{} card", scene.name);
                if scene.name == "convert" && dpi == 96 {
                    check_scrollbar(&mut shot, pal);
                }
                save(&mut shot, &format!("dialog-{}-{tag}{size}", scene.name));
                close(dialog);
            }
        });
    }
}

#[test]
fn a_dialog_with_an_empty_or_short_list_is_painted() {
    on_hidden_desktop("MSKeyTestDialogShortList", || {
        let _state = crate::state::lock_test_state(Config::default());
        for rows in [0, 1, 4] {
            with_state(|st| {
                let full = fixture(ThemeMode::Light);
                let macros = full.macros.into_iter().take(rows).collect();
                let user_dict_words = full.user_dict_words.into_iter().take(rows).collect();
                st.engine.update_config(Config { macros, user_dict_words, theme: ThemeMode::Light, ..Config::default() });
            });
            for scene in scenes().into_iter().filter(|scene| ["macros", "dictionary"].contains(&scene.name)) {
                let dialog = open(&scene, 96);
                let mut shot = capture(dialog);
                assert_eq!(shot.rgb_at(496, 220), to_rgb(palette_for(ThemeMode::Light).card_bg), "{} {rows}", scene.name);
                close(dialog);
            }
        }
    });
}

#[test]
fn nothing_in_a_dialog_is_clipped_at_any_scale() {
    on_hidden_desktop("MSKeyTestDialogFit", || {
        let _state = crate::state::lock_test_state(fixture(ThemeMode::Light));
        for dpi in [96, 120, 144, 168, 192] {
            for scene in scenes() {
                let dialog = open(&scene, dpi);
                let (inner, strong) = (client_of(dialog), surface_of(dialog).unwrap().strong);
                let plain = create_ui_font(scale_px(14, dpi), false);
                for rule in surface_of(dialog).unwrap().lines {
                    assert_eq!(rule.bottom - rule.top, (dpi / 96).max(1), "{} at {dpi}", scene.name);
                }
                for (control, class) in controls(dialog) {
                    let (rc, text) = (rect_in(dialog, control), read_window_text(control));
                    let (width, height) = (rc.right - rc.left, rc.bottom - rc.top);
                    let at = format!("{} at {dpi}: {class} {text}", scene.name);
                    if matches!(class.as_str(), "static" | "button" | "edit" | "listbox") {
                        assert!(rc.left >= 0 && rc.top >= 0 && rc.right <= inner.right && rc.bottom <= inner.bottom, "{at}");
                    }
                    if class == "edit" {
                        assert_eq!(height % line_height(plain), 0, "{at}: a line is cut in half");
                    }
                    let font = if is_main_button(control) { strong } else { plain };
                    let side = if class == "button" { scale_px(12, dpi) } else { 0 };
                    if matches!(class.as_str(), "static" | "button") {
                        let needed = text_width(&text, font) + side * 2;
                        assert!(needed <= width, "{at}: {needed} in {width}");
                        assert!(line_height(font) <= height, "{at}: {} in {height}", line_height(font));
                    }
                }
                unsafe { windows_sys::Win32::Graphics::Gdi::DeleteObject(plain) };
                close(dialog);
            }
        }
    });
}

#[test]
fn every_dialog_with_an_action_has_one_filled_button() {
    on_hidden_desktop("MSKeyTestDialogMain", || {
        let _state = crate::state::lock_test_state(fixture(ThemeMode::Light));
        let expected = [
            ("macros", vec!["Thêm / Sửa"]),
            ("profile", vec!["Lưu"]),
            ("dictionary", vec!["Thêm từ"]),
            ("convert", vec!["Chuyển & Chép"]),
            ("capture", vec![]),
            ("custom-keys", vec!["Lưu"]),
        ];
        let pal = palette_for(ThemeMode::Light);
        for (scene, (name, wanted)) in scenes().into_iter().zip(expected) {
            assert_eq!(scene.name, name);
            let dialog = open(&scene, 96);
            let mut shot = capture(dialog);
            let mut filled = Vec::new();
            for (control, _) in controls(dialog).into_iter().filter(|(_, class)| class == "button") {
                let rc = rect_in(dialog, control);
                if shot.rgb_at(rc.left + 5, (rc.top + rc.bottom) / 2) == to_rgb(pal.text) {
                    filled.push(read_window_text(control));
                }
            }
            assert_eq!(filled, wanted, "{name}");
            close(dialog);
        }
    });
}

#[test]
fn enter_adds_a_macro_from_its_fields_but_not_from_the_search_box() {
    on_hidden_desktop("MSKeyTestDialogEnter", || {
        let _state = crate::state::lock_test_state(fixture(ThemeMode::Light));
        let count = || with_state(|st| st.engine.config().macros.len());
        let [scene, ..] = scenes();
        let dialog = open(&scene, 96);
        let item = |id: i32| unsafe { GetDlgItem(dialog, id) };
        write_window_text(item(ID_MACRO_KEY), "moi");
        write_window_text(item(ID_MACRO_VALUE), "Mới");
        let before = count();
        for (field, added) in [(ID_MACRO_SEARCH, 0), (ID_MACRO_KEY, 1)] {
            unsafe {
                SetFocus(item(field));
                SendMessageW(dialog, WM_COMMAND, IDOK as WPARAM, 0);
            }
            assert_eq!(count(), before + added, "{field}");
        }
        close(dialog);
    });
}

#[test]
fn enter_in_a_field_saves_the_two_dialogs_that_save() {
    on_hidden_desktop("MSKeyTestDialogEnterSaves", || {
        let _state = crate::state::lock_test_state(fixture(ThemeMode::Light));
        let before = with_state(|st| st.engine.config().custom_keymap.clone());
        for (name, field, typed) in [("profile", ID_PROFILE_NAME, "Lập trình"), ("custom-keys", ID_FIRST_CUSTOM_KEY, "q")] {
            let scene = scenes().into_iter().find(|scene| scene.name == name).unwrap();
            let dialog = open(&scene, 96);
            let edit = unsafe { GetDlgItem(dialog, field) };
            write_window_text(edit, typed);
            unsafe {
                SetFocus(edit);
                SendMessageW(dialog, WM_COMMAND, IDOK as WPARAM, 0);
            }
            assert_eq!(unsafe { IsWindow(dialog) }, 0, "{name} closes after saving");
            force_dpi(None);
        }
        assert_eq!(crate::dialogs::take_profile_name().as_deref(), Some("Lập trình"));
        assert_ne!(with_state(|st| st.engine.config().custom_keymap.clone()), before);
    });
}
