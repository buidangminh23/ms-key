use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::os::raw::c_int;
use std::path::PathBuf;
use std::ptr;
use std::thread;

use mskey_core::update::{ReleaseInfo, is_newer_version};

use crate::gio_ffi::{g_idle_add, g_timeout_add};
use crate::gtk_ffi::{gtk_main_level, gtk_widget_destroy};
use crate::gtk_helpers::show_info_modal;
use crate::linux_extra::{
    LinuxInstallOutcome, apply_linux_staged_update, check_latest_release, download_and_verify_linux_update,
    has_linux_update_helper, install_linux_update_with_helper, is_deb_installed, select_linux_update_asset,
};
use crate::settings_pages::UpdateView;
use crate::settings_state::{VERSION, checked_view, checking_view};
use crate::settings_ui::with_app;
use crate::settings_window::refresh;

const RESTART_POLL_MS: u32 = 300;
const CHECK: &str = "Kiểm tra bản mới";

thread_local! {
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static PENDING: RefCell<Option<ReleaseInfo>> = const { RefCell::new(None) };
    static RESTART: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static NOTICE: RefCell<Option<String>> = const { RefCell::new(None) };
}

struct CheckPayload {
    result: Result<ReleaseInfo, String>,
}

struct InstallPayload {
    release: ReleaseInfo,
    result: Result<LinuxInstallOutcome, String>,
}

pub fn take_restart() -> Option<PathBuf> {
    RESTART.take()
}

fn show(view: UpdateView) {
    with_app(|app| {
        app.state.update = view;
        refresh(app);
    });
}

unsafe extern "C" fn on_check_done(data: *mut c_void) -> c_int {
    if data.is_null() {
        return 0;
    }
    let payload = unsafe { Box::from_raw(data as *mut CheckPayload) };
    BUSY.set(false);
    let view = checked_view(VERSION, &payload.result);
    let newer = payload.result.ok().filter(|info| is_newer_version(VERSION, &info.version));
    PENDING.set(newer);
    show(view);
    0
}

pub fn start_check() {
    if BUSY.replace(true) {
        return;
    }
    show(checking_view());
    thread::spawn(move || {
        let payload = Box::into_raw(Box::new(CheckPayload { result: check_latest_release() }));
        unsafe { g_idle_add(Some(on_check_done), payload as *mut c_void) };
    });
}

fn install(info: &ReleaseInfo) -> Result<LinuxInstallOutcome, String> {
    if is_deb_installed() && has_linux_update_helper() {
        return install_linux_update_with_helper(&info.version);
    }
    let (asset, sums) =
        select_linux_update_asset(info).ok_or_else(|| "Bản này chưa có gói cho máy Linux này".to_string())?;
    let staged = download_and_verify_linux_update(&info.version, &asset, &sums, None)?;
    apply_linux_staged_update(&staged)
}

unsafe extern "C" fn finish(_: *mut c_void) -> c_int {
    let window = || with_app(|app| app.chrome.win);
    let Some(win) = window() else {
        return 0;
    };
    if unsafe { gtk_main_level() } > 1 {
        return 1;
    }
    if let Some(notice) = NOTICE.take() {
        show_info_modal(win, "Cập nhật MS Key", &notice);
    }
    if RESTART.with_borrow(Option::is_some)
        && let Some(win) = window()
    {
        unsafe { gtk_widget_destroy(win) };
    }
    0
}

unsafe extern "C" fn on_install_done(data: *mut c_void) -> c_int {
    if data.is_null() {
        return 0;
    }
    let InstallPayload { release, result } = *unsafe { Box::from_raw(data as *mut InstallPayload) };
    BUSY.set(false);
    match result {
        Ok(outcome) => {
            let restarts = outcome.restart_setup.is_some();
            show(UpdateView { status: outcome.message, button: CHECK.to_string(), enabled: !restarts });
            RESTART.set(outcome.restart_setup);
            NOTICE.set(outcome.notice);
            if unsafe { finish(ptr::null_mut()) } != 0 {
                unsafe { g_timeout_add(RESTART_POLL_MS, Some(finish), ptr::null_mut()) };
            }
        }
        Err(err) => {
            let button = format!("Cài bản {}", release.version);
            PENDING.set(Some(release));
            show(UpdateView { status: err, button, enabled: true });
        }
    }
    0
}

fn start_install(info: ReleaseInfo) {
    if BUSY.replace(true) {
        return;
    }
    show(UpdateView {
        status: format!("Đang tải và cài bản {}, có thể mất vài phút", info.version),
        button: "Đang cài…".to_string(),
        enabled: false,
    });
    thread::spawn(move || {
        let result = install(&info);
        let payload = Box::into_raw(Box::new(InstallPayload { release: info, result }));
        unsafe { g_idle_add(Some(on_install_done), payload as *mut c_void) };
    });
}

pub fn on_update_button() {
    if BUSY.get() || with_app(|app| app.is_live) != Some(true) {
        return;
    }
    match PENDING.take() {
        Some(info) => start_install(info),
        None => start_check(),
    }
}
