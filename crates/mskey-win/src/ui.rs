use std::path::Path;
use std::ptr;

use mskey_core::{Charset, Config, InputMethod};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, MapWindowPoints};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CB_SETITEMHEIGHT, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GW_CHILD, GW_HWNDNEXT, GetDlgCtrlID, GetMessageW, GetSystemMetrics, GetWindow, GetWindowRect, ICON_BIG, ICON_SMALL, IsChild, IsDialogMessageW, IsWindowVisible, KillTimer,
    MSGFLT_ALLOW, MSG, PostQuitMessage, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN,
    SPI_GETCLIENTAREAANIMATION, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, SendMessageW, SetForegroundWindow,
    SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateMessage, WM_CLOSE,
    WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY,
    WM_DPICHANGED, WM_DRAWITEM, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MBUTTONUP, WM_PAINT,
    WM_RBUTTONUP, WM_SETFONT, WM_SETICON, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_CLIPCHILDREN, WS_MINIMIZEBOX, WS_SYSMENU,
};

use crate::dialog_convert::{capture_hotkey_dialog, show_converter_dialog};
use crate::dialog_custom::show_custom_keymap_dialog;
use crate::dialog_helpers::{read_window_text, scale_px, window_dpi};
use crate::dialogs::{prompt_profile_name_dialog, show_macro_dialog};
use crate::platform::{
    is_elevated, relaunch_as_admin, save_config, sync_startup_setting_in_background, to_wide,
};
use crate::state::{
    WM_APP_CONVERT_SELECTION, WM_APP_OPEN_CONVERT, WM_APP_OPEN_MAIN, WM_APP_SYNC_UI,
    WM_APP_TOGGLE_VE, WM_APP_TRAY, WM_APP_UPDATE_CARET_OSD, WM_APP_UPDATE_RESULT, with_state,
};
use crate::theme::{apply_dwm_dark_titlebar, create_ui_font, palette_for, resolve_is_dark};
use crate::tray::{
    ID_TRAY_ADD_LAST_ESC, ID_TRAY_CHARSET_COMP, ID_TRAY_CHARSET_TCVN,
    ID_TRAY_CHARSET_UNI, ID_TRAY_CHARSET_VNI, ID_TRAY_CHECK_UPDATE, ID_TRAY_CONVERT,
    ID_TRAY_CONVERT_SELECTION, ID_TRAY_EXIT, ID_TRAY_MACROS, ID_TRAY_PROFILE_BASE,
    ID_TRAY_PROFILE_MAX, ID_TRAY_SHOW, ID_TRAY_TOGGLE_VE, ID_TRAY_TYPE_CUSTOM, ID_TRAY_TYPE_SIMPLE,
    ID_TRAY_TYPE_TELEX, ID_TRAY_TYPE_VIQR, ID_TRAY_TYPE_VNI, TrayController, show_tray_menu,
};
use crate::ui_actions::{dump_layout_report, import_evkey_tree_via_dialog, open_config_directory};
use crate::ui_controls::*;
use crate::ui_paint::{
    MainWinData, ctl_color_main, draw_main_item, paint_main_window, rebuild_theme_resources,
    refresh_ui_and_tray, set_main_data, set_tab_redraw, take_main_data, with_main_data,
};

const MAIN_STYLE: u32 = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
const CBN_SELCHANGE: usize = 1;
const EN_KILLFOCUS: usize = 0x0200;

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
        hCursor: ptr::null_mut(),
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
        SetForegroundWindow(hwnd);
    }
}

