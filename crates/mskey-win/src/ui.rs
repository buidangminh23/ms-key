use std::cell::Cell;
use std::path::Path;
use std::ptr;
use std::sync::{Mutex, PoisonError};

use mskey_core::{Charset, Config, HotkeyAction, InputMethod};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, MapWindowPoints};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::EM_SETMODIFY;
use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, IsWindowEnabled};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CB_SETITEMHEIGHT, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GW_CHILD, GW_HWNDNEXT, GetDlgCtrlID, GetLastActivePopup, GetMessageW, IDOK, IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_YESNO, MessageBoxW, PostMessageW, GetSystemMetrics, GetWindow, GetWindowRect, ICON_BIG, ICON_SMALL, IsChild, IsDialogMessageW, IsWindowVisible, KillTimer,
    MSGFLT_ALLOW, MSG, PostQuitMessage, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN,
    SPI_GETCLIENTAREAANIMATION, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, SendMessageW, SetForegroundWindow,
    SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateMessage, WM_CLOSE,
    WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_ENDSESSION,
    WM_DPICHANGED, WM_DRAWITEM, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MBUTTONUP, WM_PAINT,
    WM_RBUTTONUP, WM_SETFONT, WM_SETICON, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_CLIPCHILDREN, WS_MINIMIZEBOX, WS_SYSMENU,
};

use crate::dialog_convert::{capture_hotkey_dialog, show_converter_dialog};
use crate::dialog_custom::show_custom_keymap_dialog;
use crate::dialog_helpers::{format_hotkey, read_window_text, repaint_open_dialogs, scale_px, window_dpi, write_window_text};
use crate::dialogs::{prompt_profile_name_dialog, show_macro_dialog};
use crate::platform::{
    is_elevated, relaunch_as_admin, save_config, sync_startup_setting_in_background, to_wide,
};
use crate::state::{
    WM_APP_CONVERT_SELECTION, WM_APP_OPEN_CONVERT, WM_APP_OPEN_MAIN, WM_APP_SYNC_UI,
    WM_APP_TOGGLE_VE, WM_APP_TRAY, WM_APP_UPDATE_CARET_OSD, WM_APP_UPDATE_RESULT, with_state,
};
use crate::theme::{apply_dwm_dark_titlebar, arrow_cursor, create_ui_font, palette_for, resolve_is_dark};
use crate::tray::{
    ID_TRAY_ADD_LAST_ESC, ID_TRAY_CHARSET_COMP, ID_TRAY_CHARSET_TCVN,
    ID_TRAY_CHARSET_UNI, ID_TRAY_CHARSET_VNI, ID_TRAY_CHECK_UPDATE, ID_TRAY_CONVERT,
    ID_TRAY_CONVERT_SELECTION, ID_TRAY_EXIT, ID_TRAY_MACROS, ID_TRAY_PROFILE_BASE,
    ID_TRAY_PROFILE_MAX, ID_TRAY_SHOW, ID_TRAY_TOGGLE_VE, ID_TRAY_TYPE_CUSTOM, ID_TRAY_TYPE_SIMPLE,
    ID_TRAY_TYPE_TELEX, ID_TRAY_TYPE_VIQR, ID_TRAY_TYPE_VNI, TrayController, show_tray_menu,
};
use crate::ui_actions::{
    dump_layout_report, edit_config, import_evkey_tree_via_dialog, open_config_directory,
    replace_config, restored_defaults, startup_differs,
};
use crate::ui_controls::*;
use crate::ui_paint::{
    MainWinData, TRAY_RETRY_TIMER, ctl_color_main, draw_main_item, paint_main_window, rebuild_theme_resources,
    refresh_ui_and_tray, set_main_data, set_tab_redraw, take_main_data,
    update_tray, with_main_data,
};

const MAIN_STYLE: u32 = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
const CBN_SELCHANGE: usize = 1;
const DEFERRED_TIMER: usize = 94;
const DEFERRED_MS: u32 = 250;
const WM_SYNC_FILE_READ: u32 = 0x800D;
const RESTORE_DEFAULTS_PROMPT: &str = "Đặt lại mọi tùy chọn về mặc định?\n\nBảng gõ tắt, từ điển cá nhân, hồ sơ và tệp đồng bộ được giữ nguyên.";

pub fn create_and_run_main(show_initially: bool, verify_smoke_path: Option<&str>) {
    let hinst = unsafe { GetModuleHandleW(ptr::null()) };
    let cname = to_wide("MSKeyMainWindow");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0x0003,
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

    let style = MAIN_STYLE;
    let mut rc = RECT { left: 0, top: 0, right: MAIN_W, bottom: MAIN_H };
    unsafe {
        AdjustWindowRectExForDpi(&mut rc, style, 0, 0, 96);
    }
    let win_w = rc.right - rc.left;
    let win_h = rc.bottom - rc.top;
    let sx = (unsafe { GetSystemMetrics(SM_CXSCREEN) } - win_w) / 2;
    let sy = (unsafe { GetSystemMetrics(SM_CYSCREEN) } - win_h) / 2;
    let title = to_wide(concat!("MS Key ", env!("CARGO_PKG_VERSION")));

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            cname.as_ptr(),
            title.as_ptr(),
            style,
            sx.max(0),
            sy.max(0),
            win_w,
            win_h,
            ptr::null_mut(),
            ptr::null_mut(),
            hinst,
            ptr::null(),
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
            if IsChild(hwnd, msg.hwnd) == 0 || IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

fn show_and_focus(hwnd: HWND) {
    let visible = unsafe { IsWindowVisible(hwnd) } != 0;
    let mut animate: i32 = 0;
    unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut animate as *mut _ as *mut _, 0);
    }
    if !visible && animate != 0 {
        crate::ui_paint::with_main_data_mut(|d| d.reveal_started = Some(std::time::Instant::now()));
        unsafe { SetTimer(hwnd, 92, 16, None) };
    }
    unsafe {
        ShowWindow(hwnd, SW_RESTORE);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(open_modal(hwnd).unwrap_or(hwnd));
    }
}

