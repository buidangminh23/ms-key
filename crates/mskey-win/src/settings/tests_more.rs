use std::time::{Duration, Instant};

use mskey_core::{Config, HotkeyAction, MacroEntry, ThemeMode};
use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateCompatibleDC, DeleteDC, GetGlyphIndicesW, MapWindowPoints, SelectObject};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, SetFocus, VK_CONTROL, VK_LBUTTON, VK_MENU, VK_RETURN, VK_SHIFT, VK_TAB,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GWL_STYLE, GetClassNameW, GetWindow, GetWindowLongW, GetWindowRect, MSG, PostMessageW,
    SWP_FRAMECHANGED, SWP_NOZORDER, SendMessageW, SetWindowLongW, SetWindowPos, WM_ACTIVATE, WM_DPICHANGED, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WS_THICKFRAME,
};

use super::model::{Choice, Cmd, Page, ROWS, Toggle, one_line};
use super::paint::page_glyph;
use super::render::{activate, capture, fixture, focus, press, pump, save, with_keys, with_window};
use super::tests::{
    check_layout, checked, click, config, ctl, focused_role, light, page_of, placed, scaled, search, takes_focus,
};
use super::{Role, client_size, open_page, pre_translate, refresh, scroll_to, try_field, with_view};
use crate::dialog_helpers::read_window_text;
use crate::platform::{note_save_outcome, to_wide};
use crate::state::with_state;
use crate::theme::{SystemColors, force_high_contrast, high_contrast_palette, palette_for, palette_of, rgb};

const CB_SHOWDROPDOWN: u32 = 0x14F;
const CB_GETDROPPEDSTATE: u32 = 0x157;
const GGI_MARK_NONEXISTING_GLYPHS: u32 = 1;

fn entry(shortcut: &str, expansion: &str) -> MacroEntry {
    MacroEntry { shortcut: shortcut.into(), expansion: expansion.into(), enabled: true }
}

fn shortcuts() -> Vec<String> {
    config().macros.iter().map(|entry| entry.shortcut.clone()).collect()
}

fn scroll() -> i32 {
    with_view(|view| view.scroll).unwrap()
}

fn rect_in_host(host: HWND, control: HWND) -> RECT {
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe {
        GetWindowRect(control, &mut rc);
        MapWindowPoints(std::ptr::null_mut(), host, &mut rc as *mut RECT as *mut POINT, 2);
    }
    rc
}

fn mouse(host: HWND, control: HWND, at: (i32, i32), messages: &[u32]) {
    let lparam = ((at.1 as u32) << 16 | (at.0 as u32 & 0xFFFF)) as LPARAM;
    for message in messages {
        let held = if *message == WM_LBUTTONUP { 0 } else { 1 };
        unsafe { PostMessageW(control, *message, held, lparam) };
    }
    pump(host);
}

fn at_the_edge(host: HWND, combo: bool, low: bool) -> Option<(Role, i32)> {
    let (_, height) = client_size(host);
    for page in Page::ALL {
        open_page(host, page);
        let found = with_view(|view| {
            let limit = view.plan.height - height;
            view.ctls.iter().find_map(|ctl| {
                let kind = if combo { matches!(ctl.role, Role::Combo(_)) } else { matches!(ctl.role, Role::Switch(_)) };
                let rc = view.plan.place_of(ctl.id)?;
                let wanted = if low { rc.top + 25 - height } else { rc.bottom - 25 };
                (kind && wanted > 0 && wanted < limit).then_some((ctl.role, wanted))
            })
        })
        .flatten();
        if found.is_some() {
            return found;
        }
    }
    None
}

