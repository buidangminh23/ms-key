use std::cell::{Cell, RefCell};
use std::convert::Infallible;
use std::path::Path;
use std::ptr;

use mskey_core::{Charset, InputMethod};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetLastActivePopup, GetMessageW, ICON_BIG, ICON_SMALL, IDYES, IsChild, IsDialogMessageW, KillTimer, MB_DEFBUTTON2,
    MB_ICONQUESTION, MB_YESNO, MSG, MSGFLT_ALLOW, MessageBoxW, PostQuitMessage, RegisterClassExW, SW_HIDE,
    SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetTimer, SetWindowPos,
    ShowWindow, TranslateMessage, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_DESTROY, WM_ENDSESSION,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MBUTTONUP, WM_RBUTTONUP, WM_SETICON, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW,
    WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW,
};

use crate::dialog_convert::show_converter_dialog;
use crate::dialog_helpers::{repaint_open_dialogs, retheme_open_dialogs, scale_px, window_dpi};
use crate::dialogs::show_macro_dialog;
use crate::platform::{save_config, sync_startup_setting_in_background, to_wide};
use crate::settings::model::{Choice, Page};
use crate::settings::{self, DESIGN_SIZE, Options};
use crate::state::{
    WM_APP_CONVERT_SELECTION, WM_APP_OPEN_CONVERT, WM_APP_OPEN_MAIN, WM_APP_SYNC_UI, WM_APP_TOGGLE_VE, WM_APP_TRAY,
    WM_APP_UPDATE_CARET_OSD, WM_APP_UPDATE_RESULT, with_state,
};
use crate::theme::arrow_cursor;
use crate::tray::{
    ID_TRAY_ADD_LAST_ESC, ID_TRAY_CHARSET_COMP, ID_TRAY_CHARSET_TCVN, ID_TRAY_CHARSET_UNI, ID_TRAY_CHARSET_VNI,
    ID_TRAY_CHECK_UPDATE, ID_TRAY_CONVERT, ID_TRAY_CONVERT_SELECTION, ID_TRAY_EXIT, ID_TRAY_EXTRAS, ID_TRAY_MACROS,
    ID_TRAY_PROFILE_BASE, ID_TRAY_PROFILE_MAX, ID_TRAY_QUICK_TELEX, ID_TRAY_SHOW, ID_TRAY_SHOW_OSD,
    ID_TRAY_TOGGLE_VE, ID_TRAY_TRACE_SAVE, ID_TRAY_TRACE_TOGGLE, ID_TRAY_TRY_TYPING, ID_TRAY_TYPE_CUSTOM,
    ID_TRAY_TYPE_SIMPLE, ID_TRAY_TYPE_TELEX, ID_TRAY_TYPE_VIQR, ID_TRAY_TYPE_VNI, ID_TRAY_USER_DICT, TrayController,
    show_tray_menu,
};
use crate::ui_actions::{dump_layout_report, edit_config, rebuild_config, restored_defaults, show_reloaded_config};
use crate::ui_sync::{WM_SYNC_FILE_READ, finish_sync_adoption};

pub use crate::ui_sync::{pick_sync_file, use_sync_file};

const MAIN_STYLE: u32 = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
const TRAY_RETRY_TIMER: usize = 93;
const TRAY_RETRY_MS: u32 = 3000;
pub const DEFERRED_TIMER: usize = 94;
pub const DEFERRED_MS: u32 = 250;
const RESTORE_DEFAULTS_PROMPT: &str =
    "Đặt lại mọi tùy chọn về mặc định?\n\nBảng gõ tắt, từ điển cá nhân, hồ sơ và tệp đồng bộ được giữ nguyên.";

thread_local! {
    static SKIP_TRAY_CLICK: Cell<bool> = const { Cell::new(false) };
    static UPDATE_RESULT_WAITING: Cell<bool> = const { Cell::new(false) };
    static TRAY: RefCell<Option<TrayController>> = const { RefCell::new(None) };
}

