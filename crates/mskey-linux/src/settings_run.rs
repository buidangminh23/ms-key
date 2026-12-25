use std::cell::Cell;
use std::ffi::c_void;
use std::fs;
use std::process::Command;
use std::ptr;

use crate::config_store::{config_dir, config_file_path, load_config};
use crate::gio_ffi::{g_source_remove, g_timeout_add};
use crate::gtk_dialogs::show_converter_dialog;
use crate::gtk_ffi::{
    GtkAllocation, GtkWidget, connect_signal, gtk_init_check, gtk_main, gtk_main_quit, gtk_widget_get_allocation,
};
use crate::gtk_helpers::show_info_modal;
use crate::gtk_theme::{apply_gtk_theme, system_scale};
use crate::linux_extra::{acquire_setup_lock, is_wayland_session};
use crate::settings_actions::on_config_poll;
use crate::settings_model::{Os, System};
use crate::settings_state::SettingsState;
use crate::settings_ui::set_ui_scale;
use crate::settings_update::{start_check, take_restart};
use crate::settings_window::{close_window, forget_window, open_window};

const CONFIG_POLL_MS: u32 = 500;

thread_local! {
    static IS_INIT: Cell<bool> = const { Cell::new(false) };
    static POLL_SOURCE: Cell<u32> = const { Cell::new(0) };
}

pub fn ensure_gtk_init() -> bool {
    if IS_INIT.get() {
        return true;
    }
    let is_ready = unsafe { gtk_init_check(ptr::null_mut(), ptr::null_mut()) != 0 };
    if is_ready {
        IS_INIT.set(true);
        crate::gtk_branding::initialize_brand_icon();
    }
    is_ready
}

pub fn run_converter_only() -> i32 {
    if !ensure_gtk_init() {
        eprintln!("mskey-linux: no GTK display available for converter");
        return 1;
    }
    set_ui_scale(system_scale());
    apply_gtk_theme(load_config().theme);
    show_converter_dialog(ptr::null_mut());
    0
}

unsafe extern "C" fn on_main_destroy(_: *mut GtkWidget, _: *mut c_void) {
    forget_window();
    let source = POLL_SOURCE.replace(0);
    unsafe {
        if source != 0 {
            g_source_remove(source);
        }
        gtk_main_quit();
    }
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
        if let Some(path) = smoke_out {
            let _ = fs::write(path, "headless=no_display\n");
        }
        eprintln!("mskey-linux: no GTK display available");
        return if smoke_out.is_some() { 0 } else { 1 };
    }
    set_ui_scale(system_scale());
    let system = System { os: Os::Linux, wayland: is_wayland_session() };
    let state = SettingsState::load(config_file_path(), system);
    let checks_updates = state.cfg.check_updates_on_start;
    if let Some(err) = lock_error {
        apply_gtk_theme(state.cfg.theme);
        show_info_modal(
            ptr::null_mut(),
            "MS Key",
            &format!(
                "Không ghi được vào thư mục {}, nên cài đặt có thể không được lưu. {err}",
                config_dir().display()
            ),
        );
    }
    let win = open_window(state, None, smoke_out.is_none());

    if let Some(path) = smoke_out {
        let mut allocation = GtkAllocation::default();
        unsafe { gtk_widget_get_allocation(win, &mut allocation) };
        let _ = fs::write(path, format!("client={}x{}\ngtk_realized=true\n", allocation.width, allocation.height));
        close_window();
        return 0;
    }

    if checks_updates {
        start_check();
    }
    connect_signal(win, "destroy", on_main_destroy as *const c_void, 0);
    unsafe {
        POLL_SOURCE.set(g_timeout_add(CONFIG_POLL_MS, Some(on_config_poll), ptr::null_mut()));
        gtk_main();
    }
    drop(lock);
    if let Some(exe) = take_restart()
        && let Err(err) = Command::new(exe).arg("--setup").spawn()
    {
        show_info_modal(
            ptr::null_mut(),
            "Cập nhật MS Key",
            &format!("Đã cài đặt. Không mở lại được cửa sổ cài đặt: {err}"),
        );
        return 1;
    }
    0
}
