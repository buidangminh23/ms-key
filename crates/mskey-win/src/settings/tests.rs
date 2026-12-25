use std::time::Instant;

use mskey_core::{Config, InputMethod, ThemeMode};
use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetObjectW, HBRUSH, LOGBRUSH, MapWindowPoints};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetGuiResources};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, VK_DOWN, VK_ESCAPE, VK_TAB};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsWindowVisible, SendMessageW, WM_CHAR, WM_COMMAND, WM_CTLCOLORSTATIC,
};

use super::controls::combo_items;
use super::layout::{NAV_WIDTH, scrolls};
use super::model::{Choice, Cmd, Page, ROWS, Toggle};
use super::render::{activate, capture, fixture, focus, press, pump, save, with_window};
use super::{Ctl, Role, client_size, open_page, refresh, with_view};
use crate::canvas::text_width;
use crate::dialog_helpers::{combo_index, read_window_text, scale_px, write_window_text};
use crate::platform::note_save_outcome;
use crate::state::with_state;
use crate::theme::palette_for;

const BM_CLICK: u32 = 0xF5;
const BM_GETCHECK: u32 = 0xF0;
const CB_SETCURSEL: u32 = 0x14E;
const SCALES: [i32; 5] = [96, 120, 144, 168, 192];

pub(super) fn light() -> Config {
    Config { theme: ThemeMode::Light, ..fixture() }
}

pub(super) fn config() -> Config {
    with_state(|st| st.engine.config().clone())
}

pub(super) fn find(role: Role) -> Option<Ctl> {
    with_view(|view| view.ctl_of(role)).flatten()
}

pub(super) fn ctl(role: Role) -> Ctl {
    find(role).unwrap_or_else(|| panic!("no control for {role:?}"))
}

pub(super) fn placed(role: Role) -> bool {
    with_view(|view| view.ctl_of(role).and_then(|ctl| view.plan.place_of(ctl.id))).flatten().is_some()
}

pub(super) fn checked(role: Role) -> bool {
    unsafe { SendMessageW(ctl(role).hwnd, BM_GETCHECK, 0, 0) == 1 }
}

pub(super) fn click(host: HWND, role: Role) {
    unsafe { SendMessageW(ctl(role).hwnd, BM_CLICK, 0, 0) };
    pump(host);
}

pub(super) fn pick(host: HWND, choice: Choice, at: usize) {
    let combo = ctl(Role::Combo(choice));
    unsafe {
        SendMessageW(combo.hwnd, CB_SETCURSEL, at, 0);
        SendMessageW(host, WM_COMMAND, combo.id as WPARAM | (1 << 16), combo.hwnd as LPARAM);
    }
    pump(host);
}

pub(super) fn search(host: HWND, typed: &str) {
    write_window_text(ctl(Role::Search).hwnd, typed);
    pump(host);
}

pub(super) fn scaled(size: (i32, i32), dpi: i32) -> (i32, i32) {
    (scale_px(size.0, dpi), scale_px(size.1, dpi))
}

pub(super) fn page_of(role: Role) -> Page {
    let row = ctl(role).row;
    ROWS[row].page
}

pub(super) fn focused_role() -> Option<Role> {
    let focus = unsafe { GetFocus() };
    with_view(|view| view.ctls.iter().find(|ctl| ctl.hwnd == focus).map(|ctl| ctl.role)).flatten()
}

pub(super) fn takes_focus(role: Role) -> bool {
    !matches!(role, Role::Heading | Role::Label | Role::Sub | Role::Empty)
}

