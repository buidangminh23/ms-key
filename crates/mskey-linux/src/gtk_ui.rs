use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::fs;
use std::os::raw::c_int;
use std::path::PathBuf;
use std::process::Command;
use std::ptr;
use std::thread;

use mskey_core::{Config, HotkeyAction, HotkeyCombo, SwitchPreset};

use crate::config_store::{
    NEVER_READ, SavedChange, adopt_sync_file, config_dir, config_file_path, effective_config_mtime_nanos, load_config,
    load_config_and_mtime, load_readable_config, save_change, sync_linux_autostart,
};
use crate::gio_ffi::{cstr, g_idle_add, g_timeout_add, gdk_beep};
use crate::gtk_dialogs::{
    capture_hotkey_dialog, pick_and_import_evkey_tree, pick_sync_file_path, show_converter_dialog,
};
use crate::gtk_dialogs_edit::{show_custom_keymap_dialog, show_macro_dialog};
use crate::gtk_extras::{show_extras_dialog, show_sandbox_dialog, show_user_dict_dialog};
use crate::gtk_ffi::{
    GTK_POLICY_AUTOMATIC, GTK_POLICY_NEVER, GTK_WIN_POS_CENTER, GTK_WINDOW_TOPLEVEL, GtkAllocation,
    GtkWidget, GtkWindow, connect_signal, gtk_button_set_label, gtk_container_add, gtk_container_set_border_width, gtk_init_check,
    gtk_main, gtk_main_level, gtk_main_quit, gtk_notebook_append_page, gtk_notebook_new, gtk_scrolled_window_new,
    gtk_scrolled_window_set_overlay_scrolling, gtk_scrolled_window_set_policy, gtk_widget_destroy, gtk_widget_get_allocation,
    gtk_widget_set_sensitive, gtk_widget_show_all, gtk_window_new, gtk_window_set_default_size,
    gtk_window_set_position, gtk_window_set_resizable, gtk_window_set_title,
};
use crate::gtk_helpers::{
    get_combo, make_button, make_hbox, make_label, make_vbox, pack, read_entry, set_label_text,
    show_info_modal, write_entry,
};
use crate::gtk_theme::{add_css_class, apply_gtk_theme};
use crate::gtk_ui_tabs::{
    UiState, build_header_tools, build_input_settings, build_tab_basic, build_tab_hotkey,
    build_tab_system,
};
use crate::keyval::format_hotkey_linux;
use crate::linux_extra::{
    LinuxInstallOutcome, acquire_setup_lock, apply_linux_staged_update, check_latest_release,
    download_and_verify_linux_update, has_linux_update_helper,
    install_linux_update_with_helper, is_deb_installed, merge_config_changes, select_linux_update_asset,
    show_linux_switch_osd,
};

const CONFIG_POLL_MS: u32 = 500;
const RESTART_POLL_MS: u32 = 300;