fn on_main_create(hwnd: HWND) {
    unsafe {
        for message in [WM_APP_OPEN_MAIN, crate::tray::taskbar_created_message()] {
            ChangeWindowMessageFilterEx(hwnd, message, MSGFLT_ALLOW, ptr::null_mut());
        }
    }
    let dpi = window_dpi(hwnd);
    let mut rc = RECT { left: 0, top: 0, right: scale_px(MAIN_W, dpi), bottom: scale_px(MAIN_H, dpi) };
    unsafe {
        AdjustWindowRectExForDpi(
            &mut rc,
            MAIN_STYLE,
            0,
            0,
            dpi as u32,
        );
    }
    let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
    let (x, y) = crate::ui_osd::monitor_spot(POINT { x: 0, y: 0 }, hwnd).center(w, h);
    unsafe {
        SetWindowPos(hwnd, ptr::null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
    let font = create_ui_font(scale_px(14, dpi), false);
    let bold_font = create_ui_font(scale_px(14, dpi), true);
    let title_font = create_ui_font(scale_px(28, dpi), true);
    let mode = with_state(|st| st.engine.config().theme);
    let pal = palette_for(mode);
    apply_dwm_dark_titlebar(hwnd, pal.dark);
    let bg_brush = unsafe { CreateSolidBrush(pal.window_bg) };
    let card_brush = unsafe { CreateSolidBrush(pal.card_bg) };
    let in_brush = unsafe { CreateSolidBrush(pal.input_bg) };
    let mut ctrls = MainUiCtrls::build(hwnd, font, bold_font, title_font, dpi);
    let mut tray = TrayController::new(hwnd);
    let (ve, show_caret) = with_state(|st| (st.effective_vietnamese(), st.engine.config().show_caret_osd));
    tray.update(ve);
    unsafe {
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, crate::tray::app_icon(32) as LPARAM);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, crate::tray::app_icon(16) as LPARAM);
    }
    ctrls.sync_from_state();
    set_main_data(Some(MainWinData {
        font,
        bold_font,
        title_font,
        dpi,
        bg_brush,
        card_brush,
        in_brush,
        pal,
        ctrls,
        tray,
        reveal_started: None,
    }));
    update_tray(hwnd);
    if show_caret {
        crate::ui_osd::update_caret_osd(ve);
    }
}