#[test]
fn every_switch_and_list_in_the_window_changes_its_setting_and_back() {
    with_window("MSKeyTestSettingsRoundTrip", fixture(), 96, (720, 640), |host| {
        activate(host);
        let switches: Vec<Toggle> = with_view(|view| {
            view.ctls.iter().filter_map(|ctl| if let Role::Switch(toggle) = ctl.role { Some(toggle) } else { None }).collect()
        })
        .unwrap();
        assert!(switches.len() >= 28, "{}", switches.len());
        for toggle in switches {
            let role = Role::Switch(toggle);
            open_page(host, page_of(role));
            assert!(placed(role), "{toggle:?}");
            let before = toggle.get(&config());
            assert_eq!(checked(role), before, "{toggle:?}");
            click(host, role);
            assert_eq!(toggle.get(&config()), !before, "{toggle:?}");
            assert_eq!(checked(role), !before, "{toggle:?}");
            click(host, role);
            assert_eq!(toggle.get(&config()), before, "{toggle:?}");
            assert_eq!(checked(role), before, "{toggle:?}");
        }
        for choice in [Choice::Charset, Choice::SwitchKey, Choice::HoldEnglish, Choice::Mechanism, Choice::Delay, Choice::Theme] {
            let role = Role::Combo(choice);
            open_page(host, page_of(role));
            assert!(placed(role), "{choice:?}");
            assert_eq!(combo_items(ctl(role).hwnd), choice.options(&config()), "{choice:?}");
            let mut at = choice.options(&config()).len();
            while at > 0 {
                at -= 1;
                let wanted = choice.options(&config())[at].clone();
                pick(host, choice, at);
                let (options, selected) = (choice.options(&config()), choice.selected(&config()));
                assert_eq!(options[selected], wanted, "{choice:?} {at}");
                assert_eq!(combo_index(ctl(role).hwnd), selected, "{choice:?} {at}");
                assert_eq!(combo_items(ctl(role).hwnd), options, "{choice:?}");
                at = at.min(options.len());
            }
        }
        open_page(host, Page::Typing);
        for at in (0..Choice::Profile.options(&config()).len()).rev() {
            pick(host, Choice::Profile, at);
            assert_eq!(Choice::Profile.selected(&config()), at);
            assert_eq!(combo_index(ctl(Role::Combo(Choice::Profile)).hwnd), at);
        }
        for at in (0..Choice::Method.options(&config()).len()).rev() {
            click(host, Role::Segment(at));
            assert_eq!(Choice::Method.selected(&config()), at);
            assert!(checked(Role::Segment(at)));
        }
        assert_eq!(config().input_method, InputMethod::Telex);
        assert!(crate::trace_win::take_warnings().is_empty());
    });
}

#[test]
fn a_refused_switch_key_keeps_the_old_one_and_says_why() {
    let taken = Config { convert_selection_hotkey: mskey_core::HotkeyCombo::ALT_Z, ..fixture() };
    with_window("MSKeyTestSettingsRefusal", taken, 96, (720, 640), |host| {
        activate(host);
        open_page(host, Page::Hotkeys);
        let before = config();
        pick(host, Choice::SwitchKey, 1);
        assert_eq!(config(), before);
        assert_eq!(combo_index(ctl(Role::Combo(Choice::SwitchKey)).hwnd), Choice::SwitchKey.selected(&before));
        assert_eq!(crate::trace_win::take_warnings().len(), 1);
    });
}

#[test]
fn a_failed_save_shows_one_row_and_keeps_the_new_value() {
    with_window("MSKeyTestSettingsSaveFailure", light(), 96, (720, 640), |host| {
        activate(host);
        open_page(host, Page::System);
        let retry = Role::Button(Cmd::RetrySave);
        assert!(!placed(retry));
        let before = config().beep_on_switch;
        click(host, Role::Switch(Toggle::Beep));
        assert!(note_save_outcome(Some("Đĩa đầy".into())));
        refresh(host);
        assert_eq!(config().beep_on_switch, !before);
        assert_eq!(checked(Role::Switch(Toggle::Beep)), !before);
        for page in Page::ALL {
            open_page(host, page);
            assert!(placed(retry), "{page:?}");
            let banner = with_view(|view| view.plan.texts.iter().any(|(_, text)| text == "Đĩa đầy")).unwrap();
            assert!(banner, "{page:?}");
            let first = with_view(|view| {
                let row = view.ctl_of(retry).unwrap().row;
                let place = |part: u16| view.plan.place_of(super::layout::row_id(row, part));
                let heading = place(super::layout::PART_HEADING).is_some();
                (heading, place(super::layout::PART_LABEL).unwrap(), place(super::layout::PART_SUB).unwrap())
            });
            let (heading, label, reason) = first.unwrap();
            assert!(!heading, "{page:?} the row needs no group heading");
            assert!(label.bottom <= reason.top, "{page:?}");
        }
        let mut shot = capture(host);
        save(&mut shot, "extra-save-failure-light-100");
        search(host, "am bao");
        assert!(placed(retry));
        click(host, retry);
        assert_eq!(config().beep_on_switch, !before);
        assert!(note_save_outcome(None));
        refresh(host);
        assert!(!placed(retry));
    });
}