thread_local! {
    static UI: RefCell<Option<UiState>> = const { RefCell::new(None) };
    static IS_INIT: Cell<bool> = const { Cell::new(false) };
    static SYNCING: Cell<bool> = const { Cell::new(false) };
    static UNSAVED_WARNED: Cell<bool> = const { Cell::new(false) };
    static UPDATE_BUSY: Cell<bool> = const { Cell::new(false) };
    static PENDING_UPDATE: RefCell<Option<mskey_core::update::ReleaseInfo>> = const { RefCell::new(None) };
    static RESTART_SETUP: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static UPDATE_NOTICE: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub fn ensure_gtk_init() -> bool {
    if IS_INIT.with(|c| c.get()) {
        return true;
    }
    let ok = unsafe { gtk_init_check(ptr::null_mut(), ptr::null_mut()) != 0 };
    if ok {
        IS_INIT.with(|c| c.set(true));
        crate::gtk_branding::initialize_brand_icon();
    }
    ok
}

pub fn run_converter_only() -> i32 {
    if !ensure_gtk_init() {
        eprintln!("mskey-linux: no GTK display available for converter");
        return 1;
    }
    let cfg = load_config();
    apply_gtk_theme(cfg.theme);
    show_converter_dialog(ptr::null_mut());
    0
}

pub fn run_setup_ui(smoke_out: Option<&str>) -> i32 {
    let mut lock_error = None;
    let lock = if smoke_out.is_none() {
        match acquire_setup_lock() {
            Ok(Some(lock)) => Some(lock),
            Ok(None) => return 0,
            Err(err) => {
                eprintln!("mskey-linux: cannot use {}: {err}", config_dir().display());
                lock_error = Some(err);
                None
            }
        }
    } else {
        None
    };
    if !ensure_gtk_init() {
        if let Some(p) = smoke_out {
            let _ = fs::write(p, "headless=no_display\n");
        }
        eprintln!("mskey-linux: no GTK display available");
        return if smoke_out.is_some() { 0 } else { 1 };
    }
    let (cfg, seen_mtime) = load_config_and_mtime();
    apply_gtk_theme(cfg.theme);
    if let Some(err) = lock_error {
        show_info_modal(
            ptr::null_mut(),
            "MS Key",
            &format!(
                "Không ghi được vào thư mục {}, nên cài đặt có thể không được lưu. {err}",
                config_dir().display()
            ),
        );
    }
    let check_updates_start = cfg.check_updates_on_start;
    let mut st = build_main_window(cfg, smoke_out.is_none());
    st.seen_mtime = seen_mtime;
    let win = st.win;
    UI.with(|c| {
        *c.borrow_mut() = Some(st);
    });
    sync_widgets_from_config();
    unsafe { gtk_widget_show_all(win) };

    if let Some(p) = smoke_out {
        let mut alloc = GtkAllocation::default();
        unsafe { gtk_widget_get_allocation(win, &mut alloc) };
        let _ = fs::write(p, format!("client={}x{}\ngtk_realized=true\n", alloc.width, alloc.height));
        unsafe { gtk_widget_destroy(win) };
        UI.with(|c| {
            *c.borrow_mut() = None;
        });
        return 0;
    }

    if check_updates_start {
        start_async_update_check();
    }

    connect_signal(win, "destroy", on_main_destroy as *const c_void, 0);
    unsafe {
        g_timeout_add(CONFIG_POLL_MS, Some(on_config_poll), ptr::null_mut());
        gtk_main();
    }
    drop(lock);
    if let Some(exe) = RESTART_SETUP.take()
        && let Err(err) = Command::new(exe).arg("--setup").spawn()
    {
        show_info_modal(ptr::null_mut(), "Cập nhật MS Key", &format!("Đã cài đặt. Không mở lại được cửa sổ cài đặt: {err}"));
        return 1;
    }
    0
}

fn build_main_window(cfg: Config, animate: bool) -> UiState {
    let title = cstr("MS Key");
    let win = unsafe {
        let w = gtk_window_new(GTK_WINDOW_TOPLEVEL);
        gtk_window_set_title(w, title.as_ptr());
        gtk_window_set_default_size(w, 704, 736);
        gtk_window_set_resizable(w, 1);
        gtk_window_set_position(w, GTK_WIN_POS_CENTER);
        gtk_container_set_border_width(w, 16);
        w
    };
    let mut st = UiState::empty(win, cfg);
    add_css_class(win, "mskey-window");
    let root = make_vbox(16);
    let tools = build_header_tools(&mut st);
    pack(
        root,
        crate::gtk_branding::make_brand_header(animate, tools),
        false,
        false,
        0,
    );
    pack(root, build_input_settings(&mut st), false, false, 0);

    let nb = unsafe { gtk_notebook_new() };
    add_css_class(nb, "settings-tabs");
    for (name, page) in [
        ("Cơ bản", build_tab_basic(&mut st)),
        ("Phím tắt", build_tab_hotkey(&mut st)),
        ("Hệ thống", build_tab_system(&mut st)),
    ] {
        unsafe {
            let scroller = gtk_scrolled_window_new(ptr::null_mut(), ptr::null_mut());
            gtk_scrolled_window_set_policy(scroller, GTK_POLICY_NEVER, GTK_POLICY_AUTOMATIC);
            gtk_scrolled_window_set_overlay_scrolling(scroller, 0);
            gtk_container_add(scroller, page);
            gtk_notebook_append_page(nb, scroller, make_label(name, false));
        }
    }
    pack(root, nb, true, true, 0);

    let footer = make_hbox(8);
    st.btn_close = make_button("Đóng", false);
    st.btn_default = make_button("Khôi phục mặc định", false);
    st.btn_save = make_button("Lưu", true);
    let lbl_ver = make_label(concat!("v", env!("CARGO_PKG_VERSION"), " · Linux"), true);
    pack(footer, lbl_ver, true, true, 0);
    pack(footer, st.btn_default, false, false, 0);
    pack(footer, st.btn_close, false, false, 0);
    pack(footer, st.btn_save, false, false, 0);
    pack(root, footer, false, false, 0);
    unsafe { gtk_container_add(win, root) };
    connect_main_signals(&st);
    st
}

fn connect_main_signals(st: &UiState) {
    let toggles = [
        st.chk_modern,
        st.chk_free_tone,
        st.chk_fjwz,
        st.chk_autocap,
        st.chk_smart_code,
        st.chk_clip_send,
        st.chk_std_send,
        st.chk_spell,
        st.chk_restore,
        st.chk_reedit,
        st.chk_non_us,
        st.chk_suggest1,
        st.chk_suggest2,
        st.chk_caret_osd,
        st.chk_macro,
        st.chk_macro_en,
        st.chk_macro_tab,
        st.chk_quick_w,
        st.chk_quick_brk,
        st.chk_esc,
        st.chk_beep,
        st.chk_caps_switch,
        st.chk_autostart,
        st.chk_show_start,
        st.chk_check_updates,
        st.rad_ctrl_shift,
        st.rad_alt_z,
        st.rad_ctrl_space,
        st.rad_shift_shift,
        st.rad_custom,
    ];
    for &w in &toggles {
        connect_signal(w, "toggled", on_widget_changed as *const c_void, 0);
    }
    for &cb in &[st.cb_charset, st.cb_method, st.cb_mech, st.cb_theme, st.cb_hold_en] {
        connect_signal(cb, "changed", on_widget_changed as *const c_void, 0);
    }
    connect_signal(st.cb_profile, "changed", on_profile_changed as *const c_void, 0);
    connect_signal(st.btn_save_profile, "clicked", on_save_profile as *const c_void, 0);
    connect_signal(st.btn_ve, "clicked", on_toggle_ve as *const c_void, 0);
    connect_signal(st.btn_custom, "clicked", on_open_custom as *const c_void, 0);
    connect_signal(st.btn_conv, "clicked", on_open_convert as *const c_void, 0);
    connect_signal(st.btn_macro, "clicked", on_open_macro as *const c_void, 0);
    connect_signal(st.btn_cap_sw, "clicked", on_cap_switch as *const c_void, 0);
    connect_signal(st.btn_cap_conv, "clicked", on_cap_conv as *const c_void, 0);
    connect_signal(st.btn_cap_sel_conv, "clicked", on_cap_sel_conv as *const c_void, 0);
    connect_signal(st.btn_cap_undo, "clicked", on_cap_undo as *const c_void, 0);
    connect_signal(st.btn_import, "clicked", on_import_tree as *const c_void, 0);
    connect_signal(st.btn_dir, "clicked", on_open_dir as *const c_void, 0);
    connect_signal(st.btn_sync_pick, "clicked", on_sync_pick as *const c_void, 0);
    connect_signal(st.btn_sync_clear, "clicked", on_sync_clear as *const c_void, 0);
    connect_signal(st.ed_sync_path, "activate", on_widget_changed as *const c_void, 0);
    connect_signal(st.btn_check_update, "clicked", on_check_update as *const c_void, 0);
    connect_signal(st.btn_sandbox, "clicked", on_open_sandbox as *const c_void, 0);
    connect_signal(st.btn_extras, "clicked", on_open_extras as *const c_void, 0);
    connect_signal(st.btn_user_dict, "clicked", on_open_user_dict as *const c_void, 0);
    connect_signal(st.btn_default, "clicked", on_reset_default as *const c_void, 0);
    connect_signal(st.btn_save, "clicked", on_save_cfg as *const c_void, 0);
    connect_signal(st.btn_close, "clicked", on_close_win as *const c_void, 0);
}

fn sync_widgets_from_config() {
    SYNCING.with(|s| s.set(true));
    UI.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            st.sync_from_config();
        }
    });
    SYNCING.with(|s| s.set(false));
}