#[test]
fn a_click_at_the_edge_of_the_view_lands_without_moving_the_page() {
    with_window("MSKeyTestSettingsEdgeClick", light(), 96, (640, 480), |host| {
        activate(host);
        focus(host, ctl(Role::Search).hwnd);
        press(host, VK_TAB);
        let (_, height) = client_size(host);
        for (low, y) in [(true, 10), (false, 34)] {
            let (role, wanted) = at_the_edge(host, false, low).unwrap();
            let Role::Switch(toggle) = role else { panic!("{role:?}") };
            scroll_to(host, wanted);
            pump(host);
            assert_eq!(scroll(), wanted);
            let before = toggle.get(&config());
            mouse(host, ctl(role).hwnd, (12, y), &[WM_LBUTTONDOWN, WM_MOUSEMOVE]);
            assert_eq!(scroll(), wanted, "{role:?} moved under the pointer");
            mouse(host, ctl(role).hwnd, (12, y), &[WM_LBUTTONUP]);
            assert_eq!(toggle.get(&config()), !before, "{role:?}");
            assert_eq!(scroll(), wanted, "{role:?}");
        }
        let (list, list_at) = at_the_edge(host, true, true).or_else(|| at_the_edge(host, true, false)).unwrap();
        scroll_to(host, list_at);
        pump(host);
        let combo = ctl(list).hwnd;
        mouse(host, combo, (12, 20), &[WM_LBUTTONDOWN]);
        assert_eq!(scroll(), list_at, "{list:?} moved under the pointer");
        assert_ne!(unsafe { SendMessageW(combo, CB_GETDROPPEDSTATE, 0, 0) }, 0);
        unsafe { SendMessageW(combo, CB_SHOWDROPDOWN, 0, 0) };
        mouse(host, combo, (12, 20), &[WM_LBUTTONUP]);

        press(host, VK_TAB);
        let rc = rect_in_host(host, unsafe { GetFocus() });
        assert!(rc.top >= 0 && rc.top + 32 <= height, "keyboard focus is revealed, {}..{}", rc.top, rc.bottom);
    });
}

#[test]
fn a_page_opened_from_outside_stays_when_the_window_comes_back() {
    with_window("MSKeyTestSettingsReactivate", light(), 96, (720, 640), |host| {
        activate(host);
        let leave_and_return = || {
            unsafe {
                SendMessageW(host, WM_ACTIVATE, 0, 0);
                SetFocus(host);
            }
            pump(host);
        };
        focus(host, ctl(Role::Nav(Page::Typing)).hwnd);
        assert_eq!(with_view(|view| view.page), Some(Page::Typing));
        open_page(host, Page::System);
        pump(host);
        assert_eq!(focused_role(), Some(Role::Nav(Page::System)));
        leave_and_return();
        assert_eq!(with_view(|view| view.page), Some(Page::System));
        assert_eq!(focused_role(), Some(Role::Nav(Page::System)));
        assert!(checked(Role::Nav(Page::System)) && !checked(Role::Nav(Page::Typing)));

        unsafe {
            SendMessageW(host, WM_ACTIVATE, 0, 0);
            SetFocus(std::ptr::null_mut());
        }
        open_page(host, Page::Macros);
        unsafe { SetFocus(host) };
        pump(host);
        assert_eq!(with_view(|view| view.page), Some(Page::Macros));
        assert_eq!(focused_role(), Some(Role::Nav(Page::Macros)));

        focus(host, ctl(Role::Switch(Toggle::MacroEnabled)).hwnd);
        leave_and_return();
        assert_eq!(focused_role(), Some(Role::Switch(Toggle::MacroEnabled)));
    });
}

#[test]
fn moving_to_a_smaller_scale_shrinks_the_window_to_the_suggested_size() {
    let size = scaled(super::DESIGN_SIZE, 192);
    with_window("MSKeyTestSettingsDpi", light(), 192, size, move |host| {
        unsafe {
            SetWindowLongW(host, GWL_STYLE, GetWindowLongW(host, GWL_STYLE) | WS_THICKFRAME as i32);
            SetWindowPos(host, std::ptr::null_mut(), 0, 0, size.0, size.1, SWP_NOZORDER | SWP_FRAMECHANGED);
        }
        pump(host);
        let small = RECT { left: 10, top: 20, right: 10 + super::DESIGN_SIZE.0, bottom: 20 + super::DESIGN_SIZE.1 };
        unsafe { SendMessageW(host, WM_DPICHANGED, 96 | (96 << 16), &small as *const RECT as LPARAM) };
        pump(host);
        let mut now = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetWindowRect(host, &mut now) };
        assert_eq!((now.right - now.left, now.bottom - now.top), super::DESIGN_SIZE);
        assert_eq!(with_view(|view| view.dpi), Some(96));
        check_layout(host, 96, "after the scale changed");
    });
}