#[test]
fn rows_of_other_systems_have_no_control_here() {
    let admin = Config { run_as_admin: true, ..fixture() };
    with_window("MSKeyTestSettingsSystems", admin, 96, (720, 640), |host| {
        assert!(find(Role::Switch(Toggle::ReeditWord)).is_none());
        assert!(find(Role::Button(Cmd::GrantAccess)).is_none());
        assert!(find(Role::Switch(Toggle::RunAsAdmin)).is_some());
        open_page(host, Page::System);
        assert!(placed(Role::Button(Cmd::RelaunchAdmin)));
        assert!(!placed(Role::Button(Cmd::StopSync)));
        with_state(|st| {
            let cfg = Config { run_as_admin: false, sync_config_path: "D:\\a.json".into(), ..st.engine.config().clone() };
            st.engine.update_config(cfg);
        });
        refresh(host);
        assert!(!placed(Role::Button(Cmd::RelaunchAdmin)));
        assert!(placed(Role::Button(Cmd::StopSync)));
    });
}

#[test]
fn search_finds_rows_without_accents_and_escape_returns_to_the_page() {
    with_window("MSKeyTestSettingsSearch", light(), 96, (720, 640), |host| {
        activate(host);
        open_page(host, Page::Compat);
        search(host, "GO TAT");
        assert!(placed(Role::Switch(Toggle::MacroEnabled)));
        assert!(!placed(Role::Combo(Choice::Mechanism)));
        assert!(!placed(Role::Empty));
        let titles: Vec<String> = with_view(|view| view.plan.texts.iter().map(|(_, text)| text.clone()).collect()).unwrap();
        assert!(titles.iter().any(|title| title.starts_with("Gõ tắt · ")), "{titles:?}");
        assert_eq!(selected_pages(), []);
        let before = config().macro_enabled;
        click(host, Role::Switch(Toggle::MacroEnabled));
        assert_eq!(config().macro_enabled, !before);
        assert!(placed(Role::Switch(Toggle::MacroEnabled)));
        let mut shot = capture(host);
        save(&mut shot, "extra-search-light-100");

        search(host, "dia chi khong co");
        assert!(placed(Role::Empty));
        assert!(!placed(Role::Switch(Toggle::MacroEnabled)));
        let mut shot = capture(host);
        save(&mut shot, "extra-no-match-light-100");

        focus(host, ctl(Role::Search).hwnd);
        press(host, VK_ESCAPE);
        assert_eq!(read_window_text(ctl(Role::Search).hwnd), "");
        assert!(placed(Role::Combo(Choice::Mechanism)));
        assert!(!placed(Role::Empty));
        search(host, "ĐẶT dau");
        assert!(placed(Role::Switch(Toggle::ModernTone)) && !placed(Role::Empty));
        search(host, "");
        assert!(placed(Role::Combo(Choice::Mechanism)));
    });
}

fn selected_pages() -> Vec<Page> {
    Page::ALL.into_iter().filter(|page| checked(Role::Nav(*page))).collect()
}

#[test]
fn no_page_is_selected_while_searching_and_a_click_on_one_opens_it() {
    with_window("MSKeyTestSettingsSearchNav", light(), 96, (720, 640), |host| {
        activate(host);
        open_page(host, Page::Compat);
        focus(host, ctl(Role::Search).hwnd);
        for (typed, selected) in [("go tat", vec![]), ("   ", vec![Page::Compat]), ("go", vec![]), ("", vec![Page::Compat])] {
            search(host, typed);
            assert_eq!(selected_pages(), selected, "{typed:?}");
        }

        search(host, "go tat");
        refresh(host);
        assert_eq!(selected_pages(), []);
        press(host, VK_TAB);
        assert_eq!(focused_role(), Some(Role::Nav(Page::Compat)));
        assert_eq!(read_window_text(ctl(Role::Search).hwnd), "go tat", "passing over the navigation keeps the search");
        press(host, VK_TAB);
        assert_eq!(focused_role(), Some(Role::Theme));
        press(host, VK_TAB);
        assert!(matches!(focused_role(), Some(Role::Button(_) | Role::Switch(_))), "{:?}", focused_role());

        for page in [Page::Compat, Page::Tones] {
            search(host, "go tat");
            click(host, Role::Nav(page));
            assert_eq!(read_window_text(ctl(Role::Search).hwnd), "");
            assert_eq!((selected_pages(), with_view(|view| view.page)), (vec![page], Some(page)));
        }
        search(host, "go tat");
        focus(host, ctl(Role::Nav(Page::Tones)).hwnd);
        press(host, VK_DOWN);
        assert_eq!((selected_pages(), read_window_text(ctl(Role::Search).hwnd)), (vec![Page::Macros], String::new()));

        focus(host, ctl(Role::Switch(Toggle::MacroEnabled)).hwnd);
        search(host, "khong co gi");
        assert_eq!(focused_role(), Some(Role::Search));
    });
}