fn current_config() -> Option<(*mut GtkWindow, Config)> {
    UI.with(|c| c.borrow().as_ref().map(|s| (s.win, s.cfg.clone())))
}

fn apply_side_effects(previous: &Config, next: &Config) {
    if next.theme != previous.theme {
        apply_gtk_theme(next.theme);
    }
    if next.auto_start != previous.auto_start {
        sync_linux_autostart(next.auto_start);
    }
}

fn write_changes(base: &Config, edited: &Config) -> Option<(Config, SavedChange)> {
    let (seen, shown) = UI.with(|c| c.borrow().as_ref().map(|s| (s.seen_mtime, s.cfg.clone())))?;
    let saved = save_change(seen, &shown, |latest| *latest = merge_config_changes(base, edited, latest));
    Some((shown, saved))
}

fn is_first_unsaved_change(seen_mtime: u128, warned: &Cell<bool>) -> bool {
    let unsaved = seen_mtime == NEVER_READ;
    !warned.replace(unsaved) && unsaved
}

fn warn_if_unsaved(seen_mtime: u128) {
    if !UNSAVED_WARNED.with(|warned| is_first_unsaved_change(seen_mtime, warned)) {
        return;
    }
    if let Some((win, _)) = current_config() {
        show_info_modal(
            win,
            "MS Key",
            &format!(
                "Không đọc được tệp cấu hình {}, nên thay đổi chưa được lưu. Hãy kiểm tra quyền truy cập của tệp rồi thử lại.",
                config_file_path().display()
            ),
        );
    }
}

