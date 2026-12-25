use std::fs;
use std::path::{Path, PathBuf};

#[cfg(windows)]
const RUNNING_APP_WARNING: &str = "MS Key is running: this macro change is saved but becomes active only after MS Key restarts. MS Key 0.2.24 and older can also undo it on the next setting change, so quit it and run this command again if you use one of those versions";

#[cfg(not(windows))]
const RUNNING_APP_WARNING: &str = "MS Key is running and keeps its settings in memory: this macro change is not active yet, and the next setting changed in the app can undo it. Quit MS Key, run this command again, then start MS Key";

pub fn running_app_warning(config_path: &Path) -> Option<&'static str> {
    stale_config_warning(config_path, app_config_path().as_deref(), app_is_running)
}

fn stale_config_warning(
    config_path: &Path,
    app_config: Option<&Path>,
    is_running: impl FnOnce() -> bool,
) -> Option<&'static str> {
    let same_file = app_config.is_some_and(|app| {
        match (fs::canonicalize(app), fs::canonicalize(config_path)) {
            (Ok(app), Ok(config)) => app == config,
            _ => false,
        }
    });
    (same_file && is_running()).then_some(RUNNING_APP_WARNING)
}

#[cfg(windows)]
fn app_config_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|base| PathBuf::from(base).join("MSKey").join("config.json"))
}

#[cfg(target_os = "macos")]
fn app_config_path() -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join(".config").join("mskey").join("config.json"))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn app_config_path() -> Option<PathBuf> {
    None
}

#[cfg(windows)]
fn app_is_running() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn FindWindowW(class_name: *const u16, window_name: *const u16) -> *mut std::ffi::c_void;
    }
    let class_name: Vec<u16> = "MSKeyMainWindow\0".encode_utf16().collect();
    !unsafe { FindWindowW(class_name.as_ptr(), std::ptr::null()) }.is_null()
}

#[cfg(target_os = "macos")]
fn app_is_running() -> bool {
    std::process::Command::new("/usr/bin/pgrep")
        .args(["-x", "MSKey"])
        .output()
        .is_ok_and(|out| out.status.success())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn app_is_running() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warns_only_for_the_live_config_of_a_running_app() {
        let dir = std::env::temp_dir().join(format!("mskey_app_state_{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create scratch dir");
        let live = dir.join("config.json");
        let other = dir.join("other.json");
        fs::write(&live, "{}").expect("write live config");
        fs::write(&other, "{}").expect("write other config");
        let indirect = dir.join(".").join("config.json");

        assert_eq!(
            stale_config_warning(&indirect, Some(&live), || true),
            Some(RUNNING_APP_WARNING)
        );
        assert!(stale_config_warning(&live, Some(&live), || false).is_none());
        assert!(stale_config_warning(&other, Some(&live), || true).is_none());
        assert!(stale_config_warning(&other, Some(&dir.join("missing.json")), || true).is_none());
        assert!(stale_config_warning(&live, None, || true).is_none());
        fs::remove_dir_all(&dir).expect("remove scratch dir");
    }
}
