use std::cell::Cell;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use mskey_core::Config;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, SetTimer};

use crate::state::with_state;
use crate::ui::{DEFERRED_MS, DEFERRED_TIMER, open_modal, refresh_ui_and_tray};
use crate::ui_actions::replace_config;

pub const WM_SYNC_FILE_READ: u32 = 0x800D;

thread_local! {
    static SYNC_REQUEST: Cell<u64> = const { Cell::new(0) };
}

static SYNC_ADOPTION: Mutex<Option<SyncAdoption>> = Mutex::new(None);

struct SyncAdoption {
    request: u64,
    base: Config,
    path: String,
    result: Result<Config, String>,
}

pub fn pick_sync_file(hwnd: HWND) {
    let current = with_state(|st| st.engine.config().sync_config_path.clone());
    if let Some(path) = crate::platform_extra::browse_sync_file_dialog(hwnd, &current) {
        use_sync_file(hwnd, &path.to_string_lossy());
    }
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

pub fn use_sync_file(hwnd: HWND, typed: &str) {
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

pub fn finish_sync_adoption(hwnd: HWND) {
    if open_modal(hwnd).is_some() {
        unsafe { SetTimer(hwnd, DEFERRED_TIMER, DEFERRED_MS, None) };
        return;
    }
    let adoption = SYNC_ADOPTION.lock().unwrap_or_else(PoisonError::into_inner).take();
    let Some(adoption) = adoption.filter(|done| done.request == SYNC_REQUEST.get()) else {
        return;
    };
    match adoption.result {
        Ok(next) if replace_config(&adoption.base, &next) => {}
        Ok(_) => use_sync_file(hwnd, &adoption.path),
        Err(reason) => warn_sync_file(hwnd, &reason),
    }
    refresh_ui_and_tray(hwnd);
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