fn commit_config(base: &Config, edited: &Config) {
    let Some((shown, saved)) = write_changes(base, edited) else {
        return;
    };
    show_config(&shown, saved.config, saved.seen_mtime);
    warn_if_unsaved(saved.seen_mtime);
}

fn show_config(shown: &Config, next: Config, seen: u128) {
    apply_side_effects(shown, &next);
    UI.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            st.cfg = next;
            st.seen_mtime = seen;
        }
    });
    sync_widgets_from_config();
}

fn commit_widget_changes(base: &Config, edited: Config) {
    let Some((shown, saved)) = write_changes(base, &edited) else {
        return;
    };
    apply_side_effects(&shown, &edited);
    let seen = (saved.config == edited).then_some(saved.seen_mtime);
    UI.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            st.cfg = edited;
            if let Some(seen) = seen {
                st.seen_mtime = seen;
            }
        }
    });
    warn_if_unsaved(saved.seen_mtime);
}

fn reload_changed_config() {
    let Some((seen, shown, typed_path)) = UI.with(|c| {
        c.borrow().as_ref().map(|s| (s.seen_mtime, s.cfg.clone(), read_entry(s.ed_sync_path)))
    }) else {
        return;
    };
    let now = effective_config_mtime_nanos(&shown);
    if now == seen {
        return;
    }
    let Some(next) = load_readable_config() else {
        return;
    };
    if next == shown {
        UI.with(|c| {
            if let Some(st) = c.borrow_mut().as_mut() {
                st.seen_mtime = now;
            }
        });
        return;
    }
    let path_is_being_typed = typed_path.trim() != shown.sync_config_path.trim();
    show_config(&shown, next, now);
    if path_is_being_typed {
        UI.with(|c| {
            if let Some(st) = c.borrow().as_ref() {
                write_entry(st.ed_sync_path, &typed_path);
            }
        });
    }
}