pub fn create_and_run_main(show_initially: bool, verify_smoke_path: Option<&str>) {
    let hinst = unsafe { GetModuleHandleW(ptr::null()) };
    let cname = to_wide("MSKeyMainWindow");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(main_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: crate::tray::app_icon(32),
        hCursor: arrow_cursor(),
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: cname.as_ptr(),
        hIconSm: crate::tray::app_icon(16),
    };
    unsafe {
        RegisterClassExW(&wc);
    }
    let title = to_wide("MS Key");
    let hwnd = unsafe {
        CreateWindowExW(
            0, cname.as_ptr(), title.as_ptr(), MAIN_STYLE, 0, 0, DESIGN_SIZE.0, DESIGN_SIZE.1, ptr::null_mut(),
            ptr::null_mut(), hinst, ptr::null(),
        )
    };
    with_state(|st| st.main_hwnd = hwnd as usize);

    if let Some(smoke_out) = verify_smoke_path {
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
        }
        dump_layout_report(hwnd, Path::new(smoke_out));
        unsafe {
            DestroyWindow(hwnd);
        }
        return;
    }

    if show_initially {
        show_and_focus(hwnd);
    }

    if with_state(|st| st.engine.config().check_updates_on_start) {
        crate::update_win::check_for_updates_async(hwnd, true);
    }

    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            if settings::pre_translate(hwnd, &msg) {
                continue;
            }
            let inside = msg.hwnd == hwnd || IsChild(hwnd, msg.hwnd) != 0;
            if !inside || IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

fn show_and_focus(hwnd: HWND) {
    unsafe {
        ShowWindow(hwnd, SW_RESTORE);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(open_modal(hwnd).unwrap_or(hwnd));
    }
}