fn class_of(hwnd: HWND) -> String {
    let mut name = [0u16; 32];
    let length = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..length.max(0) as usize]).to_lowercase()
}

fn accessible_name(hwnd: HWND) -> String {
    if class_of(hwnd) == "button" {
        return read_window_text(hwnd).replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&");
    }
    let label = unsafe { GetWindow(hwnd, GW_HWNDPREV) };
    if class_of(label) == "static" { read_window_text(label) } else { String::new() }
}

fn name_of(role: Role) -> String {
    accessible_name(ctl(role).hwnd)
}

#[test]
fn every_control_has_a_spoken_name_that_says_what_it_acts_on() {
    let cfg = Config { macros: vec![entry("&x", "A & B"), entry("dc", "Địa chỉ")], ..fixture() };
    with_window("MSKeyTestSettingsNames", cfg, 96, (720, 640), |host| {
        for page in Page::ALL {
            open_page(host, page);
            let shown: Vec<Role> = with_view(|view| {
                view.ctls
                    .iter()
                    .filter(|ctl| view.plan.place_of(ctl.id).is_some() && takes_focus(ctl.role))
                    .map(|ctl| ctl.role)
                    .collect()
            })
            .unwrap();
            for role in shown {
                let name = name_of(role);
                assert!(!name.trim().is_empty(), "{page:?} {role:?}");
                let row = &ROWS[ctl(role).row.min(ROWS.len() - 1)];
                match role {
                    Role::Combo(_) | Role::Try => assert_eq!(name, row.label, "{role:?}"),
                    Role::Keys(_) => assert!(name.starts_with(&format!("{}, ", row.label)), "{role:?} {name}"),
                    Role::Button(cmd) if !matches!(cmd, Cmd::UndoMacroDelete | Cmd::CheckUpdate | Cmd::RetrySave) => {
                        assert!(name.starts_with(cmd.label()), "{role:?} {name}");
                        assert!(name.split(' ').count() >= 3, "{role:?} {name} does not say what it acts on");
                    }
                    _ => {}
                }
            }
        }
        assert_eq!(name_of(Role::Mode), "Tiếng Việt, Ctrl + Shift");
        assert_eq!(name_of(Role::Search), "Tìm cài đặt");
        assert_eq!(name_of(Role::Button(Cmd::SaveProfile)), "Lưu hồ sơ");
        open_page(host, Page::Macros);
        assert_eq!(name_of(Role::Button(Cmd::OpenMacros)), "Mở bảng gõ tắt");
        open_page(host, page_of(Role::Button(Cmd::OpenConverter)));
        let open = name_of(Role::Button(Cmd::OpenConverter));
        let row = &ROWS[ctl(Role::Button(Cmd::OpenConverter)).row];
        assert_eq!(open, format!("{} {}", Cmd::OpenConverter.label(), row.label));
        let painted = |role: Role| with_view(|view| view.plan.shown_of(ctl(role).id).map(str::to_string)).flatten();
        assert_eq!(painted(Role::Button(Cmd::OpenConverter)).as_deref(), Some(Cmd::OpenConverter.label()));
        let keys = Role::Keys(HotkeyAction::ClipboardConvert);
        open_page(host, page_of(keys));
        let (spoken, shown) = (name_of(keys), painted(keys).unwrap());
        assert_eq!(spoken, format!("{}, {shown}", ROWS[ctl(keys).row].label));
        assert!(!shown.contains(','), "{shown}");

        open_page(host, Page::Macros);
        assert_eq!(read_window_text(ctl(Role::MacroDelete(0)).hwnd), "Xoá &&x");
        assert_eq!(name_of(Role::MacroDelete(0)), "Xoá &x");
        click(host, Role::MacroDelete(0));
        let undo = name_of(Role::Button(Cmd::UndoMacroDelete));
        assert!(undo.starts_with("Hoàn tác") && undo.contains("&x"), "{undo}");
    });
}