unsafe extern "C" fn on_config_poll(_: *mut c_void) -> c_int {
    reload_changed_config();
    c_int::from(UI.with(|c| c.borrow().is_some()))
}

fn read_widgets_to_config() {
    if SYNCING.with(|s| s.get()) {
        return;
    }
    let read = UI.with(|cell| {
        let mut b = cell.borrow_mut();
        let st = b.as_mut()?;
        if st.syncing {
            return None;
        }
        let base = st.cfg.clone();
        let _ = st.read_to_config();
        let edited = std::mem::replace(&mut st.cfg, base.clone());
        Some((base, edited))
    });
    let Some((base, mut edited)) = read else {
        return;
    };
    let chosen = std::mem::replace(&mut edited.sync_config_path, base.sync_config_path.clone());
    let path_changed = chosen != base.sync_config_path;
    commit_widget_changes(&base, edited);
    if path_changed {
        use_sync_file(&chosen);
    }
}

fn use_sync_file(path: &str) {
    reload_changed_config();
    let Some((win, base)) = current_config() else {
        return;
    };
    match adopt_sync_file(&base, path) {
        Ok(edited) => commit_config(&base, &edited),
        Err(reason) => {
            sync_widgets_from_config();
            show_info_modal(
                win,
                "MS Key",
                &format!("Không dùng được tệp đồng bộ, tệp được giữ nguyên. {reason}"),
            );
        }
    }
}

fn edit_in_dialog(show: impl FnOnce(*mut GtkWindow, &mut Config) -> bool) {
    if let Some((win, base)) = current_config() {
        let mut edited = base.clone();
        if show(win, &mut edited) {
            commit_config(&base, &edited);
        }
    }
}

unsafe extern "C" fn on_widget_changed(_: *mut GtkWidget, _: *mut c_void) {
    read_widgets_to_config();
}

unsafe extern "C" fn on_toggle_ve(_: *mut GtkWidget, _: *mut c_void) {
    reload_changed_config();
    let Some((_, base)) = current_config() else {
        return;
    };
    let edited = Config { vietnamese_enabled: !base.vietnamese_enabled, ..base.clone() };
    commit_config(&base, &edited);
    if edited.beep_on_switch {
        unsafe { gdk_beep() };
    }
    if edited.show_switch_osd {
        show_linux_switch_osd(edited.vietnamese_enabled, None);
    }
}

unsafe extern "C" fn on_open_sandbox(_: *mut GtkWidget, _: *mut c_void) {
    if let Some((win, cfg)) = current_config() {
        show_sandbox_dialog(win, cfg);
    }
}

unsafe extern "C" fn on_open_extras(_: *mut GtkWidget, _: *mut c_void) {
    edit_in_dialog(show_extras_dialog);
}

unsafe extern "C" fn on_open_user_dict(_: *mut GtkWidget, _: *mut c_void) {
    edit_in_dialog(show_user_dict_dialog);
}

unsafe extern "C" fn on_open_convert(_: *mut GtkWidget, _: *mut c_void) {
    let win = UI.with(|c| c.borrow().as_ref().map(|s| s.win).unwrap_or(ptr::null_mut()));
    show_converter_dialog(win);
}

unsafe extern "C" fn on_open_custom(_: *mut GtkWidget, _: *mut c_void) {
    edit_in_dialog(show_custom_keymap_dialog);
}

unsafe extern "C" fn on_open_macro(_: *mut GtkWidget, _: *mut c_void) {
    edit_in_dialog(show_macro_dialog);
}