#[test]
fn tab_walks_the_navigation_then_the_page_and_keeps_focus_in_view() {
    with_window("MSKeyTestSettingsFocus", light(), 96, (640, 480), |host| {
        activate(host);
        open_page(host, Page::System);
        focus(host, ctl(Role::Mode).hwnd);
        let expected: Vec<Role> = with_view(|view| {
            let mut order = Vec::new();
            for ctl in view.ctls.iter() {
                let shown = view.plan.place_of(ctl.id).is_some() && takes_focus(ctl.role);
                let other_page = matches!(ctl.role, Role::Nav(page) if page != view.page);
                if shown && !other_page {
                    order.push(ctl.role);
                }
            }
            order
        })
        .unwrap();
        assert_eq!(&expected[..4], &[Role::Mode, Role::Search, Role::Nav(Page::System), Role::Theme]);
        assert!(expected.len() >= 18, "{expected:?}");
        let (_, height) = client_size(host);
        let mut walked = vec![focused_role().unwrap()];
        for _ in 1..expected.len() {
            press(host, VK_TAB);
            let role = focused_role().unwrap();
            let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            unsafe {
                GetWindowRect(GetFocus(), &mut rc);
                MapWindowPoints(std::ptr::null_mut(), host, &mut rc as *mut RECT as *mut POINT, 2);
            }
            let closed = if matches!(role, Role::Combo(_)) { rc.top + 32 } else { rc.bottom };
            assert!(rc.top >= 0 && closed <= height, "{role:?} at {}..{closed} of {height}", rc.top);
            walked.push(role);
        }
        assert_eq!(walked, expected);
        press(host, VK_TAB);
        assert_eq!(focused_role(), Some(Role::Mode));

        focus(host, ctl(Role::Nav(Page::System)).hwnd);
        let mut shot = capture(host);
        save(&mut shot, "extra-focus-ring-light-small");
        focus(host, ctl(Role::Nav(Page::Typing)).hwnd);
        assert_eq!(with_view(|view| view.page), Some(Page::Typing));
        press(host, VK_DOWN);
        assert_eq!(focused_role(), Some(Role::Nav(Page::Tones)));
        assert_eq!(with_view(|view| view.page), Some(Page::Tones));
        assert!(checked(Role::Nav(Page::Tones)));
    });
}