#[test]
fn two_deleted_macros_come_back_one_by_one_and_enter_presses_the_button() {
    let cfg = Config { macros: vec![entry("vn", "Việt Nam"), entry("dc", "Địa chỉ"), entry("hn", "Hà Nội")], ..fixture() };
    with_window("MSKeyTestSettingsUndoStack", cfg.clone(), 96, (720, 640), move |host| {
        activate(host);
        open_page(host, Page::Macros);
        let undo = Role::Button(Cmd::UndoMacroDelete);
        click(host, Role::MacroDelete(0));
        click(host, Role::MacroDelete(0));
        assert_eq!(shortcuts(), ["hn"]);
        assert_eq!(focused_role(), Some(undo));
        let mut shot = capture(host);
        save(&mut shot, "extra-macro-undo-dark-100");

        press(host, VK_RETURN);
        assert_eq!(shortcuts(), ["dc", "hn"]);
        assert!(placed(undo), "the first deletion can still be undone");
        assert_eq!(focused_role(), Some(undo));

        with_state(|st| {
            let mut taken = st.engine.config().clone();
            taken.macros.push(entry("VN", "khác"));
            st.engine.update_config(taken);
        });
        refresh(host);
        press(host, VK_RETURN);
        assert_eq!(shortcuts(), ["dc", "hn", "VN"]);
        assert!(placed(undo), "a refused undo keeps the entry");
        let warnings = crate::trace_win::take_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");

        with_state(|st| {
            let mut freed = st.engine.config().clone();
            freed.macros.pop();
            st.engine.update_config(freed);
        });
        refresh(host);
        press(host, VK_RETURN);
        assert_eq!(config().macros, cfg.macros);
        assert!(!placed(undo));
        assert_eq!(focused_role(), Some(Role::MacroDelete(0)));

        click(host, Role::MacroDelete(0));
        assert!(placed(undo));
        open_page(host, Page::Typing);
        open_page(host, Page::Macros);
        assert!(!placed(undo), "leaving the page forgets the deletions");
    });
}

#[test]
fn quick_delete_removes_the_row_it_shows_even_when_the_table_changed() {
    with_window("MSKeyTestSettingsDeleteRace", fixture(), 96, (720, 640), |host| {
        activate(host);
        open_page(host, Page::Macros);
        with_state(|st| {
            let mut changed = st.engine.config().clone();
            changed.macros.remove(0);
            st.engine.update_config(changed);
        });
        assert_eq!(read_window_text(ctl(Role::MacroDelete(0)).hwnd), "Xoá vn");
        click(host, Role::MacroDelete(0));
        assert_eq!(shortcuts(), ["dc"], "the row for vn must not delete dc");
        assert!(!placed(Role::Button(Cmd::UndoMacroDelete)));
        assert_eq!(read_window_text(ctl(Role::MacroDelete(0)).hwnd), "Xoá dc");

        with_state(|st| {
            let mut changed = st.engine.config().clone();
            changed.macros.insert(0, entry("moi", "Mới"));
            st.engine.update_config(changed);
        });
        click(host, Role::MacroDelete(0));
        assert_eq!(shortcuts(), ["moi"], "dc moved to another slot and is still the one deleted");
    });
}

#[test]
fn a_huge_expansion_is_previewed_at_once() {
    let huge = "Một đoạn văn rất dài\r\n\t".repeat(200_000);
    assert!(huge.len() > 4_000_000);
    let started = Instant::now();
    let line = one_line(&huge);
    assert!(started.elapsed() < Duration::from_millis(20), "{:?}", started.elapsed());
    assert_eq!(line.chars().count(), 201);
    assert!(line.starts_with("Một đoạn văn rất dài Một đoạn") && line.ends_with('…'));
    assert_eq!(one_line("  a \r\n b\t"), "a b");
    assert_eq!(one_line(&"x".repeat(200)), "x".repeat(200));

    let cfg = Config { macros: vec![entry("to", &huge)], ..fixture() };
    with_window("MSKeyTestSettingsHuge", cfg, 96, (720, 640), |host| {
        let started = Instant::now();
        open_page(host, Page::Macros);
        drop(capture(host));
        assert!(started.elapsed() < Duration::from_millis(500), "{:?}", started.elapsed());
    });
}