fn capture_and_apply_hotkey(
    action: HotkeyAction,
    extract: impl Fn(&Config) -> HotkeyCombo,
    apply: impl Fn(&mut Config, HotkeyCombo),
) {
    edit_in_dialog(|win, cfg| {
        let Some(combo) = capture_hotkey_dialog(win, extract(cfg)) else {
            return false;
        };
        if let Some(reason) = cfg.hotkey_refusal(action, combo, &format_hotkey_linux(combo)) {
            show_info_modal(win, "MS Key", &reason);
            return false;
        }
        apply(cfg, combo);
        true
    });
}

unsafe extern "C" fn on_cap_switch(_: *mut GtkWidget, _: *mut c_void) {
    capture_and_apply_hotkey(
        HotkeyAction::SwitchLanguage,
        |cfg| cfg.custom_switch_hotkey,
        |cfg, combo| {
            cfg.custom_switch_hotkey = combo;
            cfg.switch_preset = SwitchPreset::Custom;
        },
    );
}

unsafe extern "C" fn on_cap_conv(_: *mut GtkWidget, _: *mut c_void) {
    capture_and_apply_hotkey(
        HotkeyAction::ClipboardConvert,
        |cfg| cfg.clipboard_convert_hotkey,
        |cfg, combo| {
            cfg.clipboard_convert_hotkey = combo;
        },
    );
}

unsafe extern "C" fn on_cap_sel_conv(_: *mut GtkWidget, _: *mut c_void) {
    capture_and_apply_hotkey(
        HotkeyAction::ConvertSelection,
        |cfg| cfg.convert_selection_hotkey,
        |cfg, combo| {
            cfg.convert_selection_hotkey = combo;
        },
    );
}

unsafe extern "C" fn on_cap_undo(_: *mut GtkWidget, _: *mut c_void) {
    capture_and_apply_hotkey(
        HotkeyAction::UndoLastWord,
        |cfg| cfg.undo_last_word_hotkey,
        |cfg, combo| {
            cfg.undo_last_word_hotkey = combo;
        },
    );
}

unsafe extern "C" fn on_profile_changed(_: *mut GtkWidget, _: *mut c_void) {
    if SYNCING.with(|s| s.get()) {
        return;
    }
    let chosen = UI.with(|c| {
        let b = c.borrow();
        let st = b.as_ref().filter(|st| !st.syncing)?;
        let name = st.cfg.all_profile_names().get(get_combo(st.cb_profile))?.clone();
        Some((st.cfg.clone(), name))
    });
    if let Some((base, name)) = chosen {
        let mut edited = base.clone();
        if edited.apply_profile(&name) {
            commit_config(&base, &edited);
        }
    }
}

unsafe extern "C" fn on_save_profile(_: *mut GtkWidget, _: *mut c_void) {
    read_widgets_to_config();
    let target = UI.with(|c| {
        let b = c.borrow();
        let st = b.as_ref()?;
        let typed = read_entry(st.ed_profile).trim().to_string();
        let target = if typed.is_empty() {
            st.cfg
                .all_profile_names()
                .get(get_combo(st.cb_profile))
                .cloned()
                .unwrap_or_else(|| st.cfg.active_profile.clone())
        } else {
            typed
        };
        (!target.trim().is_empty()).then_some(target)
    });
    reload_changed_config();
    let Some((target, (_, base))) = target.zip(current_config()) else {
        return;
    };
    let mut edited = base.clone();
    edited.save_current_as_profile(&target);
    commit_config(&base, &edited);
    UI.with(|c| {
        if let Some(st) = c.borrow().as_ref() {
            write_entry(st.ed_profile, "");
        }
    });
}

unsafe extern "C" fn on_sync_pick(_: *mut GtkWidget, _: *mut c_void) {
    if let Some((win, cfg)) = current_config()
        && let Some(path) = pick_sync_file_path(win, &cfg.sync_config_path)
    {
        use_sync_file(&path);
    }
}

unsafe extern "C" fn on_sync_clear(_: *mut GtkWidget, _: *mut c_void) {
    if let Some((_, base)) = current_config() {
        let edited = Config { sync_config_path: String::new(), ..base.clone() };
        commit_config(&base, &edited);
    }
}