fn overlap(a: &RECT, b: &RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

pub(super) fn check_layout(host: HWND, dpi: i32, scene: &str) {
    let (width, height) = client_size(host);
    with_view(|view| {
        let s = |px: i32| scale_px(px, dpi);
        let places = &view.plan.places;
        assert!(places.len() > 8, "{scene}");
        for (at, (id, rc)) in places.iter().enumerate() {
            let role = view.ctl(*id).unwrap().role;
            assert!(rc.right > rc.left && rc.bottom > rc.top, "{scene} {role:?} is empty");
            assert!(rc.left >= 0 && rc.right <= width && rc.top >= 0, "{scene} {role:?} {}..{}", rc.left, rc.right);
            if scrolls(*id) {
                assert!(rc.left >= s(NAV_WIDTH) + s(16), "{scene} {role:?} over the navigation");
                assert!(rc.right <= width - s(16), "{scene} {role:?} over the right edge");
                assert!(rc.bottom <= view.plan.height, "{scene} {role:?} below the page");
            } else {
                assert!(rc.right <= s(NAV_WIDTH) && rc.bottom <= height, "{scene} {role:?} outside the navigation");
            }
            for (other, other_rc) in &places[at + 1..] {
                assert!(!overlap(rc, other_rc), "{scene} {role:?} overlaps {:?}", view.ctl(*other).unwrap().role);
            }
            let named = read_window_text(view.ctl(*id).unwrap().hwnd);
            let text = view.plan.shown_of(*id).map_or(named, str::to_string);
            match role {
                Role::Button(_) => assert!(rc.right - rc.left >= text_width(&text, view.fonts.text) + s(16), "{scene} {text}"),
                Role::Segment(_) => assert!(rc.right - rc.left >= text_width(&text, view.fonts.strong), "{scene} {text}"),
                Role::Combo(_) => assert!(rc.right - rc.left >= s(120), "{scene} {role:?}"),
                Role::Switch(_) => assert!(rc.bottom - rc.top >= s(44), "{scene} {role:?}"),
                Role::Label | Role::Heading => assert!(rc.bottom - rc.top >= view.lines.heading.min(view.lines.text), "{scene} {text}"),
                _ => {}
            }
        }
    })
    .unwrap();
}

#[test]
fn the_layout_stays_inside_the_window_at_every_scale() {
    for dpi in SCALES {
        for size in [super::DESIGN_SIZE, super::MIN_SIZE] {
            let long = Config {
                macros: vec![mskey_core::MacroEntry {
                    shortcut: "diachicongtyratdai".into(),
                    expansion: "Số 1 đường Nguyễn Văn A, phường Bến Nghé, Quận 1, Thành phố Hồ Chí Minh".into(),
                    enabled: true,
                }],
                sync_config_path: "D:\\Một thư mục rất dài\\Dropbox của tôi\\Cấu hình\\mskey-dong-bo.json".into(),
                run_as_admin: true,
                ..fixture()
            };
            with_window("MSKeyTestSettingsLayout", long, dpi, scaled(size, dpi), move |host| {
                note_save_outcome(Some("Không ghi được tệp cấu hình vì đĩa đã đầy hoặc không có quyền".into()));
                refresh(host);
                for page in Page::ALL {
                    open_page(host, page);
                    check_layout(host, dpi, &format!("{page:?} {dpi} {size:?}"));
                }
                for typed in ["a", "go", "phim"] {
                    search(host, typed);
                    check_layout(host, dpi, &format!("search {typed} {dpi} {size:?}"));
                }
            });
        }
    }
}

#[test]
fn two_hundred_page_switches_leak_nothing_and_stay_fast() {
    with_window("MSKeyTestSettingsLeak", fixture(), 96, (720, 640), |host| {
        let count = |kind: u32| unsafe { GetGuiResources(GetCurrentProcess(), kind) };
        let switch = |rounds: usize| {
            for round in 0..rounds {
                open_page(host, Page::ALL[round % Page::ALL.len()]);
                if round % 10 == 0 {
                    drop(capture(host));
                }
            }
        };
        switch(24);
        let mut growth = Vec::new();
        for _ in 0..3 {
            let (gdi, user) = (count(0), count(1));
            let started = Instant::now();
            switch(200);
            let each = started.elapsed().as_millis() / 200;
            assert!(each < 50, "a page switch took {each} ms");
            growth.push((count(0) as i64 - gdi as i64, count(1) as i64 - user as i64));
        }
        let least = growth.iter().map(|(gdi, user)| gdi.max(user)).min().unwrap();
        assert!(*least < 20, "handles grew by {growth:?}");
    });
}

#[test]
fn a_change_from_outside_shows_at_once() {
    let light = Config { theme: ThemeMode::Light, ..fixture() };
    with_window("MSKeyTestSettingsOutside", light.clone(), 96, (720, 640), move |host| {
        open_page(host, Page::Compat);
        let card = || {
            let label = ctl(Role::Combo(Choice::Delay));
            let brush = unsafe { SendMessageW(host, WM_CTLCOLORSTATIC, 0, label.hwnd as LPARAM) } as HBRUSH;
            let mut seen: LOGBRUSH = unsafe { std::mem::zeroed() };
            let size = std::mem::size_of::<LOGBRUSH>() as i32;
            assert_eq!(unsafe { GetObjectW(brush, size, &mut seen as *mut LOGBRUSH as *mut _) }, size);
            seen.lbColor
        };
        assert_eq!(card(), palette_for(ThemeMode::Light).card_bg);
        with_state(|st| {
            st.engine.update_config(Config { theme: ThemeMode::Dark, send_delay_ms: 7, vietnamese_enabled: false, ..light });
            st.set_user_vietnamese(false);
        });
        crate::ui::refresh_ui_and_tray(host);
        let delay = ctl(Role::Combo(Choice::Delay)).hwnd;
        assert_eq!(combo_items(delay), ["0 ms", "5 ms", "7 ms", "10 ms"]);
        assert_eq!(combo_index(delay), 2);
        assert_eq!(card(), palette_for(ThemeMode::Dark).card_bg);
        assert!(read_window_text(ctl(Role::Mode).hwnd).starts_with("Tiếng Anh"));
        assert_eq!(read_window_text(ctl(Role::Theme).hwnd), "Giao diện sáng");
    });
}

#[test]
fn the_try_field_types_vietnamese_and_a_deleted_macro_comes_back() {
    with_window("MSKeyTestSettingsTry", fixture(), 96, (720, 640), |host| {
        activate(host);
        let field = ctl(Role::Try).hwnd;
        assert!(!super::try_field::is_active(host as usize));
        focus(host, field);
        assert!(super::try_field::is_active(host as usize));
        for key in "vieejt ".chars() {
            unsafe { SendMessageW(field, WM_CHAR, key as WPARAM, 0) };
        }
        assert_eq!(read_window_text(field), "việt ");
        for key in "vn ".chars() {
            unsafe { SendMessageW(field, WM_CHAR, key as WPARAM, 0) };
        }
        assert_eq!(read_window_text(field), "việt Việt Nam ");

        open_page(host, Page::Macros);
        assert!(!super::try_field::is_active(host as usize));
        assert!(placed(Role::MacroDelete(1)) && !placed(Role::Button(Cmd::UndoMacroDelete)));
        click(host, Role::MacroDelete(0));
        assert_eq!(config().macros.iter().map(|entry| entry.shortcut.as_str()).collect::<Vec<_>>(), ["dc"]);
        assert!(placed(Role::Button(Cmd::UndoMacroDelete)) && !placed(Role::MacroDelete(1)));
        assert_eq!(focused_role(), Some(Role::Button(Cmd::UndoMacroDelete)));
        click(host, Role::Button(Cmd::UndoMacroDelete));
        assert_eq!(config().macros, fixture().macros);
        assert!(!placed(Role::Button(Cmd::UndoMacroDelete)));
    });
}

fn shoot_pages(host: HWND, theme: ThemeMode, tag: &str) {
    let pal = palette_for(theme);
    let (width, height) = client_size(host);
    for page in Page::ALL {
        open_page(host, page);
        let mut shot = capture(host);
        let to_rgb = |color: u32| (color as u8, (color >> 8) as u8, (color >> 16) as u8);
        assert_eq!(shot.rgb_at(3, height - 3), to_rgb(pal.nav_bg), "{page:?} {tag}");
        assert_eq!(shot.rgb_at(width - 3, 3), to_rgb(pal.window_bg), "{page:?} {tag}");
        let name = format!("{page:?}").to_lowercase();
        save(&mut shot, &format!("{name}-{tag}"));
        let overflow = with_view(|view| view.plan.height - height).unwrap();
        if overflow > 0 {
            super::scroll_to(host, overflow);
            let mut shot = capture(host);
            save(&mut shot, &format!("{name}-{tag}-end"));
        }
    }
}

#[test]
fn every_page_renders_in_both_themes_and_at_every_size() {
    for (theme, theme_tag) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
        for (dpi, size, size_tag) in [(96, super::DESIGN_SIZE, "100"), (144, super::DESIGN_SIZE, "150"), (96, super::MIN_SIZE, "small")] {
            let cfg = Config { theme, ..fixture() };
            let tag = format!("{theme_tag}-{size_tag}");
            with_window("MSKeyTestSettingsRender", cfg, dpi, scaled(size, dpi), move |host| {
                assert_eq!(unsafe { IsWindowVisible(host) }, 0);
                shoot_pages(host, theme, &tag);
                assert_eq!(unsafe { IsWindowVisible(host) }, 0);
                assert!(unsafe { GetFocus() }.is_null());
            });
        }
    }
}