#[test]
fn the_caret_of_the_try_field_follows_the_mode_and_the_theme() {
    with_window("MSKeyTestSettingsCaret", light(), 96, (720, 640), |host| {
        activate(host);
        focus(host, ctl(Role::Try).hwnd);
        let pal = palette_for(ThemeMode::Light);
        assert_eq!(try_field::caret_ink(), Some(pal.mode_accent(true) ^ pal.input_bg));
        with_state(|st| st.set_user_vietnamese(false));
        refresh(host);
        assert_eq!(try_field::caret_ink(), Some(pal.mode_accent(false) ^ pal.input_bg));
        with_state(|st| st.engine.update_config(Config { theme: ThemeMode::Dark, ..st.engine.config().clone() }));
        refresh(host);
        let dark = palette_for(ThemeMode::Dark);
        assert_eq!(try_field::caret_ink(), Some(dark.mode_accent(false) ^ dark.input_bg));
        let mut shot = capture(host);
        save(&mut shot, "extra-english-dark-100");
    });
}

#[test]
fn control_f_goes_to_the_search_box_from_anywhere() {
    with_window("MSKeyTestSettingsFind", light(), 96, (720, 640), |host| {
        activate(host);
        open_page(host, Page::System);
        focus(host, ctl(Role::Switch(Toggle::Beep)).hwnd);
        let mut key: MSG = unsafe { std::mem::zeroed() };
        (key.hwnd, key.message, key.wParam) = (unsafe { GetFocus() }, WM_KEYDOWN, b'F' as WPARAM);
        for (down, taken) in [(vec![], false), (vec![VK_CONTROL, VK_MENU], false), (vec![VK_CONTROL], true)] {
            assert_eq!(with_keys(&down, || pre_translate(host, &key)), taken, "{down:?}");
            let expected = if taken { Role::Search } else { Role::Switch(Toggle::Beep) };
            assert_eq!(focused_role(), Some(expected), "{down:?}");
        }
        assert_eq!(with_view(|view| view.page), Some(Page::System));
    });
}

#[test]
fn shift_tab_walks_back_through_the_window() {
    with_window("MSKeyTestSettingsShiftTab", light(), 96, (720, 640), |host| {
        activate(host);
        focus(host, ctl(Role::Search).hwnd);
        press(host, VK_TAB);
        assert_eq!(focused_role(), Some(Role::Nav(Page::Typing)));
        with_keys(&[VK_SHIFT], || press(host, VK_TAB));
        assert_eq!(focused_role(), Some(Role::Search));
    });
}

#[test]
fn keyboard_focus_is_revealed_while_the_mouse_button_is_held() {
    with_window("MSKeyTestSettingsHeldButton", light(), 96, (640, 480), |host| {
        activate(host);
        open_page(host, Page::System);
        focus(host, ctl(Role::Search).hwnd);
        press(host, VK_TAB);
        let button = ctl(Role::Button(Cmd::CheckUpdate)).hwnd;
        with_keys(&[VK_LBUTTON], || focus(host, button));
        let (rc, (_, height)) = (rect_in_host(host, button), client_size(host));
        assert!(rc.top >= 0 && rc.bottom <= height, "{}..{} in {height}", rc.top, rc.bottom);
    });
}

fn to_rgb(color: u32) -> (u8, u8, u8) {
    (color as u8, (color >> 8) as u8, (color >> 16) as u8)
}

#[test]
fn high_contrast_uses_only_the_system_colours() {
    with_window("MSKeyTestSettingsContrast", fixture(), 96, (720, 640), |host| {
        let colors = SystemColors {
            window: rgb(0, 0, 0),
            text: rgb(255, 255, 255),
            gray: rgb(63, 242, 63),
            highlight: rgb(26, 235, 255),
            highlight_text: rgb(0, 0, 0),
        };
        force_high_contrast(Some(colors));
        let pal = high_contrast_palette(&colors);
        assert_eq!(palette_for(ThemeMode::Light), pal);
        refresh(host);
        assert_eq!(with_view(|view| view.pal), Some(pal));
        let allowed = [colors.window, colors.text, colors.gray, colors.highlight, colors.highlight_text].map(to_rgb);
        let (width, height) = client_size(host);
        for page in Page::ALL {
            open_page(host, page);
            let mut shot = capture(host);
            assert_eq!(shot.rgb_at(width - 3, 3), to_rgb(colors.window), "{page:?}");
            let mut flat = 0;
            for y in (0..height).step_by(3) {
                for x in (0..width).step_by(3) {
                    flat += usize::from(allowed.contains(&shot.rgb_at(x, y)));
                }
            }
            let sampled = ((height + 2) / 3 * ((width + 2) / 3)) as usize;
            assert!(flat * 100 >= sampled * 93, "{page:?}: {flat} of {sampled} samples use a system colour");
            let name = format!("{page:?}").to_lowercase();
            save(&mut shot, &format!("contrast-{name}-100"));
        }
        force_high_contrast(None);
    });
}