struct UpdateCheckPayload {
    result: Result<mskey_core::update::ReleaseInfo, String>,
}

struct UpdateInstallPayload {
    release: mskey_core::update::ReleaseInfo,
    result: Result<LinuxInstallOutcome, String>,
}

fn set_update_ui(status: &str, button: &str, enabled: bool) {
    UI.with_borrow(|state| {
        if let Some(st) = state {
            set_label_text(st.lbl_update_status, status);
            unsafe {
                gtk_button_set_label(st.btn_check_update, cstr(button).as_ptr());
                gtk_widget_set_sensitive(st.btn_check_update, c_int::from(enabled));
            }
        }
    });
}

unsafe extern "C" fn on_update_check_done(data: *mut c_void) -> c_int {
    if data.is_null() {
        return 0;
    }
    let payload = unsafe { Box::from_raw(data as *mut UpdateCheckPayload) };
    UPDATE_BUSY.set(false);
    let current = env!("CARGO_PKG_VERSION");
    match payload.result {
        Ok(info) if mskey_core::update::is_newer_version(current, &info.version) => {
            let status = format!("Có bản mới v{} (đang dùng v{current}).", info.version);
            let button = format!("Cập nhật lên v{}", info.version);
            PENDING_UPDATE.with_borrow_mut(|p| *p = Some(info));
            set_update_ui(&status, &button, true);
        }
        Ok(_) => {
            PENDING_UPDATE.with_borrow_mut(|p| *p = None);
            set_update_ui(&format!("Đang dùng bản mới nhất (v{current})."), "Kiểm tra cập nhật", true);
        }
        Err(err) => {
            PENDING_UPDATE.with_borrow_mut(|p| *p = None);
            set_update_ui(&format!("Không kiểm tra được: {err}"), "Kiểm tra lại", true);
        }
    }
    0
}

fn start_async_update_check() {
    if UPDATE_BUSY.replace(true) {
        return;
    }
    set_update_ui("Đang kiểm tra cập nhật…", "Kiểm tra cập nhật", false);
    thread::spawn(move || {
        let payload = Box::into_raw(Box::new(UpdateCheckPayload { result: check_latest_release() }));
        unsafe {
            g_idle_add(Some(on_update_check_done), payload as *mut c_void);
        }
    });
}

fn install_update(info: &mskey_core::update::ReleaseInfo) -> Result<LinuxInstallOutcome, String> {
    if is_deb_installed() && has_linux_update_helper() {
        return install_linux_update_with_helper(&info.version);
    }
    let (asset, sums) = select_linux_update_asset(info)
        .ok_or_else(|| "Bản này chưa có gói cho máy Linux này".to_string())?;
    let staged = download_and_verify_linux_update(&info.version, &asset, &sums, None)?;
    apply_linux_staged_update(&staged)
}

unsafe extern "C" fn on_update_install_done(data: *mut c_void) -> c_int {
    if data.is_null() {
        return 0;
    }
    let UpdateInstallPayload { release, result } = *unsafe { Box::from_raw(data as *mut UpdateInstallPayload) };
    UPDATE_BUSY.set(false);
    match result {
        Ok(out) => {
            let restart = out.restart_setup.is_some();
            set_update_ui(&out.message, "Kiểm tra cập nhật", !restart);
            RESTART_SETUP.set(out.restart_setup);
            UPDATE_NOTICE.set(out.notice);
            if unsafe { finish_update(ptr::null_mut()) } != 0 {
                unsafe { g_timeout_add(RESTART_POLL_MS, Some(finish_update), ptr::null_mut()) };
            }
        }
        Err(err) => {
            let button = format!("Thử lại cập nhật v{}", release.version);
            PENDING_UPDATE.with_borrow_mut(|p| *p = Some(release));
            set_update_ui(&err, &button, true);
        }
    }
    0
}