fn place_window(hwnd: HWND, dpi: i32) {
    let mut rc = RECT { left: 0, top: 0, right: scale_px(DESIGN_SIZE.0, dpi), bottom: scale_px(DESIGN_SIZE.1, dpi) };
    unsafe {
        AdjustWindowRectExForDpi(&mut rc, MAIN_STYLE, 0, 0, dpi as u32);
    }
    let spot = crate::ui_osd::monitor_spot(POINT { x: 0, y: 0 }, hwnd);
    let (w, h) = spot.fit(rc.right - rc.left, rc.bottom - rc.top);
    let (x, y) = spot.center(w, h);
    unsafe {
        SetWindowPos(hwnd, ptr::null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

fn on_main_create(hwnd: HWND) {
    unsafe {
        for message in [WM_APP_OPEN_MAIN, crate::tray::taskbar_created_message()] {
            ChangeWindowMessageFilterEx(hwnd, message, MSGFLT_ALLOW, ptr::null_mut());
        }
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, crate::tray::app_icon(32) as LPARAM);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, crate::tray::app_icon(16) as LPARAM);
    }
    place_window(hwnd, window_dpi(hwnd));
    settings::create(hwnd, Options::default());
    TRAY.with(|tray| *tray.borrow_mut() = Some(TrayController::new(hwnd)));
    update_tray(hwnd);
    let (ve, show_caret) = with_state(|st| (st.effective_vietnamese(), st.engine.config().show_caret_osd));
    if show_caret {
        crate::ui_osd::update_caret_osd(ve);
    }
}

fn with_tray<R>(f: impl FnOnce(&mut TrayController) -> R) -> Option<R> {
    TRAY.with(|tray| tray.try_borrow_mut().ok()?.as_mut().map(f))
}

fn update_tray(hwnd: HWND) {
    let effective_vi = with_state(|st| st.effective_vietnamese());
    let Some((msg, nid, _)) = with_tray(|tray| tray.prepare_update(effective_vi)) else {
        return;
    };
    let delivered = crate::tray::deliver_tray_update(msg, &nid);
    with_tray(|tray| if delivered { tray.mark_installed() } else { tray.mark_missing() });
    unsafe {
        if delivered {
            KillTimer(hwnd, TRAY_RETRY_TIMER);
        } else {
            SetTimer(hwnd, TRAY_RETRY_TIMER, TRAY_RETRY_MS, None);
        }
    }
}

pub fn refresh_ui_and_tray(hwnd: HWND) {
    settings::refresh(hwnd);
    update_tray(hwnd);
}

unsafe extern "system" fn main_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == crate::tray::taskbar_created_message() {
        with_tray(TrayController::mark_missing);
        refresh_ui_and_tray(hwnd);
        return 0;
    }
    if let Some(result) = settings::handle_message(hwnd, msg, wparam, lparam) {
        return result;
    }
    match msg {
        WM_CREATE => on_main_create(hwnd),
        WM_TIMER if wparam == TRAY_RETRY_TIMER => update_tray(hwnd),
        WM_TIMER if wparam == DEFERRED_TIMER => {
            if open_modal(hwnd).is_none() {
                unsafe { KillTimer(hwnd, DEFERRED_TIMER) };
                if UPDATE_RESULT_WAITING.take() {
                    crate::update_win::handle_update_result_message(hwnd);
                }
                finish_sync_adoption(hwnd);
            }
        }
        WM_COMMAND if lparam == 0 => handle_command(hwnd, wparam & 0xFFFF),
        WM_APP_TRAY => handle_tray_event(hwnd, lparam as u32),
        WM_APP_SYNC_UI => refresh_ui_and_tray(hwnd),
        crate::state::WM_APP_SAVE_CONFIG => save_config(),
        crate::state::WM_APP_CONFIG_RELOADED => show_reloaded_config(hwnd),
        crate::state::WM_APP_CONVERT_CLIPBOARD => {
            let charset = with_state(|st| st.engine.config().charset);
            crate::hook_send::convert_clipboard_now(charset);
        }
        WM_APP_TOGGLE_VE => toggle_ve_and_refresh(hwnd),
        WM_APP_OPEN_MAIN => show_and_focus(hwnd),
        WM_APP_OPEN_CONVERT => handle_command(hwnd, ID_TRAY_CONVERT),
        crate::state::WM_APP_SHOW_OSD => crate::ui_osd::show_switch_osd(wparam != 0),
        WM_APP_CONVERT_SELECTION => crate::ui_popup::handle_convert_selection(hwnd, wparam as HWND),
        crate::ui_popup::WM_SELECTION_COPIED => crate::ui_popup::show_copied_selection(),
        WM_SYNC_FILE_READ => finish_sync_adoption(hwnd),
        WM_APP_UPDATE_CARET_OSD => crate::ui_osd::update_caret_osd(wparam != 0),
        WM_APP_UPDATE_RESULT => {
            if open_modal(hwnd).is_some() {
                UPDATE_RESULT_WAITING.set(true);
                unsafe { SetTimer(hwnd, DEFERRED_TIMER, DEFERRED_MS, None) };
            } else {
                crate::update_win::handle_update_result_message(hwnd);
            }
        }
        WM_SETTINGCHANGE => {
            retheme_open_dialogs(hwnd);
            refresh_ui_and_tray(hwnd);
        }
        WM_CLOSE => unsafe {
            ShowWindow(hwnd, SW_HIDE);
        },
        WM_ENDSESSION => {
            if wparam != 0 {
                crate::platform::finish_config_writes();
            }
        }
        WM_DESTROY => {
            if let Some(mut tray) = TRAY.with(|tray| tray.try_borrow_mut().ok().and_then(|mut tray| tray.take())) {
                tray.remove();
            }
            settings::destroy(hwnd);
            unsafe { PostQuitMessage(0) };
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    0
}

fn handle_tray_event(hwnd: HWND, event: u32) {
    match event {
        WM_LBUTTONUP => {
            if !SKIP_TRAY_CLICK.replace(false) {
                toggle_ve_and_refresh(hwnd);
            }
        }
        WM_LBUTTONDBLCLK => {
            SKIP_TRAY_CLICK.set(true);
            crate::ui_osd::hide_switch_osd();
            let current = with_state(|st| st.engine.config().vietnamese_enabled);
            set_ve_and_refresh(hwnd, !current, false);
            show_and_focus(hwnd);
        }
        WM_MBUTTONUP => toggle_ve_and_refresh(hwnd),
        WM_RBUTTONUP => {
            let (ve, cs, m) = with_state(|st| {
                let c = st.engine.config();
                (st.effective_vietnamese(), c.charset, c.input_method)
            });
            show_tray_menu(hwnd, ve, cs, m);
        }
        _ => {}
    }
}

pub fn open_modal(hwnd: HWND) -> Option<HWND> {
    (unsafe { IsWindowEnabled(hwnd) } == 0).then(|| unsafe { GetLastActivePopup(hwnd) })
}

fn opens_a_dialog(id: usize) -> bool {
    matches!(
        id,
        ID_TRAY_MACROS
            | ID_TRAY_CONVERT
            | ID_TRAY_TRY_TYPING
            | ID_TRAY_EXTRAS
            | ID_TRAY_USER_DICT
            | ID_TRAY_TRACE_TOGGLE
            | ID_TRAY_TRACE_SAVE
    )
}

pub fn confirm(owner: HWND, body: &str) -> bool {
    let (title, body) = (to_wide("MS Key"), to_wide(body));
    let flags = MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2;
    unsafe { MessageBoxW(owner, body.as_ptr(), title.as_ptr(), flags) == IDYES }
}

pub fn restore_defaults(hwnd: HWND) {
    if confirm(hwnd, RESTORE_DEFAULTS_PROMPT) {
        let Ok(defaults) = rebuild_config(|current| Ok::<_, Infallible>(restored_defaults(current)));
        sync_startup_setting_in_background(defaults.auto_start, defaults.run_as_admin);
    }
}

fn toggle_ve_and_refresh(hwnd: HWND) {
    let next = with_state(|st| !st.engine.config().vietnamese_enabled);
    set_ve_and_refresh(hwnd, next, true);
}

fn set_ve_and_refresh(hwnd: HWND, next: bool, announce: bool) {
    let (cfg, eff) = with_state(|st| {
        st.set_user_vietnamese(next);
        (st.engine.config().clone(), st.effective_vietnamese())
    });
    save_config();
    let (beep, osd) = (cfg.beep_on_switch && announce, cfg.show_switch_osd && announce);
    if beep {
        crate::platform::play_switch_beep();
    }
    if osd {
        crate::ui_osd::show_switch_osd(next);
    }
    crate::ui_osd::update_caret_osd(eff);
    refresh_ui_and_tray(hwnd);
}

fn blocked_by_open_dialog(hwnd: HWND, id: usize) -> bool {
    let blocker = open_modal(hwnd).filter(|_| opens_a_dialog(id));
    if let Some(modal) = blocker {
        unsafe { SetForegroundWindow(modal) };
    }
    blocker.is_some()
}

fn handle_command(hwnd: HWND, id: usize) {
    if blocked_by_open_dialog(hwnd, id) {
        return;
    }
    match id {
        ID_TRAY_EXIT => unsafe {
            DestroyWindow(hwnd);
        },
        ID_TRAY_SHOW => show_and_focus(hwnd),
        ID_TRAY_TOGGLE_VE => toggle_ve_and_refresh(hwnd),
        ID_TRAY_MACROS => {
            show_macro_dialog(hwnd);
            refresh_ui_and_tray(hwnd);
        }
        ID_TRAY_CONVERT => show_converter_dialog(hwnd),
        ID_TRAY_CONVERT_SELECTION => {
            let target = with_state(|st| st.last_typing_hwnd as HWND);
            if target.is_null() {
                crate::platform::play_switch_beep();
                return;
            }
            unsafe {
                SetForegroundWindow(target);
            }
            crate::ui_popup::handle_convert_selection(hwnd, target);
        }
        ID_TRAY_ADD_LAST_ESC => {
            let word = with_state(|st| st.engine.last_word_for_dict());
            if let Some(w) = word {
                crate::ui_extras::add_word_to_user_dict(&w);
                crate::ui_extras::refresh_open_dict();
                refresh_ui_and_tray(hwnd);
            }
        }
        ID_TRAY_TRY_TYPING => {
            show_and_focus(hwnd);
            settings::focus_try_field(hwnd);
        }
        ID_TRAY_EXTRAS => {
            show_and_focus(hwnd);
            settings::open_page(hwnd, Page::System);
        }
        ID_TRAY_USER_DICT => {
            crate::ui_extras::show_user_dict_dialog(hwnd);
            refresh_ui_and_tray(hwnd);
        }
        ID_TRAY_CHECK_UPDATE => crate::update_win::check_for_updates_async(hwnd, false),
        ID_TRAY_TRACE_TOGGLE => crate::trace_win::toggle_from_menu(hwnd),
        ID_TRAY_TRACE_SAVE => crate::trace_win::save_from_menu(hwnd),
        ID_TRAY_QUICK_TELEX | ID_TRAY_SHOW_OSD => {
            edit_config(|cfg| {
                if id == ID_TRAY_QUICK_TELEX {
                    cfg.quick_telex = !cfg.quick_telex;
                } else {
                    cfg.show_switch_osd = !cfg.show_switch_osd;
                }
                true
            });
            repaint_open_dialogs(hwnd);
            refresh_ui_and_tray(hwnd);
        }
        ID_TRAY_CHARSET_UNI..=ID_TRAY_TYPE_CUSTOM => handle_tray_preset(hwnd, id),
        ID_TRAY_PROFILE_BASE..=ID_TRAY_PROFILE_MAX => apply_profile_by_index(hwnd, id - ID_TRAY_PROFILE_BASE),
        _ => {}
    }
}

fn apply_profile_by_index(hwnd: HWND, idx: usize) {
    if edit_config(|cfg| Choice::Profile.select(cfg, idx)).is_some() {
        crate::ui_osd::update_caret_osd(with_state(|st| st.effective_vietnamese()));
        retheme_open_dialogs(hwnd);
        repaint_open_dialogs(hwnd);
        refresh_ui_and_tray(hwnd);
    }
}

fn handle_tray_preset(hwnd: HWND, id: usize) {
    match id {
        ID_TRAY_CHARSET_UNI..=ID_TRAY_CHARSET_COMP => {
            let cs = match id {
                ID_TRAY_CHARSET_TCVN => Charset::Tcvn3,
                ID_TRAY_CHARSET_VNI => Charset::VniWindows,
                ID_TRAY_CHARSET_COMP => Charset::UnicodeComposite,
                _ => Charset::Unicode,
            };
            edit_config(|cfg| {
                cfg.charset = cs;
                true
            });
        }
        ID_TRAY_TYPE_TELEX..=ID_TRAY_TYPE_CUSTOM => {
            let m = match id {
                ID_TRAY_TYPE_VNI => InputMethod::Vni,
                ID_TRAY_TYPE_VIQR => InputMethod::Viqr,
                ID_TRAY_TYPE_SIMPLE => InputMethod::SimpleTelex,
                ID_TRAY_TYPE_CUSTOM => InputMethod::Custom,
                _ => InputMethod::Telex,
            };
            edit_config(|cfg| {
                cfg.input_method = m;
                true
            });
        }
        _ => {}
    }
    refresh_ui_and_tray(hwnd);
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::WS_CAPTION;

    #[test]
    fn commands_that_open_a_dialog_stop_while_one_is_open() {
        crate::dialog_helpers::tests::on_hidden_desktop("MSKeyTestBlockedCommand", || {
            let owner = unsafe {
                CreateWindowExW(
                    0, to_wide("STATIC").as_ptr(), ptr::null(), WS_CAPTION, 0, 0, 10, 10, ptr::null_mut(),
                    ptr::null_mut(), GetModuleHandleW(ptr::null()), ptr::null(),
                )
            };
            assert!(!owner.is_null());
            assert!(!blocked_by_open_dialog(owner, ID_TRAY_MACROS));
            unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow(owner, 0) };
            assert!(blocked_by_open_dialog(owner, ID_TRAY_MACROS));
            assert!(!blocked_by_open_dialog(owner, ID_TRAY_EXIT));
            unsafe { DestroyWindow(owner) };
        });
    }

    #[test]
    fn a_second_dialog_is_blocked_but_exit_and_typing_mode_are_not() {
        for id in [ID_TRAY_MACROS, ID_TRAY_CONVERT, ID_TRAY_EXTRAS, ID_TRAY_USER_DICT, ID_TRAY_TRY_TYPING] {
            assert!(opens_a_dialog(id), "{id}");
        }
        for id in [ID_TRAY_EXIT, ID_TRAY_SHOW, ID_TRAY_TOGGLE_VE, ID_TRAY_CHARSET_UNI, ID_TRAY_PROFILE_BASE] {
            assert!(!opens_a_dialog(id), "{id}");
        }
    }
}