#[test]
fn every_page_icon_exists_in_both_icon_fonts() {
    for face in ["Segoe Fluent Icons", "Segoe MDL2 Assets"] {
        if !crate::theme::has_face(face) {
            continue;
        }
        let font = crate::theme::raw_font(face, 18, 400);
        let dc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
        let previous = unsafe { SelectObject(dc, font) };
        for page in Page::ALL {
            let glyph = to_wide(page_glyph(page));
            let mut index = [0u16; 1];
            unsafe { GetGlyphIndicesW(dc, glyph.as_ptr(), 1, index.as_mut_ptr(), GGI_MARK_NONEXISTING_GLYPHS) };
            assert_ne!(index[0], 0xFFFF, "{face} has no glyph for {page:?}");
        }
        unsafe {
            SelectObject(dc, previous);
            DeleteDC(dc);
            windows_sys::Win32::Graphics::Gdi::DeleteObject(font);
        }
    }
}

#[test]
fn the_selected_page_icon_is_lighter_than_the_red_of_the_dark_theme() {
    let cfg = Config { theme: ThemeMode::Dark, ..fixture() };
    with_window("MSKeyTestSettingsNavIcon", cfg, 96, (720, 640), |host| {
        let pal = palette_for(ThemeMode::Dark);
        open_page(host, Page::System);
        let mut shot = capture(host);
        let nav = rect_in_host(host, ctl(Role::Nav(Page::System)).hwnd);
        assert!(accent_pixels(&mut shot, &nav, 0, to_rgb(pal.nav_accent(true))) > 0);
        assert_eq!(accent_pixels(&mut shot, &nav, 0, to_rgb(pal.mode_accent(true))), 0);
        let cap = rect_in_host(host, ctl(Role::Mode).hwnd);
        assert!(accent_pixels(&mut shot, &cap, 0, to_rgb(pal.mode_accent(true))) > 400);
        assert!(checked(Role::Switch(Toggle::AutoStart)));
        let switch = rect_in_host(host, ctl(Role::Switch(Toggle::AutoStart)).hwnd);
        assert!(accent_pixels(&mut shot, &switch, 0, to_rgb(pal.mode_accent(true))) > 100);
    });
}

fn accent_pixels(shot: &mut crate::canvas::Canvas, rc: &RECT, around: i32, accent: (u8, u8, u8)) -> usize {
    let (width, height) = (shot.width(), shot.height());
    let mut found = 0;
    for y in (rc.top - around).max(0)..(rc.bottom + around).min(height) {
        for x in (rc.left - around).max(0)..(rc.right + around).min(width) {
            found += usize::from(shot.rgb_at(x, y) == accent);
        }
    }
    found
}