unsafe extern "C" fn finish_update(_: *mut c_void) -> c_int {
    let window = || UI.with_borrow(|state| state.as_ref().map(|st| st.win));
    let Some(win) = window() else {
        return 0;
    };
    if unsafe { gtk_main_level() } > 1 {
        return 1;
    }
    if let Some(notice) = UPDATE_NOTICE.take() {
        show_info_modal(win, "Cập nhật MS Key", &notice);
    }
    if RESTART_SETUP.with_borrow(Option::is_some)
        && let Some(win) = window()
    {
        unsafe { gtk_widget_destroy(win) };
    }
    0
}

fn start_async_update_install(info: mskey_core::update::ReleaseInfo) {
    if UPDATE_BUSY.replace(true) {
        return;
    }
    set_update_ui(
        &format!("Đang tải và cài v{}… Có thể mất vài phút, cứ để cửa sổ này mở.", info.version),
        "Đang cập nhật…",
        false,
    );
    thread::spawn(move || {
        let result = install_update(&info);
        let payload = Box::into_raw(Box::new(UpdateInstallPayload { release: info, result }));
        unsafe {
            g_idle_add(Some(on_update_install_done), payload as *mut c_void);
        }
    });
}

unsafe extern "C" fn on_check_update(_: *mut GtkWidget, _: *mut c_void) {
    if UPDATE_BUSY.get() {
        return;
    }
    match PENDING_UPDATE.with_borrow_mut(Option::take) {
        Some(info) => start_async_update_install(info),
        None => start_async_update_check(),
    }
}

unsafe extern "C" fn on_import_tree(_: *mut GtkWidget, _: *mut c_void) {
    const TITLE: &str = "Nhập cấu hình EVKey";
    reload_changed_config();
    let Some((win, base)) = current_config() else {
        return;
    };
    match pick_and_import_evkey_tree(win, &base) {
        Some(Ok(edited)) => {
            let added = edited.macros.len().saturating_sub(base.macros.len());
            commit_config(&base, &edited);
            show_info_modal(win, TITLE, &format!("Đã nhập cấu hình EVKey, thêm {added} mục gõ tắt."));
        }
        Some(Err(err)) => show_info_modal(win, TITLE, &format!("Không nhập được cấu hình. {err}")),
        None => {}
    }
}

unsafe extern "C" fn on_open_dir(_: *mut GtkWidget, _: *mut c_void) {
    let dir = config_dir();
    let _ = fs::create_dir_all(&dir);
    let _ = Command::new("xdg-open").arg(dir).spawn();
}

unsafe extern "C" fn on_reset_default(_: *mut GtkWidget, _: *mut c_void) {
    reload_changed_config();
    if let Some((_, base)) = current_config() {
        let mut edited = Config::default();
        edited.keep_user_data_from(&base);
        commit_config(&base, &edited);
    }
}

unsafe extern "C" fn on_save_cfg(_: *mut GtkWidget, _: *mut c_void) {
    UNSAVED_WARNED.set(false);
    read_widgets_to_config();
    if let Some((_, base)) = current_config() {
        commit_config(&base, &base);
    }
    if let Some((_, saved)) = current_config() {
        sync_linux_autostart(saved.auto_start);
    }
}

unsafe extern "C" fn on_close_win(_: *mut GtkWidget, _: *mut c_void) {
    if let Some(win) = UI.with(|c| c.borrow().as_ref().map(|s| s.win)) {
        unsafe { gtk_widget_destroy(win) };
    }
}

unsafe extern "C" fn on_main_destroy(_: *mut GtkWidget, _: *mut c_void) {
    UI.with(|c| {
        *c.borrow_mut() = None;
    });
    unsafe { gtk_main_quit() };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsaved_changes_are_reported_once_until_a_save_works() {
        let warned = Cell::new(false);
        assert!(!is_first_unsaved_change(5, &warned));
        assert!(is_first_unsaved_change(NEVER_READ, &warned));
        assert!(!is_first_unsaved_change(NEVER_READ, &warned));
        assert!(!is_first_unsaved_change(6, &warned));
        assert!(is_first_unsaved_change(NEVER_READ, &warned));
    }
}