fn update_window_dpi(hwnd: HWND, dpi: i32, suggested: &RECT) {
    let Some(previous_dpi) = with_main_data(|d| d.dpi) else {
        return;
    };
    if dpi <= 0 || previous_dpi == dpi {
        return;
    }

    let font = create_ui_font(scale_px(14, dpi), false);
    let bold = create_ui_font(scale_px(14, dpi), true);
    let title = create_ui_font(scale_px(28, dpi), true);
    let old_fonts = crate::ui_paint::with_main_data_mut(|d| {
        d.dpi = dpi;
        [
            std::mem::replace(&mut d.font, font),
            std::mem::replace(&mut d.bold_font, bold),
            std::mem::replace(&mut d.title_font, title),
        ]
    }).unwrap_or([ptr::null_mut(); 3]);

    let scale = |v: i32| (v * dpi + previous_dpi / 2) / previous_dpi;
    unsafe {
        SetWindowPos(
            hwnd, ptr::null_mut(), suggested.left, suggested.top,
            suggested.right - suggested.left, suggested.bottom - suggested.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let mut child = GetWindow(hwnd, GW_CHILD);
        while !child.is_null() {
            let mut rc: RECT = std::mem::zeroed();
            GetWindowRect(child, &mut rc);
            MapWindowPoints(ptr::null_mut(), hwnd, &mut rc as *mut RECT as *mut POINT, 2);
            let id = GetDlgCtrlID(child) as usize;
            let child_font = match id {
                IDC_LBL_BRAND => title,
                IDC_LBL_SECTION | IDC_VE_PILL => bold,
                _ => font,
            };
            SendMessageW(child, WM_SETFONT, child_font as WPARAM, 0);
            let combo_height = match id {
                IDC_CHARSET | IDC_METHOD | IDC_MECHANISM | IDC_PROFILE_COMBO => Some(32),
                IDC_HOLD_EN_COMBO | IDC_THEME => Some(28),
                _ => None,
            };
            let height = if let Some(row_height) = combo_height {
                SendMessageW(child, CB_SETITEMHEIGHT, usize::MAX, scale_px(row_height - 6, dpi) as LPARAM);
                SendMessageW(child, CB_SETITEMHEIGHT, 0, scale_px(row_height, dpi) as LPARAM);
                scale_px(220, dpi)
            } else {
                scale(rc.bottom - rc.top)
            };
            SetWindowPos(
                child, ptr::null_mut(), scale(rc.left), scale(rc.top), scale(rc.right - rc.left),
                height, SWP_NOZORDER | SWP_NOACTIVATE,
            );
            child = GetWindow(child, GW_HWNDNEXT);
        }
        for old_font in old_fonts {
            DeleteObject(old_font);
        }
    }
    refresh_ui_and_tray(hwnd);
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == crate::tray::taskbar_created_message() {
        crate::ui_paint::with_main_data_mut(|d| d.tray.mark_missing());
        refresh_ui_and_tray(hwnd);
        return 0;
    }
    match msg {
        WM_CREATE => {
            on_main_create(hwnd);
            0
        }
        WM_PAINT => {
            paint_main_window(hwnd);
            0
        }
        WM_TIMER if wparam == 92 => {
            let done = crate::ui_paint::with_main_data_mut(|d| {
                if d.reveal_started.is_some_and(|start| start.elapsed().as_millis() >= 480) {
                    d.reveal_started = None;
                }
                d.reveal_started.is_none()
            }).unwrap_or(true);
            if done {
                unsafe { KillTimer(hwnd, 92) };
            }
            let dpi = window_dpi(hwnd);
            let rc = RECT { left: scale_px(20, dpi), top: scale_px(12, dpi), right: scale_px(68, dpi), bottom: scale_px(64, dpi) };
            unsafe { windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, &rc, 0) };
            0
        }
        WM_TIMER if wparam == TRAY_RETRY_TIMER => {
            update_tray(hwnd);
            0
        }
        WM_TIMER if wparam == DEFERRED_TIMER => {
            if open_modal(hwnd).is_none() {
                unsafe { KillTimer(hwnd, DEFERRED_TIMER) };
                if UPDATE_RESULT_WAITING.take() {
                    crate::update_win::handle_update_result_message(hwnd);
                }
                finish_sync_adoption(hwnd);
            }
            0
        }
        WM_DRAWITEM => draw_main_item(lparam).unwrap_or(0),
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => ctl_color_main(msg, wparam, lparam).unwrap_or(0),
        WM_COMMAND => {
            handle_command(hwnd, wparam & 0xFFFF, (wparam >> 16) & 0xFFFF);
            0
        }
        WM_APP_TRAY => {
            let ev = lparam as u32;
            if ev == WM_LBUTTONUP {
                if !SKIP_TRAY_CLICK.replace(false) {
                    toggle_ve_and_refresh(hwnd);
                }
            } else if ev == WM_LBUTTONDBLCLK {
                SKIP_TRAY_CLICK.set(true);
                crate::ui_osd::hide_switch_osd();
                let current = with_state(|st| st.engine.config().vietnamese_enabled);
                set_ve_and_refresh(hwnd, !current, false);
                show_and_focus(hwnd);
            } else if ev == WM_MBUTTONUP {
                toggle_ve_and_refresh(hwnd);
            } else if ev == WM_RBUTTONUP {
                let (ve, cs, m) = with_state(|st| {
                    let c = st.engine.config();
                    (st.effective_vietnamese(), c.charset, c.input_method)
                });
                show_tray_menu(hwnd, ve, cs, m);
            }
            0
        }
        WM_APP_SYNC_UI => {
            refresh_ui_and_tray(hwnd);
            0
        }
        crate::state::WM_APP_SAVE_CONFIG => {
            let cfg = with_state(|st| st.engine.config().clone());
            save_config(&cfg);
            0
        }
        crate::state::WM_APP_CONVERT_CLIPBOARD => {
            let charset = with_state(|st| st.engine.config().charset);
            crate::hook_send::convert_clipboard_now(charset);
            0
        }
        WM_APP_TOGGLE_VE => {
            toggle_ve_and_refresh(hwnd);
            0
        }
        WM_APP_OPEN_MAIN => {
            show_and_focus(hwnd);
            0
        }
        WM_APP_OPEN_CONVERT => {
            handle_command(hwnd, ID_TRAY_CONVERT, 0);
            0
        }
        crate::state::WM_APP_SHOW_OSD => {
            crate::ui_osd::show_switch_osd(wparam != 0);
            0
        }
        WM_APP_CONVERT_SELECTION => {
            crate::ui_popup::handle_convert_selection(hwnd, wparam as HWND);
            0
        }
        crate::ui_popup::WM_SELECTION_COPIED => {
            crate::ui_popup::show_copied_selection();
            0
        }
        WM_SYNC_FILE_READ => {
            finish_sync_adoption(hwnd);
            0
        }
        WM_APP_UPDATE_CARET_OSD => {
            crate::ui_osd::update_caret_osd(wparam != 0);
            0
        }
        WM_APP_UPDATE_RESULT => {
            if open_modal(hwnd).is_some() {
                UPDATE_RESULT_WAITING.set(true);
                unsafe { SetTimer(hwnd, DEFERRED_TIMER, DEFERRED_MS, None) };
            } else {
                crate::update_win::handle_update_result_message(hwnd);
            }
            0
        }
        WM_DPICHANGED => {
            if lparam != 0 {
                let suggested = unsafe { &*(lparam as *const RECT) };
                update_window_dpi(hwnd, (wparam & 0xFFFF) as i32, suggested);
            }
            0
        }
        WM_SETTINGCHANGE => {
            let mode = with_state(|st| st.engine.config().theme);
            if with_main_data(|d| d.pal.dark != resolve_is_dark(mode)).unwrap_or(false) {
                rebuild_theme_resources(hwnd);
                refresh_ui_and_tray(hwnd);
            }
            0
        }
        WM_CLOSE => {
            hide_main(hwnd);
            0
        }
        WM_ENDSESSION => {
            if wparam != 0 {
                crate::platform::finish_config_writes();
            }
            0
        }
        WM_DESTROY => {
            if let Some(mut d) = take_main_data() {
                d.tray.remove();
                unsafe {
                    DeleteObject(d.font);
                    DeleteObject(d.bold_font);
                    DeleteObject(d.title_font);
                    DeleteObject(d.bg_brush);
                    DeleteObject(d.card_brush);
                    DeleteObject(d.in_brush);
                }
            }
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

thread_local! {
    static SKIP_TRAY_CLICK: Cell<bool> = const { Cell::new(false) };
    static UPDATE_RESULT_WAITING: Cell<bool> = const { Cell::new(false) };
    static SYNC_REQUEST: Cell<u64> = const { Cell::new(0) };
}

static SYNC_ADOPTION: Mutex<Option<SyncAdoption>> = Mutex::new(None);

struct SyncAdoption {
    request: u64,
    base: Config,
    path: String,
    result: Result<Config, String>,
}

fn open_modal(hwnd: HWND) -> Option<HWND> {
    (unsafe { IsWindowEnabled(hwnd) } == 0).then(|| unsafe { GetLastActivePopup(hwnd) })
}

fn opens_a_dialog(id: usize) -> bool {
    matches!(
        id,
        IDC_BTN_SAVE_PROFILE
            | IDC_BTN_CUSTOM_KEY
            | IDC_BTN_MACRO
            | ID_TRAY_MACROS
            | IDC_BTN_CONVERT
            | ID_TRAY_CONVERT
            | IDC_BTN_TRY_TYPING
            | crate::tray::ID_TRAY_TRY_TYPING
            | IDC_BTN_EXTRAS
            | crate::tray::ID_TRAY_EXTRAS
            | IDC_BTN_USER_DICT
            | crate::tray::ID_TRAY_USER_DICT
            | crate::tray::ID_TRAY_TRACE_TOGGLE
            | crate::tray::ID_TRAY_TRACE_SAVE
            | IDC_BTN_BROWSE_SYNC
            | IDC_BTN_CAP_SWITCH
            | IDC_BTN_CAP_CONV
            | IDC_BTN_CAP_UNDO
            | IDC_BTN_CAP_CONV_SEL
            | IDC_BTN_IMPORT_TREE
            | IDC_BTN_OPEN_CFG_DIR
            | IDC_BTN_DEFAULT
            | IDC_BTN_SAVE
    )
}

fn hide_main(hwnd: HWND) {
    let current = with_state(|st| st.engine.config().sync_config_path.clone());
    show_sync_path(&current);
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
    }
}

fn show_sync_path(path: &str) {
    if let Some(edit) = with_main_data(|d| d.ctrls.edit_sync_path) {
        write_window_text(edit, path);
        unsafe {
            SendMessageW(edit, EM_SETMODIFY, 0, 0);
        }
    }
}

fn confirm(owner: HWND, body: &str) -> bool {
    let (title, body) = (to_wide("MS Key"), to_wide(body));
    let flags = MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2;
    unsafe { MessageBoxW(owner, body.as_ptr(), title.as_ptr(), flags) == IDYES }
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
    save_config(&cfg);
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

fn handle_command(hwnd: HWND, id: usize, code: usize) {
    if blocked_by_open_dialog(hwnd, id) {
        return;
    }
    match id {
        IDC_TAB_BASIC => set_tab_redraw(hwnd, 0),
        IDC_TAB_HOTKEY => set_tab_redraw(hwnd, 1),
        IDC_TAB_SYSTEM => set_tab_redraw(hwnd, 2),
        IDC_BTN_CLOSE => hide_main(hwnd),
        IDC_BTN_EXIT | ID_TRAY_EXIT => unsafe {
            DestroyWindow(hwnd);
        },
        ID_TRAY_SHOW => show_and_focus(hwnd),
        IDC_VE_PILL | ID_TRAY_TOGGLE_VE => toggle_ve_and_refresh(hwnd),
        IDC_BTN_SAVE_PROFILE => {
            let current = with_state(|st| st.engine.config().active_profile.clone());
            if let Some(name) = prompt_profile_name_dialog(hwnd, &current) {
                edit_config(|cfg| {
                    cfg.save_current_as_profile(&name);
                    true
                });
                refresh_ui_and_tray(hwnd);
            }
        }
        IDC_BTN_CUSTOM_KEY => {
            show_custom_keymap_dialog(hwnd);
            refresh_ui_and_tray(hwnd);
        }
        IDC_BTN_MACRO | ID_TRAY_MACROS => show_macro_dialog(hwnd),
        IDC_BTN_CONVERT | ID_TRAY_CONVERT => show_converter_dialog(hwnd),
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
        IDC_BTN_TRY_TYPING | crate::tray::ID_TRAY_TRY_TYPING => crate::ui_extras::show_typing_preview(hwnd),
        IDC_BTN_EXTRAS | crate::tray::ID_TRAY_EXTRAS => {
            crate::ui_extras::show_extras_dialog(hwnd);
            crate::ui_osd::update_caret_osd(with_state(|st| st.effective_vietnamese()));
            refresh_ui_and_tray(hwnd);
        }
        IDC_BTN_USER_DICT | crate::tray::ID_TRAY_USER_DICT => {
            crate::ui_extras::show_user_dict_dialog(hwnd);
        }
        IDC_BTN_CHECK_UPDATE | ID_TRAY_CHECK_UPDATE => {
            crate::update_win::check_for_updates_async(hwnd, false);
        }
        crate::tray::ID_TRAY_TRACE_TOGGLE => crate::trace_win::toggle_from_menu(hwnd),
        crate::tray::ID_TRAY_TRACE_SAVE => crate::trace_win::save_from_menu(hwnd),
        IDC_BTN_BROWSE_SYNC => {
            let current = with_state(|st| st.engine.config().sync_config_path.clone());
            if let Some(path) = crate::platform_extra::browse_sync_file_dialog(hwnd, &current) {
                pick_sync_file(&path.to_string_lossy(), |picked| use_sync_file(hwnd, picked));
            }
        }
        crate::tray::ID_TRAY_QUICK_TELEX | crate::tray::ID_TRAY_SHOW_OSD => {
            edit_config(|cfg| {
                if id == crate::tray::ID_TRAY_QUICK_TELEX {
                    cfg.quick_telex = !cfg.quick_telex;
                } else {
                    cfg.show_switch_osd = !cfg.show_switch_osd;
                }
                true
            });
            repaint_open_dialogs(hwnd);
            refresh_ui_and_tray(hwnd);
        }
        IDC_BTN_CAP_SWITCH | IDC_BTN_CAP_CONV | IDC_BTN_CAP_UNDO | IDC_BTN_CAP_CONV_SEL => {
            handle_capture_hotkey(hwnd, id);
        }
        IDC_BTN_IMPORT_TREE => import_evkey_tree_via_dialog(hwnd),
        IDC_BTN_OPEN_CFG_DIR => open_config_directory(hwnd),
        IDC_BTN_RELAUNCH_ADMIN => {
            if !is_elevated() && relaunch_as_admin(true) {
                unsafe {
                    DestroyWindow(hwnd);
                }
            }
        }
        IDC_BTN_DEFAULT => {
            if confirm(hwnd, RESTORE_DEFAULTS_PROMPT) {
                let defaults = with_state(|st| restored_defaults(st.engine.config()));
                sync_startup_setting_in_background(defaults.auto_start, defaults.run_as_admin);
                replace_config(defaults);
            }
        }
        IDC_BTN_SAVE => {
            adopt_typed_sync_path(hwnd);
            let (cfg, eff) = with_state(|st| (st.engine.config().clone(), st.effective_vietnamese()));
            save_config(&cfg);
            sync_startup_setting_in_background(cfg.auto_start, cfg.run_as_admin);
            crate::ui_osd::update_caret_osd(eff);
            refresh_ui_and_tray(hwnd);
        }
        id if id == IDOK as usize => {
            let editing_path = with_main_data(|d| d.ctrls.edit_sync_path)
                .is_some_and(|edit| unsafe { GetFocus() } == edit);
            if editing_path {
                adopt_typed_sync_path(hwnd);
            }
        }
        ID_TRAY_CHARSET_UNI..=ID_TRAY_TYPE_CUSTOM => handle_tray_preset(hwnd, id),
        ID_TRAY_PROFILE_BASE..=ID_TRAY_PROFILE_MAX => apply_profile_by_index(hwnd, id - ID_TRAY_PROFILE_BASE),
        _ => handle_control_change(hwnd, id, code),
    }
}

fn adopt_typed_sync_path(hwnd: HWND) {
    if let Some(typed) = with_main_data(|d| read_window_text(d.ctrls.edit_sync_path)) {
        use_sync_file(hwnd, &typed);
    }
}

fn pick_sync_file(path: &str, adopt: impl FnOnce(&str)) {
    show_sync_path(path);
    adopt(path);
}

fn new_sync_path(configured: &str, typed: &str) -> Result<Option<String>, String> {
    if typed.trim() == configured.trim() {
        return Ok(None);
    }
    let path = checked_sync_path(typed)?;
    Ok((path != configured.trim()).then_some(path))
}

fn checked_sync_path(typed: &str) -> Result<String, String> {
    let path = typed.trim().trim_matches('"').trim();
    if path.is_empty() {
        return Ok(String::new());
    }
    let parsed = Path::new(path);
    if !parsed.is_absolute() || parsed.file_name().is_none() || path.ends_with(['\\', '/']) {
        return Err("Hãy nhập đường dẫn đầy đủ tới tệp, ví dụ D:\\Dropbox\\mskey.json.".to_string());
    }
    Ok(path.to_string())
}

fn read_sync_file(base: &Config, path: &str) -> Result<Config, String> {
    if let Some(parent) = Path::new(path).parent()
        && !parent.is_dir()
    {
        return Err(format!("Không mở được thư mục {}.", parent.display()));
    }
    crate::platform::adopt_sync_file(base, path)
}

fn warn_sync_file(hwnd: HWND, reason: &str) {
    crate::trace_win::warn(hwnd, &format!("Không dùng được tệp đồng bộ, tệp được giữ nguyên.\n\n{reason}"));
}

fn use_sync_file(hwnd: HWND, typed: &str) {
    let base = with_state(|st| st.engine.config().clone());
    let path = match new_sync_path(&base.sync_config_path, typed) {
        Ok(path) => path,
        Err(reason) => {
            warn_sync_file(hwnd, &reason);
            return;
        }
    };
    let request = SYNC_REQUEST.get() + 1;
    SYNC_REQUEST.set(request);
    let Some(path) = path else {
        show_sync_path(&base.sync_config_path);
        return;
    };
    let window = hwnd as usize;
    let notify = move || {
        if unsafe { PostMessageW(window as HWND, WM_SYNC_FILE_READ, 0, 0) } == 0 {
            crate::crash::log_error("cannot hand the sync file to the window");
        }
    };
    if let Err(err) = spawn_sync_read(request, base, path, read_sync_file, notify) {
        crate::crash::log_error(&format!("cannot read the sync file: {err}"));
        warn_sync_file(hwnd, &err.to_string());
    }
}

fn spawn_sync_read(
    request: u64,
    base: Config,
    path: String,
    read: impl FnOnce(&Config, &str) -> Result<Config, String> + Send + 'static,
    notify: impl FnOnce() + Send + 'static,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("mskey-sync-adopt".into())
        .spawn(move || {
            let result = read(&base, &path);
            store_adoption(&SYNC_ADOPTION, SyncAdoption { request, base, path, result });
            notify();
        })
        .map(drop)
}

fn store_adoption(slot: &Mutex<Option<SyncAdoption>>, next: SyncAdoption) {
    let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.as_ref().is_none_or(|waiting| waiting.request < next.request) {
        *slot = Some(next);
    }
}

fn finish_sync_adoption(hwnd: HWND) {
    if open_modal(hwnd).is_some() {
        unsafe { SetTimer(hwnd, DEFERRED_TIMER, DEFERRED_MS, None) };
        return;
    }
    let adoption = SYNC_ADOPTION.lock().unwrap_or_else(PoisonError::into_inner).take();
    let Some(adoption) = adoption.filter(|done| done.request == SYNC_REQUEST.get()) else {
        return;
    };
    let current = with_state(|st| st.engine.config().clone());
    let typed = with_main_data(|d| read_window_text(d.ctrls.edit_sync_path)).unwrap_or_default();
    let untouched = checked_sync_path(&typed).is_ok_and(|typed| typed == adoption.path);
    match adoption.result {
        Ok(_) if current != adoption.base => use_sync_file(hwnd, &adoption.path),
        Ok(next) => {
            replace_config(next);
            if untouched {
                show_sync_path(&adoption.path);
            }
        }
        Err(reason) => {
            if untouched {
                show_sync_path(&current.sync_config_path);
            }
            warn_sync_file(hwnd, &reason);
        }
    }
}

fn apply_profile_by_index(hwnd: HWND, idx: usize) {
    if edit_config(|cfg| MainUiCtrls::apply_combo_selection(IDC_PROFILE_COMBO, idx, cfg)).is_some() {
        rebuild_theme_resources(hwnd);
        crate::ui_osd::update_caret_osd(with_state(|st| st.effective_vietnamese()));
        repaint_open_dialogs(hwnd);
        refresh_ui_and_tray(hwnd);
    }
}

fn handle_capture_hotkey(hwnd: HWND, id: usize) {
    let cur = with_state(|st| {
        let c = st.engine.config();
        match id {
            IDC_BTN_CAP_SWITCH => c.custom_switch_hotkey,
            IDC_BTN_CAP_UNDO => c.undo_last_word_hotkey,
            IDC_BTN_CAP_CONV_SEL => c.convert_selection_hotkey,
            _ => c.clipboard_convert_hotkey,
        }
    });
    if let Some(combo) = capture_hotkey_dialog(hwnd, cur) {
        let action = match id {
            IDC_BTN_CAP_SWITCH => HotkeyAction::SwitchLanguage,
            IDC_BTN_CAP_UNDO => HotkeyAction::UndoLastWord,
            IDC_BTN_CAP_CONV_SEL => HotkeyAction::ConvertSelection,
            _ => HotkeyAction::ClipboardConvert,
        };
        let refusal = with_state(|st| {
            st.engine.config().hotkey_refusal(action, combo, &format_hotkey(combo))
        });
        if let Some(reason) = refusal {
            crate::trace_win::warn(hwnd, &reason);
            return;
        }
        edit_config(|cfg| {
            match id {
                IDC_BTN_CAP_SWITCH => {
                    cfg.custom_switch_hotkey = combo;
                    cfg.switch_preset = mskey_core::SwitchPreset::Custom;
                }
                IDC_BTN_CAP_UNDO => cfg.undo_last_word_hotkey = combo,
                IDC_BTN_CAP_CONV_SEL => cfg.convert_selection_hotkey = combo,
                _ => cfg.clipboard_convert_hotkey = combo,
            }
            true
        });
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

#[derive(Debug, Default, PartialEq, Eq)]
struct ControlEffect {
    theme: bool,
    caret: bool,
    startup: bool,
}

fn change_setting(id: usize, combo_sel: Option<usize>, cfg: &mut Config) -> Option<ControlEffect> {
    let before = cfg.clone();
    let changed = match combo_sel {
        Some(idx) => MainUiCtrls::apply_combo_selection(id, idx, cfg),
        None => MainUiCtrls::toggle_setting_id(id, cfg),
    };
    changed.then(|| ControlEffect {
        theme: matches!(id, IDC_THEME | IDC_PROFILE_COMBO),
        caret: matches!(id, IDC_CHK_CARET_OSD | IDC_PROFILE_COMBO),
        startup: startup_differs(&before, cfg),
    })
}

fn commit_control_change(
    id: usize,
    combo_sel: Option<usize>,
    edit: impl FnOnce(&mut dyn FnMut(&mut Config) -> bool) -> Option<Config>,
    sync_startup: impl FnOnce(bool, bool),
) -> Option<ControlEffect> {
    let mut effect = None;
    let cfg = edit(&mut |cfg| {
        effect = change_setting(id, combo_sel, cfg);
        effect.is_some()
    })?;
    if effect.as_ref()?.startup {
        sync_startup(cfg.auto_start, cfg.run_as_admin);
    }
    effect
}

fn handle_control_change(hwnd: HWND, id: usize, code: usize) {
    let combo_sel = if code == CBN_SELCHANGE {
        with_main_data(|d| d.ctrls.combo_for_id(id))
            .flatten()
            .map(crate::dialog_helpers::combo_index)
    } else {
        None
    };
    let committed = commit_control_change(
        id,
        combo_sel,
        |change| edit_config(change),
        sync_startup_setting_in_background,
    );
    let Some(effect) = committed else {
        return;
    };
    if effect.theme {
        rebuild_theme_resources(hwnd);
    }
    if effect.caret {
        crate::ui_osd::update_caret_osd(with_state(|st| st.effective_vietnamese()));
    }
    refresh_ui_and_tray(hwnd);
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Controls::EM_GETMODIFY;
    use windows_sys::Win32::UI::WindowsAndMessaging::HWND_MESSAGE;

    #[test]
    fn startup_checkboxes_reach_windows_without_pressing_save() {
        for id in [IDC_CHK_AUTOSTART, IDC_CHK_ADMIN] {
            let effect = change_setting(id, None, &mut Config::default());
            assert_eq!(effect, Some(ControlEffect { startup: true, ..ControlEffect::default() }));
        }
        let effect = change_setting(IDC_CHK_BEEP, None, &mut Config::default());
        assert_eq!(effect, Some(ControlEffect::default()));
        assert_eq!(change_setting(IDC_EDIT_SYNC_PATH, None, &mut Config::default()), None);
    }

    #[test]
    fn a_startup_checkbox_updates_windows_with_the_new_values() {
        let press = |id| {
            let mut cfg = Config { auto_start: false, run_as_admin: false, ..Config::default() };
            let mut synced = None;
            let edit = |change: &mut dyn FnMut(&mut Config) -> bool| change(&mut cfg).then(|| cfg.clone());
            let effect = commit_control_change(id, None, edit, |auto_start, as_admin| synced = Some((auto_start, as_admin)));
            assert_eq!(effect.is_some(), id != IDC_EDIT_SYNC_PATH);
            synced
        };
        assert_eq!(press(IDC_CHK_AUTOSTART), Some((true, false)));
        assert_eq!(press(IDC_CHK_ADMIN).map(|(_, as_admin)| as_admin), Some(true));
        assert_eq!(press(IDC_CHK_BEEP), None);
        assert_eq!(press(IDC_EDIT_SYNC_PATH), None);
    }

    #[test]
    fn the_sync_file_is_read_away_from_the_window_thread() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let reader = sender.clone();
        let read = move |_: &Config, path: &str| {
            reader.send(std::thread::current().id()).unwrap();
            Err(path.to_string())
        };
        let notify = move || sender.send(std::thread::current().id()).unwrap();
        spawn_sync_read(7, Config::default(), "D:\\a.json".into(), read, notify).unwrap();
        for _ in 0..2 {
            let used = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            assert_ne!(used, std::thread::current().id());
        }
        let stored = SYNC_ADOPTION.lock().unwrap().take().unwrap();
        assert_eq!((stored.request, stored.result), (7, Err("D:\\a.json".to_string())));
    }

    #[test]
    fn only_a_full_file_path_is_adopted_for_sync() {
        for typed in ["ms", "D:", "D:\\", "D:\\Dropbox\\", "Dropbox\\mskey.json", "\\mskey.json"] {
            assert!(checked_sync_path(typed).is_err(), "{typed}");
        }
        assert_eq!(checked_sync_path("  ").unwrap(), "");
        assert_eq!(checked_sync_path(" \"D:\\My Box\\mskey.json\" ").unwrap(), "D:\\My Box\\mskey.json");
        assert_eq!(checked_sync_path("\\\\nas\\share\\a.json").unwrap(), "\\\\nas\\share\\a.json");
    }

    #[test]
    fn an_unchanged_sync_path_is_kept_even_when_new_ones_must_be_absolute() {
        assert_eq!(new_sync_path("mskey.json", "mskey.json"), Ok(None));
        assert_eq!(new_sync_path(" mskey.json ", "mskey.json "), Ok(None));
        assert_eq!(new_sync_path("D:\\a.json", "\"D:\\a.json\""), Ok(None));
        assert_eq!(new_sync_path("", "  "), Ok(None));
        assert!(new_sync_path("mskey.json", "other.json").is_err());
        assert_eq!(new_sync_path("mskey.json", ""), Ok(Some(String::new())));
        assert_eq!(new_sync_path("mskey.json", "D:\\a.json"), Ok(Some("D:\\a.json".into())));
    }

    #[test]
    fn a_picked_sync_file_replaces_text_typed_before() {
        let edit = unsafe {
            CreateWindowExW(
                0, to_wide("EDIT").as_ptr(), ptr::null(), 0, 0, 0, 10, 10, HWND_MESSAGE,
                ptr::null_mut(), GetModuleHandleW(ptr::null()), ptr::null(),
            )
        };
        assert!(!edit.is_null());
        let none = ptr::null_mut();
        set_main_data(Some(MainWinData {
            font: none,
            bold_font: none,
            title_font: none,
            dpi: 96,
            bg_brush: none,
            card_brush: none,
            in_brush: none,
            pal: palette_for(Config::default().theme),
            ctrls: MainUiCtrls {
                active_tab: 2,
                cb_charset: none,
                cb_method: none,
                cb_mech: none,
                cb_profile: none,
                cb_hold_en: none,
                cb_theme: none,
                ve_pill: none,
                lbl_active_app: none,
                lbl_switch_custom: none,
                lbl_conv_hotkey: none,
                lbl_undo_hotkey: none,
                lbl_conv_sel_hotkey: none,
                edit_sync_path: edit,
                profile_items: Vec::new(),
                tab0: Vec::new(),
                tab1: Vec::new(),
                tab2: Vec::new(),
            },
            tray: TrayController::new(none),
            reveal_started: None,
        }));
        write_window_text(edit, "D:\\Sync\\ms");
        unsafe { SendMessageW(edit, EM_SETMODIFY, 1, 0) };
        let mut adopted = None;
        pick_sync_file("D:\\Dropbox\\mskey.json", |path| {
            adopted = Some((path.to_string(), read_window_text(edit)));
        });
        let modified = unsafe { SendMessageW(edit, EM_GETMODIFY, 0, 0) };
        drop(take_main_data());
        unsafe { DestroyWindow(edit) };
        let picked = "D:\\Dropbox\\mskey.json".to_string();
        assert_eq!(adopted, Some((picked.clone(), picked)));
        assert_eq!(modified, 0);
    }

    #[test]
    fn a_sync_path_in_a_missing_folder_is_refused() {
        let missing = std::env::temp_dir().join(format!("mskey-missing-{}", std::process::id())).join("a.json");
        assert!(read_sync_file(&Config::default(), &missing.to_string_lossy()).is_err());
        let next = read_sync_file(&Config::default(), "").unwrap();
        assert_eq!(next.sync_config_path, "");
        let fresh = std::env::temp_dir().join(format!("mskey-fresh-{}.json", std::process::id()));
        let next = read_sync_file(&Config::default(), &fresh.to_string_lossy()).unwrap();
        assert_eq!(next.sync_config_path, fresh.to_string_lossy());
    }

    #[test]
    fn a_slow_older_sync_read_never_replaces_a_newer_one() {
        let slot = Mutex::new(None);
        let adoption = |request| SyncAdoption {
            request,
            base: Config::default(),
            path: request.to_string(),
            result: Ok(Config::default()),
        };
        store_adoption(&slot, adoption(2));
        store_adoption(&slot, adoption(1));
        assert_eq!(slot.lock().unwrap().as_ref().unwrap().request, 2);
        store_adoption(&slot, adoption(3));
        assert_eq!(slot.lock().unwrap().as_ref().unwrap().request, 3);
    }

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
            assert!(!blocked_by_open_dialog(owner, IDC_BTN_DEFAULT));
            unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow(owner, 0) };
            assert!(blocked_by_open_dialog(owner, IDC_BTN_DEFAULT));
            assert!(!blocked_by_open_dialog(owner, ID_TRAY_EXIT));
            unsafe { DestroyWindow(owner) };
        });
    }

    #[test]
    fn a_second_dialog_is_blocked_but_exit_and_typing_mode_are_not() {
        for id in [ID_TRAY_MACROS, ID_TRAY_CONVERT, crate::tray::ID_TRAY_EXTRAS, crate::tray::ID_TRAY_USER_DICT, crate::tray::ID_TRAY_TRY_TYPING, IDC_BTN_DEFAULT] {
            assert!(opens_a_dialog(id), "{id}");
        }
        for id in [ID_TRAY_EXIT, ID_TRAY_SHOW, ID_TRAY_TOGGLE_VE, ID_TRAY_CHARSET_UNI, ID_TRAY_PROFILE_BASE] {
            assert!(!opens_a_dialog(id), "{id}");
        }
    }
}