#[test]
fn keyboard_focus_draws_a_ring_on_every_kind_of_control() {
    for (theme, tag) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
        let cfg = Config { theme, vietnamese_enabled: false, ..fixture() };
        with_window("MSKeyTestSettingsRings", cfg, 96, (720, 640), move |host| {
            with_state(|st| st.set_user_vietnamese(false));
            refresh(host);
            activate(host);
            let accent = to_rgb(palette_for(theme).accent);
            let kinds = [
                ("mode", Role::Mode),
                ("search", Role::Search),
                ("theme", Role::Theme),
                ("try", Role::Try),
                ("segment", Role::Segment(0)),
                ("switch", Role::Switch(Toggle::MacroEnabled)),
                ("delete", Role::MacroDelete(0)),
                ("keys", Role::Keys(HotkeyAction::SwitchLanguage)),
                ("combo", Role::Combo(Choice::SwitchKey)),
                ("button", Role::Button(Cmd::CheckUpdate)),
            ];
            for (name, role) in kinds {
                if !matches!(role, Role::Mode | Role::Search | Role::Theme) {
                    open_page(host, page_of(role));
                }
                focus(host, ctl(Role::Search).hwnd);
                press(host, VK_TAB);
                focus(host, ctl(role).hwnd);
                assert_eq!(focused_role(), Some(role));
                let rc = rect_in_host(host, ctl(role).hwnd);
                let mut shot = capture(host);
                let around = if matches!(role, Role::Search | Role::Try) { 14 } else { 4 };
                let ring = accent_pixels(&mut shot, &rc, around, accent);
                assert!(ring >= 40, "{name} {tag}: only {ring} ring pixels");
                save(&mut shot, &format!("focus-{name}-{tag}"));
            }
            let nav = Role::Nav(with_view(|view| view.page).unwrap());
            focus(host, ctl(nav).hwnd);
            let rc = rect_in_host(host, ctl(nav).hwnd);
            let mut shot = capture(host);
            assert!(accent_pixels(&mut shot, &rc, 4, accent) >= 40, "nav {tag}");
            save(&mut shot, &format!("focus-nav-{tag}"));
        });
    }
}

#[test]
fn the_remaining_states_render_at_every_theme() {
    for (theme, tag) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
        let many: Vec<MacroEntry> = ["vn", "dc", "kg", "tb", "cc", "hn", "sdt"]
            .iter()
            .map(|shortcut| entry(shortcut, "Số 1 đường Nguyễn Văn A, phường Bến Nghé, Quận 1, Thành phố Hồ Chí Minh"))
            .collect();
        let cfg = Config {
            theme,
            macros: many,
            sync_config_path: "D:\\Một thư mục rất dài\\Dropbox của tôi\\Cấu hình máy\\Bộ gõ\\mskey-dong-bo.json".into(),
            ..fixture()
        };
        with_window("MSKeyTestSettingsStates", cfg.clone(), 96, (720, 640), move |host| {
            let shoot = |name: &str| {
                let mut shot = capture(host);
                save(&mut shot, &format!("state-{name}-{tag}"));
            };
            open_page(host, Page::Macros);
            assert!(placed(Role::MacroDelete(4)) && !placed(Role::MacroDelete(5)));
            shoot("macros-many");
            click(host, Role::MacroDelete(1));
            click(host, Role::MacroDelete(1));
            shoot("macros-undo");
            with_state(|st| st.engine.update_config(Config { macros: Vec::new(), ..cfg.clone() }));
            refresh(host);
            open_page(host, Page::Typing);
            open_page(host, Page::Macros);
            assert!(!placed(Role::MacroDelete(0)));
            shoot("macros-empty");
            open_page(host, Page::System);
            let overflow = with_view(|view| view.plan.height).unwrap() - client_size(host).1;
            scroll_to(host, overflow.max(0));
            shoot("system-long-sync-path");
            note_save_outcome(Some("Không ghi được tệp cấu hình vì đĩa đã đầy".into()));
            refresh(host);
            scroll_to(host, 0);
            shoot("save-error");
            note_save_outcome(None);
            refresh(host);
            search(host, "khong co gi");
            assert!(placed(Role::Empty));
            shoot("no-match");
            search(host, "");
            with_state(|st| st.set_user_vietnamese(false));
            refresh(host);
            open_page(host, Page::Typing);
            shoot("english");
        });
        let cfg = Config { theme, ..fixture() };
        let size = scaled(super::DESIGN_SIZE, 192);
        with_window("MSKeyTestSettingsDouble", cfg, 192, size, move |host| {
            for page in [Page::Typing, Page::Hotkeys] {
                open_page(host, page);
                check_layout(host, 192, "200%");
                let mut shot = capture(host);
                let name = format!("{page:?}").to_lowercase();
                save(&mut shot, &format!("{name}-{tag}-200"));
            }
        });
    }
    let _ = palette_of(false);
}