fn on_main_create(hwnd: HWND) {
    unsafe {
        ChangeWindowMessageFilterEx(hwnd, WM_APP_OPEN_MAIN, MSGFLT_ALLOW, ptr::null_mut());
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
        SetWindowPos(hwnd, ptr::null_mut(), 0, 0, rc.right - rc.left, rc.bottom - rc.top, 0x0016);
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
            show_converter_dialog(hwnd);
            0
        }
        crate::state::WM_APP_SHOW_OSD => {
            crate::ui_osd::show_switch_osd(wparam != 0);
            0
        }
        WM_APP_CONVERT_SELECTION => {
            crate::ui_popup::handle_convert_selection(wparam as HWND);
            0
        }
        WM_APP_UPDATE_CARET_OSD => {
            crate::ui_osd::update_caret_osd(wparam != 0);
            0
        }
        WM_APP_UPDATE_RESULT => {
            crate::update_win::handle_update_result_message(hwnd);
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
            unsafe { ShowWindow(hwnd, SW_HIDE) };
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
    static SKIP_TRAY_CLICK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn toggle_ve_and_refresh(hwnd: HWND) {
    let next = with_state(|st| !st.engine.config().vietnamese_enabled);
    set_ve_and_refresh(hwnd, next, true);
}

fn set_ve_and_refresh(hwnd: HWND, next: bool, announce: bool) {
    let (beep, osd, eff) = with_state(|st| {
        let c = st.engine.config().clone();
        st.set_user_vietnamese(next);
        save_config(st.engine.config());
        (
            c.beep_on_switch && announce,
            c.show_switch_osd && announce,
            st.effective_vietnamese(),
        )
    });
    if beep {
        crate::platform::play_switch_beep();
    }
    if osd {
        crate::ui_osd::show_switch_osd(next);
    }
    crate::ui_osd::update_caret_osd(eff);
    refresh_ui_and_tray(hwnd);
}

fn handle_command(hwnd: HWND, id: usize, code: usize) {
    match id {
        IDC_TAB_BASIC => set_tab_redraw(hwnd, 0),
        IDC_TAB_HOTKEY => set_tab_redraw(hwnd, 1),
        IDC_TAB_SYSTEM => set_tab_redraw(hwnd, 2),
        IDC_BTN_CLOSE => unsafe {
            ShowWindow(hwnd, SW_HIDE);
        },
        IDC_BTN_EXIT | ID_TRAY_EXIT => unsafe {
            DestroyWindow(hwnd);
        },
        ID_TRAY_SHOW => show_and_focus(hwnd),
        IDC_VE_PILL | ID_TRAY_TOGGLE_VE => toggle_ve_and_refresh(hwnd),
        IDC_BTN_SAVE_PROFILE => {
            let current = with_state(|st| st.engine.config().active_profile.clone());
            if let Some(name) = prompt_profile_name_dialog(hwnd, &current) {
                with_state(|st| {
                    let mut cfg = st.engine.config().clone();
                    cfg.save_current_as_profile(&name);
                    save_config(&cfg);
                    st.engine.update_config(cfg);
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
            if !target.is_null() {
                unsafe {
                    SetForegroundWindow(target);
                }
                std::thread::sleep(std::time::Duration::from_millis(45));
            }
            crate::ui_popup::handle_convert_selection(target);
        }
        ID_TRAY_ADD_LAST_ESC => {
            let word = with_state(|st| st.engine.last_word_for_dict());
            if let Some(w) = word {
                crate::ui_extras::add_word_to_user_dict(&w);
                refresh_ui_and_tray(hwnd);
            }
        }
        IDC_BTN_TRY_TYPING | crate::tray::ID_TRAY_TRY_TYPING => crate::ui_extras::show_typing_preview(hwnd),
        IDC_BTN_EXTRAS | crate::tray::ID_TRAY_EXTRAS => {
            crate::ui_extras::show_extras_dialog(hwnd);
            rebuild_theme_resources(hwnd);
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
                let path_str = path.to_string_lossy().to_string();
                use_sync_file(hwnd, &path_str);
            }
        }
        crate::tray::ID_TRAY_QUICK_TELEX | crate::tray::ID_TRAY_SHOW_OSD => {
            with_state(|st| {
                let mut cfg = st.engine.config().clone();
                if id == crate::tray::ID_TRAY_QUICK_TELEX {
                    cfg.quick_telex = !cfg.quick_telex;
                } else {
                    cfg.show_switch_osd = !cfg.show_switch_osd;
                }
                save_config(&cfg);
                st.engine.update_config(cfg);
            });
            refresh_ui_and_tray(hwnd);
        }
        IDC_BTN_CAP_SWITCH | IDC_BTN_CAP_CONV | IDC_BTN_CAP_UNDO | IDC_BTN_CAP_CONV_SEL => {
            handle_capture_hotkey(hwnd, id);
        }
        IDC_BTN_IMPORT_TREE => {
            import_evkey_tree_via_dialog(hwnd);
            let eff = with_state(|st| st.effective_vietnamese());
            rebuild_theme_resources(hwnd);
            crate::ui_osd::update_caret_osd(eff);
            refresh_ui_and_tray(hwnd);
        }
        IDC_BTN_OPEN_CFG_DIR => open_config_directory(),
        IDC_BTN_RELAUNCH_ADMIN => {
            if !is_elevated() && relaunch_as_admin(true) {
                unsafe {
                    DestroyWindow(hwnd);
                }
            }
        }
        IDC_BTN_DEFAULT => {
            let mut def = Config::default();
            with_state(|st| def.keep_user_data_from(st.engine.config()));
            sync_startup_setting_in_background(def.auto_start, def.run_as_admin);
            save_config(&def);
            let eff = with_state(|st| {
                st.engine.update_config(def);
                st.effective_vietnamese()
            });
            rebuild_theme_resources(hwnd);
            crate::ui_osd::update_caret_osd(eff);
            refresh_ui_and_tray(hwnd);
        }
        IDC_BTN_SAVE => {
            let sync_txt = with_main_data(|d| read_window_text(d.ctrls.edit_sync_path));
            if let Some(txt) = sync_txt {
                use_sync_file(hwnd, txt.trim());
            }
            let (cfg, eff) = with_state(|st| {
                let c = st.engine.config().clone();
                save_config(&c);
                let eff = st.effective_vietnamese();
                st.engine.update_config(c.clone());
                (c, eff)
            });
            sync_startup_setting_in_background(cfg.auto_start, cfg.run_as_admin);
            crate::ui_osd::update_caret_osd(eff);
            refresh_ui_and_tray(hwnd);
        }
        ID_TRAY_CHARSET_UNI..=ID_TRAY_TYPE_CUSTOM => handle_tray_preset(hwnd, id),
        ID_TRAY_PROFILE_BASE..=ID_TRAY_PROFILE_MAX => apply_profile_by_index(hwnd, id - ID_TRAY_PROFILE_BASE),
        _ => handle_control_change(hwnd, id, code),
    }
}

fn use_sync_file(hwnd: HWND, path: &str) {
    let current = with_state(|st| st.engine.config().clone());
    if current.sync_config_path == path {
        return;
    }
    match crate::platform::adopt_sync_file(&current, path) {
        Ok(cfg) => {
            save_config(&cfg);
            let eff = with_state(|st| {
                st.engine.update_config(cfg);
                st.effective_vietnamese()
            });
            rebuild_theme_resources(hwnd);
            crate::ui_osd::update_caret_osd(eff);
        }
        Err(reason) => {
            if let Some(edit) = with_main_data(|d| d.ctrls.edit_sync_path) {
                crate::dialog_helpers::write_window_text(edit, &current.sync_config_path);
            }
            crate::trace_win::warn(hwnd, &format!("Không dùng được tệp đồng bộ, tệp được giữ nguyên.\n\n{reason}"));
        }
    }
    refresh_ui_and_tray(hwnd);
}

fn apply_profile_by_index(hwnd: HWND, idx: usize) {
    let (changed, eff) = with_state(|st| {
        let mut cfg = st.engine.config().clone();
        if MainUiCtrls::apply_combo_selection(IDC_PROFILE_COMBO, idx, &mut cfg) {
            save_config(&cfg);
            st.engine.update_config(cfg);
            (true, st.effective_vietnamese())
        } else {
            (false, st.effective_vietnamese())
        }
    });
    if changed {
        rebuild_theme_resources(hwnd);
        crate::ui_osd::update_caret_osd(eff);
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
        with_state(|st| {
            let mut cfg = st.engine.config().clone();
            match id {
                IDC_BTN_CAP_SWITCH => {
                    cfg.custom_switch_hotkey = combo;
                    cfg.switch_preset = mskey_core::SwitchPreset::Custom;
                }
                IDC_BTN_CAP_UNDO => cfg.undo_last_word_hotkey = combo,
                IDC_BTN_CAP_CONV_SEL => cfg.convert_selection_hotkey = combo,
                _ => cfg.clipboard_convert_hotkey = combo,
            }
            save_config(&cfg);
            st.engine.update_config(cfg);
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
            with_state(|st| {
                let mut cfg = st.engine.config().clone();
                cfg.charset = cs;
                save_config(&cfg);
                st.engine.update_config(cfg);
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
            with_state(|st| {
                let mut cfg = st.engine.config().clone();
                cfg.input_method = m;
                save_config(&cfg);
                st.engine.update_config(cfg);
            });
        }
        _ => {}
    }
    refresh_ui_and_tray(hwnd);
}

fn handle_control_change(hwnd: HWND, id: usize, code: usize) {
    if id == IDC_EDIT_SYNC_PATH {
        if code != EN_KILLFOCUS {
            return;
        }
        let Some(txt) = with_main_data(|d| read_window_text(d.ctrls.edit_sync_path)) else {
            return;
        };
        use_sync_file(hwnd, txt.trim());
        return;
    }
    let combo_sel = if code == CBN_SELCHANGE {
        with_main_data(|d| d.ctrls.combo_for_id(id))
            .flatten()
            .map(crate::dialog_helpers::combo_index)
    } else {
        None
    };
    let (changed, theme_changed, caret_changed, eff) = with_state(|st| {
        let mut cfg = st.engine.config().clone();
        let mut did_change = false;
        let mut is_theme = false;
        let mut is_caret = false;
        if let Some(idx) = combo_sel {
            if MainUiCtrls::apply_combo_selection(id, idx, &mut cfg) {
                if id == IDC_PROFILE_COMBO {
                            is_theme = true;
                    is_caret = true;
                } else {
                    is_theme = id == IDC_THEME;
                }
                did_change = true;
            }
        } else if MainUiCtrls::toggle_setting_id(id, &mut cfg) {
            is_caret = id == IDC_CHK_CARET_OSD;
            did_change = true;
        }
        if did_change {
            save_config(&cfg);
            st.engine.update_config(cfg);
        }
        (did_change, is_theme, is_caret, st.effective_vietnamese())
    });
    if theme_changed {
        rebuild_theme_resources(hwnd);
    }
    if caret_changed {
        crate::ui_osd::update_caret_osd(eff);
    }
    if changed {
        refresh_ui_and_tray(hwnd);
    }
}
