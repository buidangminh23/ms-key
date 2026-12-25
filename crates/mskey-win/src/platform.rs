use std::env;
use std::ffi::c_void;
use std::fs;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use mskey_core::{Config, ConfigLock};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE, LocalFree,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FILE_SHARE_READ, FindCloseChangeNotification, FindFirstChangeNotificationW,
    FindNextChangeNotification,
};
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey,
    RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows_sys::Win32::System::StationsAndDesktops::{
    GetProcessWindowStation, GetThreadDesktop, GetUserObjectInformationW, UOI_NAME,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetCurrentThreadId, INFINITE, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetClassNameW, GetForegroundWindow,
    GetWindowThreadProcessId, PostMessageW, SW_SHOWNORMAL,
};

use crate::state::{WM_APP_CONFIG_RELOADED, WM_APP_OPEN_MAIN, with_state};

const ERROR_ALREADY_EXISTS: u32 = 183;
const RELAUNCH_WAIT_ATTEMPTS: u32 = 160;
const CONFIG_READ_ATTEMPTS: u32 = 10;
const CONFIG_READ_PAUSE: Duration = Duration::from_millis(100);
const CONFIG_SETTLE: Duration = Duration::from_millis(100);
const CONFIG_WATCH_RETRY: Duration = Duration::from_secs(5);
const LAST_SAVE_WAIT: Duration = Duration::from_secs(3);
const LAST_SYNC_WAIT: Duration = Duration::from_millis(1500);

pub fn to_wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub fn from_wide_slice(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end])
}

pub struct InstanceGuard(HANDLE);

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn user_object_name(handle: *mut c_void) -> String {
    if handle.is_null() {
        return String::new();
    }
    let mut needed = 0u32;
    let mut buf = [0u16; 128];
    let ok = unsafe {
        GetUserObjectInformationW(
            handle,
            UOI_NAME,
            buf.as_mut_ptr() as *mut c_void,
            (buf.len() * 2) as u32,
            &mut needed,
        )
    };
    if ok == 0 || needed < 2 {
        return String::new();
    }
    let units = ((needed as usize) / 2).min(buf.len());
    from_wide_slice(&buf[..units])
}

fn current_desktop_tag() -> String {
    let winsta = unsafe { GetProcessWindowStation() };
    let desktop = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
    let ws = user_object_name(winsta);
    let dk = user_object_name(desktop);
    match (ws.is_empty(), dk.is_empty()) {
        (false, false) => format!("{ws}\\{dk}"),
        (true, false) => dk,
        (false, true) => ws,
        (true, true) => "default".to_string(),
    }
}

fn single_instance_mutex_name_for(desktop_tag: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in desktop_tag.to_ascii_lowercase().as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("Local\\MSKey_SingleInstance_{hash:016x}")
}

fn try_create_single_instance_mutex(name: &[u16]) -> Option<InstanceGuard> {
    let handle = unsafe { CreateMutexW(ptr::null(), 1, name.as_ptr()) };
    if handle.is_null() {
        return None;
    }
    let err = unsafe { GetLastError() };
    if err == ERROR_ALREADY_EXISTS {
        unsafe {
            CloseHandle(handle);
        }
        return None;
    }
    Some(InstanceGuard(handle))
}

pub fn acquire_single_instance_for(wait_for_release: bool) -> Option<InstanceGuard> {
    let mutex_name = single_instance_mutex_name_for(&current_desktop_tag());
    acquire_named_instance(&mutex_name, wait_for_release)
}

fn acquire_named_instance(mutex_name: &str, wait_for_release: bool) -> Option<InstanceGuard> {
    let name = to_wide(mutex_name);
    let attempts = if wait_for_release { RELAUNCH_WAIT_ATTEMPTS } else { 1 };
    for idx in 0..attempts {
        if let Some(guard) = try_create_single_instance_mutex(&name) {
            return Some(guard);
        }
        if idx + 1 < attempts {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    None
}

pub fn signal_existing_instance() -> bool {
    let cls = to_wide("MSKeyMainWindow");
    for attempt in 0..4 {
        let hwnd = unsafe { FindWindowW(cls.as_ptr(), ptr::null()) };
        if !hwnd.is_null() {
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(hwnd, &mut pid);
                if pid != 0 {
                    let _ = AllowSetForegroundWindow(pid);
                }
            }
            return unsafe { PostMessageW(hwnd, WM_APP_OPEN_MAIN, 0, 0) } != 0;
        }
        if attempt < 3 {
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    false
}

pub fn config_file_path() -> PathBuf {
    let base = env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("MSKey").join("config.json")
}

struct StoredConfig {
    config: Option<Config>,
    bytes: Option<Vec<u8>>,
}

fn read_stored_config(path: &Path, attempts: u32, pause: Duration) -> io::Result<StoredConfig> {
    let mut attempt = 1;
    let bytes = loop {
        match fs::read(path) {
            Ok(bytes) => break bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(StoredConfig { config: None, bytes: None });
            }
            Err(err) if attempt >= attempts => return Err(err),
            Err(_) => {
                attempt += 1;
                std::thread::sleep(pause);
            }
        }
    };
    let loaded = Config::load_json(&String::from_utf8_lossy(&bytes));
    if !bytes.is_empty() && !matches!(loaded, Some((_, false))) {
        set_aside(path, &bytes);
    }
    Ok(StoredConfig { config: loaded.map(|(config, _)| config), bytes: Some(bytes) })
}

fn set_aside(path: &Path, bytes: &[u8]) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let mut copy = path.as_os_str().to_owned();
    copy.push(format!(".unreadable-{stamp}.bak"));
    let copy = PathBuf::from(copy);
    if let Err(err) = fs::write(&copy, bytes) {
        crate::crash::log_error(&format!("cannot write {}: {err}", copy.display()));
    }
}

pub fn adopt_sync_file(current: &Config, path: &str) -> Result<Config, String> {
    let mut next = current.clone();
    if !path.is_empty() {
        match fs::read(path) {
            Ok(bytes) => {
                let raw = String::from_utf8_lossy(&bytes);
                if !raw.trim().is_empty() {
                    let (shared, _) = Config::load_json(&raw)
                        .ok_or_else(|| "Tệp này không phải cấu hình MS Key.".to_string())?;
                    next = shared;
                    next.keep_user_data_from(current);
                    next.keep_machine_settings_from(current);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.to_string()),
        }
    }
    next.sync_config_path = path.to_string();
    Ok(next)
}

struct LastKnown {
    settings: Option<String>,
    file: Option<Vec<u8>>,
    detached: bool,
}

impl LastKnown {
    const fn nothing() -> Self {
        Self { settings: None, file: None, detached: false }
    }
}

static LAST_KNOWN: Mutex<LastKnown> = Mutex::new(LastKnown::nothing());
static SAVE_FAILURE_SHOWN: AtomicBool = AtomicBool::new(false);
static SAVE_ERROR: Mutex<Option<String>> = Mutex::new(None);
static SAVE_QUEUE: JobQueue<()> = JobQueue::new("mskey-config-save", store_config, |_, _| {});
static SYNC_QUEUE: SyncQueue = new_sync_queue();

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn warn_in_background(body: String) {
    if cfg!(test) {
        return;
    }
    let shown = std::thread::Builder::new()
        .name("mskey-warning".into())
        .spawn(move || crate::trace_win::warn(ptr::null_mut(), &body));
    if let Err(err) = shown {
        crate::crash::log_error(&format!("cannot show a warning: {err}"));
    }
}

pub fn load_config() -> Config {
    let path = config_file_path();
    match load_config_at(&path, &mut locked(&LAST_KNOWN), CONFIG_READ_ATTEMPTS, CONFIG_READ_PAUSE) {
        (config, None) => config,
        (config, Some(err)) => {
            crate::crash::log_error(&format!("cannot read {}: {err}", path.display()));
            warn_in_background(format!(
                "Không đọc được tệp cấu hình nên MS Key đang tạm dùng thiết lập mặc định. Tệp của bạn được giữ nguyên.\n\n{}\n{err}\n\nHãy mở lại MS Key sau khi tệp đọc được.",
                path.display()
            ));
            config
        }
    }
}

fn load_config_at(
    path: &Path,
    known: &mut LastKnown,
    attempts: u32,
    pause: Duration,
) -> (Config, Option<io::Error>) {
    let _lock = ConfigLock::acquire(path);
    let stored = match read_stored_config(path, attempts, pause) {
        Ok(stored) => stored,
        Err(err) => {
            let fallback = Config::default();
            *known = LastKnown { settings: fallback.to_json_pretty().ok(), file: None, detached: true };
            return (fallback, Some(err));
        }
    };
    let mut config = stored.config.unwrap_or_default();
    let mut file = stored.bytes;
    let sync_path = PathBuf::from(config.sync_config_path.trim());
    if !sync_path.as_os_str().is_empty() {
        match config.pull_from_sync_file(path, &sync_path) {
            Ok(Some(merged)) => {
                file = merged.to_json_pretty().ok().map(String::into_bytes);
                config = merged;
            }
            Ok(None) => {}
            Err(err) => {
                crate::crash::log_error(&format!("cannot read {}: {err}", sync_path.display()));
            }
        }
    }
    *known = LastKnown { settings: config.to_json_pretty().ok(), file, detached: false };
    (config, None)
}

pub fn save_config() {
    if cfg!(test) {
        return;
    }
    SAVE_QUEUE.push(());
}

pub fn save_error() -> Option<String> {
    locked(&SAVE_ERROR).clone()
}

pub fn note_save_outcome(error: Option<String>) -> bool {
    let mut slot = locked(&SAVE_ERROR);
    let changed = *slot != error;
    *slot = error;
    changed
}

fn announce_save_outcome(error: Option<String>) -> bool {
    let main = with_state(|st| st.main_hwnd) as windows_sys::Win32::Foundation::HWND;
    if note_save_outcome(error) && !main.is_null() {
        unsafe { PostMessageW(main, crate::state::WM_APP_SYNC_UI, 0, 0) };
    }
    !main.is_null() && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(main) } != 0
}

fn store_config((): ()) {
    let path = config_file_path();
    let stored = save_current_config_at(&path, &LAST_KNOWN, current_config);
    match stored {
        Ok(push) => {
            SAVE_FAILURE_SHOWN.store(false, Ordering::Release);
            announce_save_outcome(None);
            if let Some(push) = push {
                SYNC_QUEUE.push(push);
            }
        }
        Err(err) => {
            crate::crash::log_error(&format!("cannot write {}: {err}", path.display()));
            let shown_in_window = announce_save_outcome(Some(err.to_string()));
            if !shown_in_window && first_failure(&SAVE_FAILURE_SHOWN) {
                warn_in_background(format!(
                    "Không lưu được cấu hình. Thay đổi vừa rồi sẽ mất khi MS Key đóng.\n\n{}\n{err}",
                    path.display()
                ));
            }
        }
    }
}

fn first_failure(shown: &AtomicBool) -> bool {
    !shown.swap(true, Ordering::AcqRel)
}

fn current_config() -> Config {
    with_state(|st| st.engine.config().clone())
}

fn save_current_config_at(
    path: &Path,
    known: &Mutex<LastKnown>,
    current: impl FnOnce() -> Config,
) -> io::Result<Option<SyncPush>> {
    let mut known = locked(known);
    save_config_at(path, &current(), &mut known)
}

#[derive(Debug)]
struct Reloaded {
    before: Config,
    after: Config,
    has_unsaved_changes: bool,
}

fn reload_config_at(
    path: &Path,
    known: &Mutex<LastKnown>,
    current: impl Fn() -> Config,
    swap: impl Fn(&Config, &Config) -> bool,
) -> io::Result<Option<Reloaded>> {
    let mut known = locked(known);
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    if known.file.as_ref() == Some(&bytes) {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let (Some(base), Some((stored, false))) = (known.settings.clone(), Config::load_json(&text)) else {
        return Ok(None);
    };
    loop {
        let before = current();
        let Some((after, _)) = merge_into_unseen_config(&before, &base, &text)
            .and_then(|merged| Config::load_json(&merged))
        else {
            return Ok(None);
        };
        if swap(&before, &after) {
            let has_unsaved_changes = after != stored;
            let settings = stored.to_json_pretty().ok();
            *known = LastKnown { settings, file: Some(bytes), detached: false };
            return Ok(Some(Reloaded { before, after, has_unsaved_changes }));
        }
    }
}

fn take_outside_changes() -> io::Result<()> {
    let swap = |before: &Config, after: &Config| with_state(|st| st.swap_config(before, after));
    let reloaded = reload_config_at(&config_file_path(), &LAST_KNOWN, current_config, swap)?;
    let Some(Reloaded { before, after, has_unsaved_changes }) = reloaded else {
        return Ok(());
    };
    if has_unsaved_changes {
        save_config();
    }
    if before == after {
        return Ok(());
    }
    if crate::ui_actions::startup_differs(&before, &after) {
        sync_startup_setting_in_background(after.auto_start, after.run_as_admin);
    }
    let window = with_state(|st| st.main_window());
    if !window.is_null() && unsafe { PostMessageW(window, WM_APP_CONFIG_RELOADED, 0, 0) } == 0 {
        crate::crash::log_error("cannot show the settings changed by another program");
    }
    Ok(())
}

fn watch_folder(folder: &Path, mut check: impl FnMut() -> bool) -> io::Result<()> {
    let wide: Vec<u16> = folder.as_os_str().encode_wide().chain(Some(0)).collect();
    let changes = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
    let watch = unsafe { FindFirstChangeNotificationW(wide.as_ptr(), 0, changes) };
    if watch == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let mut ended = Ok(());
    while check() {
        let changed = unsafe { WaitForSingleObject(watch, INFINITE) } == WAIT_OBJECT_0;
        std::thread::sleep(CONFIG_SETTLE);
        if !changed || unsafe { FindNextChangeNotification(watch) } == 0 {
            ended = Err(io::Error::last_os_error());
            break;
        }
    }
    unsafe { FindCloseChangeNotification(watch) };
    ended
}

fn follow_config_file() {
    let path = config_file_path();
    let folder = path.parent().unwrap_or(Path::new("."));
    let unreadable = AtomicBool::new(false);
    let unwatched = AtomicBool::new(false);
    let check = || {
        for attempt in 1..=CONFIG_READ_ATTEMPTS {
            match take_outside_changes() {
                Ok(()) => {
                    unreadable.store(false, Ordering::Relaxed);
                    break;
                }
                Err(_) if attempt < CONFIG_READ_ATTEMPTS => std::thread::sleep(CONFIG_READ_PAUSE),
                Err(err) => {
                    if first_failure(&unreadable) {
                        crate::crash::log_error(&format!("cannot read {}: {err}", path.display()));
                    }
                }
            }
        }
        true
    };
    loop {
        let watched = fs::create_dir_all(folder).and_then(|()| watch_folder(folder, check));
        if let Err(err) = watched
            && first_failure(&unwatched)
        {
            crate::crash::log_error(&format!("cannot watch {}: {err}", folder.display()));
        }
        std::thread::sleep(CONFIG_WATCH_RETRY);
        check();
    }
}

pub fn watch_config_file() {
    let watcher = std::thread::Builder::new().name("mskey-config-watch".into()).spawn(follow_config_file);
    if let Err(err) = watcher {
        crate::crash::log_error(&format!("cannot watch the settings file: {err}"));
    }
}

fn save_config_at(
    path: &Path,
    cfg: &Config,
    known: &mut LastKnown,
) -> io::Result<Option<SyncPush>> {
    let _lock = ConfigLock::acquire(path);
    let json = cfg.to_json_pretty()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let stored = match fs::read(path) {
        Ok(stored) => Some(stored),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    let previous_local = stored.as_deref().map(|bytes| String::from_utf8_lossy(bytes).into_owned());
    let body = match (&known.settings, &stored, &previous_local) {
        (Some(settings), Some(bytes), Some(text))
            if !bytes.is_empty() && known.file.as_ref() != Some(bytes) =>
        {
            merge_into_unseen_config(cfg, settings, text).unwrap_or_else(|| {
                set_aside(path, bytes);
                json.clone()
            })
        }
        _ => json.clone(),
    };
    write_file_atomically(path, body.as_bytes())?;
    let file_is_ours = body == json
        || Config::load_json(&body).is_some_and(|(config, lossy)| !lossy && config == *cfg);
    known.settings = Some(json);
    known.file = file_is_ours.then(|| body.into_bytes());

    let sync_path = PathBuf::from(cfg.sync_config_path.trim());
    if known.detached || sync_path.as_os_str().is_empty() || sync_path == path {
        return Ok(None);
    }
    Ok(Some(SyncPush { config: cfg.clone(), local_path: path.to_path_buf(), previous_local, sync_path }))
}

fn merge_into_unseen_config(cfg: &Config, base: &str, stored: &str) -> Option<String> {
    let (before, _) = Config::load_json(stored)?;
    let (mut base, _) = Config::load_json(base)?;
    let path_changed = base.sync_config_path.trim() != cfg.sync_config_path.trim();
    base.sync_config_path.clone_from(&cfg.sync_config_path);
    let merged = cfg.sync_file_update(Some(&base.to_json_pretty().ok()?), Some(stored))?;
    if path_changed || before.sync_config_path == cfg.sync_config_path {
        return Some(merged);
    }
    let mut value: serde_json::Value = serde_json::from_str(&merged).ok()?;
    value["sync_config_path"] = before.sync_config_path.into();
    serde_json::to_string_pretty(&value).ok()
}

struct SyncPush {
    config: Config,
    local_path: PathBuf,
    previous_local: Option<String>,
    sync_path: PathBuf,
}

impl SyncPush {
    fn run(self) {
        let pushed = self.config.push_to_sync_file(
            &self.local_path,
            self.previous_local.as_deref(),
            &self.sync_path,
        );
        if let Err(err) = pushed {
            crate::crash::log_error(&format!("cannot sync {}: {err}", self.sync_path.display()));
        }
    }
}

type SyncQueue = JobQueue<SyncPush>;

const fn new_sync_queue() -> SyncQueue {
    JobQueue::new("mskey-config-sync", SyncPush::run, |replaced, next| {
        if replaced.sync_path == next.sync_path {
            next.previous_local = replaced.previous_local;
        }
    })
}

struct JobQueue<T: 'static> {
    name: &'static str,
    run: fn(T),
    absorb: fn(T, &mut T),
    state: Mutex<JobQueueState<T>>,
    idle: Condvar,
}

struct JobQueueState<T> {
    waiting: Option<T>,
    running: bool,
}

impl<T: Send> JobQueue<T> {
    const fn new(name: &'static str, run: fn(T), absorb: fn(T, &mut T)) -> Self {
        Self {
            name,
            run,
            absorb,
            state: Mutex::new(JobQueueState { waiting: None, running: false }),
            idle: Condvar::new(),
        }
    }

    fn push(&'static self, mut next: T) {
        let mut state = locked(&self.state);
        if let Some(replaced) = state.waiting.take() {
            (self.absorb)(replaced, &mut next);
        }
        state.waiting = Some(next);
        if state.running {
            return;
        }
        state.running = true;
        drop(state);
        let worker = std::thread::Builder::new().name(self.name.into()).spawn(|| self.drain());
        if let Err(err) = worker {
            crate::crash::log_error(&format!("cannot start {}: {err}", self.name));
            self.drain();
        }
    }

    fn drain(&self) {
        loop {
            let next = {
                let mut state = locked(&self.state);
                let next = state.waiting.take();
                if next.is_none() {
                    state.running = false;
                    self.idle.notify_all();
                }
                next
            };
            let Some(next) = next else {
                return;
            };
            (self.run)(next);
        }
    }

    fn wait_idle(&self, timeout: Duration) -> bool {
        let state = locked(&self.state);
        let (state, _) = self
            .idle
            .wait_timeout_while(state, timeout, |state| state.running)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        !state.running
    }
}

pub fn finish_config_writes() {
    let until = Instant::now() + LAST_SAVE_WAIT;
    if !SAVE_QUEUE.wait_idle(LAST_SAVE_WAIT) {
        crate::crash::log_error("closed before the last setting change was written");
    }
    let left = until.saturating_duration_since(Instant::now()).min(LAST_SYNC_WAIT);
    if !SYNC_QUEUE.wait_idle(left) {
        crate::crash::log_error("closed before the sync file was updated; the next save retries it");
    }
}

fn write_file_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut staged = path.as_os_str().to_owned();
    staged.push(".tmp");
    let staged = PathBuf::from(staged);
    let Ok(mut file) = fs::File::create(&staged) else {
        return fs::write(path, bytes);
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = written {
        let _ = fs::remove_file(&staged);
        return Err(err);
    }
    if fs::rename(&staged, path).is_err() {
        let direct = fs::write(path, bytes);
        let _ = fs::remove_file(&staged);
        return direct;
    }
    Ok(())
}

pub fn is_elevated() -> bool {
    let mut token: HANDLE = ptr::null_mut();
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if ok == 0 || token.is_null() {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut returned = 0u32;
    let res = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            &mut elevation as *mut _ as *mut _,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    };
    unsafe {
        CloseHandle(token);
    }
    res != 0 && elevation.TokenIsElevated != 0
}

pub fn relaunch_as_admin(show: bool) -> bool {
    let Ok(exe) = env::current_exe() else {
        return false;
    };
    let verb = to_wide("runas");
    let file = to_wide(&exe.to_string_lossy());
    let params = to_wide(if show { "--relaunch --show" } else { "--relaunch" });
    let ret = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ptr(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    (ret as isize) > 32
}

pub fn sync_startup_setting_in_background(auto_start: bool, run_as_admin: bool) {
    if cfg!(test) {
        return;
    }
    queue_startup_sync(auto_start, run_as_admin, TaskPolicy::CreateOrRefresh);
}

fn queue_startup_sync(auto_start: bool, run_as_admin: bool, policy: TaskPolicy) {
    static WANTED: std::sync::Mutex<Option<(bool, bool, TaskPolicy)>> = std::sync::Mutex::new(None);
    static WORKER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    *WANTED.lock().unwrap_or_else(|e| e.into_inner()) = Some((auto_start, run_as_admin, policy));
    let _ = std::thread::Builder::new()
        .name("mskey-autostart".into())
        .spawn(|| {
            let _worker = WORKER.lock().unwrap_or_else(|e| e.into_inner());
            let latest = WANTED.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some((auto_start, run_as_admin, policy)) = latest {
                sync_startup_setting(auto_start, run_as_admin, policy);
            }
        });
}

pub fn sync_startup_at_launch(auto_start: bool, run_as_admin: bool) {
    let development_build = env::current_exe()
        .is_ok_and(|exe| exe.components().any(|part| part.as_os_str() == "target"));
    let config_unreadable = locked(&LAST_KNOWN).detached;
    if !development_build && !config_unreadable {
        queue_startup_sync(auto_start, run_as_admin, TaskPolicy::RefreshOnly);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskPolicy {
    CreateOrRefresh,
    RefreshOnly,
}

#[derive(Debug, PartialEq, Eq)]
enum StartupEntry {
    Nothing,
    RunValue,
    ElevatedTask,
}

#[derive(Debug, PartialEq, Eq)]
enum StartupTarget {
    Missing,
    Unreadable,
    Disabled,
    Exe(PathBuf),
}

fn launch_keeps_startup_entries(
    entries: &[StartupTarget],
    current: &Path,
    exists: impl Fn(&Path) -> bool,
) -> bool {
    let current = current.to_string_lossy().to_lowercase();
    entries.iter().any(|entry| match entry {
        StartupTarget::Missing => false,
        StartupTarget::Unreadable | StartupTarget::Disabled => true,
        StartupTarget::Exe(exe) => exe.to_string_lossy().to_lowercase() != current && exists(exe),
    })
}

fn command_exe(command: &str) -> PathBuf {
    let command = command.trim();
    if let Some(quoted) = command.strip_prefix('"') {
        return PathBuf::from(quoted.split('"').next().unwrap_or_default());
    }
    let end = command.to_ascii_lowercase().find(".exe").map_or(command.len(), |at| at + 4);
    PathBuf::from(&command[..end])
}

fn run_value_target() -> StartupTarget {
    let run_key = to_wide(RUN_KEY);
    let value_name = to_wide(RUN_VALUE);
    let mut text = vec![0u16; 4096];
    let mut size = (text.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            run_key.as_ptr(),
            value_name.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            text.as_mut_ptr() as *mut _,
            &mut size,
        )
    };
    match status {
        0 => StartupTarget::Exe(command_exe(&from_wide_slice(&text))),
        ERROR_FILE_NOT_FOUND => StartupTarget::Missing,
        _ => StartupTarget::Unreadable,
    }
}

fn task_target(stored: io::Result<Vec<u8>>) -> StartupTarget {
    let bytes = match stored {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return StartupTarget::Missing,
        Err(_) => return StartupTarget::Unreadable,
    };
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    let xml = String::from_utf16_lossy(&units);
    if xml.contains("<Enabled>false</Enabled>") {
        return StartupTarget::Disabled;
    }
    xml.split_once("<Command>")
        .and_then(|(_, rest)| rest.split_once("</Command>"))
        .map_or(StartupTarget::Unreadable, |(command, _)| {
            StartupTarget::Exe(command_exe(&xml_unescape(command)))
        })
}

fn autostart_task_target() -> StartupTarget {
    let windows = env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    task_target(fs::read(windows.join(r"System32\Tasks").join(AUTOSTART_TASK)))
}

fn choose_startup_entry(
    auto_start: bool,
    run_as_admin: bool,
    elevated: bool,
    policy: TaskPolicy,
    task_exists: impl FnOnce() -> bool,
    register_task: impl FnOnce() -> bool,
) -> StartupEntry {
    if !auto_start {
        return StartupEntry::Nothing;
    }
    if !run_as_admin {
        return StartupEntry::RunValue;
    }
    let exists = task_exists();
    let may_register = elevated && (exists || policy == TaskPolicy::CreateOrRefresh);
    if (may_register && register_task()) || exists {
        StartupEntry::ElevatedTask
    } else {
        StartupEntry::RunValue
    }
}

fn sync_startup_setting(auto_start: bool, run_as_admin: bool, policy: TaskPolicy) {
    static SERIAL: Mutex<()> = Mutex::new(());
    let _serial = locked(&SERIAL);
    if policy == TaskPolicy::RefreshOnly
        && env::current_exe().is_ok_and(|exe| {
            let entries = [run_value_target(), autostart_task_target()];
            launch_keeps_startup_entries(&entries, &exe, Path::is_file)
        })
    {
        return;
    }
    let entry = choose_startup_entry(
        auto_start,
        run_as_admin,
        is_elevated(),
        policy,
        autostart_task_exists,
        register_autostart_task,
    );
    if entry == StartupEntry::RunValue {
        match env::current_exe() {
            Ok(exe) => set_run_value(Some(&format!("\"{}\"", exe.display()))),
            Err(err) => crate::crash::log_error(&format!("cannot register autostart: {err}")),
        }
    } else {
        set_run_value(None);
    }
    if entry != StartupEntry::ElevatedTask && autostart_task_exists() {
        delete_autostart_task();
    }
}

fn set_run_value(command: Option<&str>) {
    let run_key = to_wide(RUN_KEY);
    let value_name = to_wide(RUN_VALUE);
    let mut hkey: HKEY = ptr::null_mut();
    let opened = unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, run_key.as_ptr(), 0, KEY_WRITE | KEY_READ, &mut hkey)
    };
    if opened != 0 {
        crate::crash::log_error(&format!("cannot open the Run key: error {opened}"));
        return;
    }
    let status = match command {
        Some(command) => {
            let wide = to_wide(command);
            unsafe {
                RegSetValueExW(
                    hkey,
                    value_name.as_ptr(),
                    0,
                    REG_SZ,
                    wide.as_ptr() as *const u8,
                    (wide.len() * 2) as u32,
                )
            }
        }
        None => unsafe { RegDeleteValueW(hkey, value_name.as_ptr()) },
    };
    unsafe {
        RegCloseKey(hkey);
    }
    if status != 0 && !(command.is_none() && status == ERROR_FILE_NOT_FOUND) {
        crate::crash::log_error(&format!("cannot update the Run value: error {status}"));
    }
}

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "MSKey";
const AUTOSTART_TASK: &str = "MSKeyAutoStart";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn schtasks() -> Command {
    let mut cmd = Command::new("schtasks");
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

fn autostart_task_exists() -> bool {
    schtasks()
        .args(["/Query", "/TN", AUTOSTART_TASK])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn run_schtasks(cmd: &mut Command, action: &str) -> bool {
    let reason = match cmd.output() {
        Ok(output) if output.status.success() => return true,
        Ok(output) => format!("{} {}", output.status, String::from_utf8_lossy(&output.stderr).trim()),
        Err(err) => err.to_string(),
    };
    crate::crash::log_error(&format!("cannot {action} the autostart task: {reason}"));
    false
}

fn delete_autostart_task() {
    run_schtasks(schtasks().args(["/Delete", "/TN", AUTOSTART_TASK, "/F"]), "delete");
}

fn register_autostart_task() -> bool {
    let Ok(exe) = env::current_exe() else {
        return false;
    };
    let Some(sid) = current_user_sid() else {
        return false;
    };
    let xml = autostart_task_xml(&exe, &sid);
    let path = env::temp_dir().join(format!("mskey-autostart-{}.xml", std::process::id()));
    let mut bytes = vec![0xFF, 0xFE];
    for unit in xml.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let pinned = match write_pinned_file(&path, &bytes) {
        Ok(pinned) => pinned,
        Err(err) => {
            crate::crash::log_error(&format!("cannot write {}: {err}", path.display()));
            let _ = fs::remove_file(&path);
            return false;
        }
    };
    let created = run_schtasks(
        schtasks().args(["/Create", "/TN", AUTOSTART_TASK, "/F", "/XML"]).arg(&path),
        "create",
    );
    drop(pinned);
    let _ = fs::remove_file(&path);
    created
}

fn write_pinned_file(path: &Path, bytes: &[u8]) -> io::Result<fs::File> {
    fs::write(path, bytes)?;
    let mut pinned = fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path)?;
    let mut stored = Vec::with_capacity(bytes.len());
    pinned.read_to_end(&mut stored)?;
    if stored != bytes {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the file changed after it was written"));
    }
    Ok(pinned)
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn xml_unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn autostart_task_xml(exe: &Path, user_sid: &str) -> String {
    let command = xml_escape(&exe.display().to_string());
    let work_dir = exe
        .parent()
        .map(|p| xml_escape(&p.display().to_string()))
        .unwrap_or_default();
    let sid = xml_escape(user_sid);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Start MS Key when this user signs in</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{sid}</UserId>
      <Delay>PT5S</Delay>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>3</Count>
    </RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <WorkingDirectory>{work_dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#
    )
}

fn current_user_sid() -> Option<String> {
    let mut token: HANDLE = ptr::null_mut();
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened == 0 || token.is_null() {
        return None;
    }
    let mut needed = 0u32;
    unsafe {
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed);
    }
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr() as *mut _,
            (buffer.len() * 8) as u32,
            &mut needed,
        )
    };
    unsafe {
        CloseHandle(token);
    }
    if ok == 0 {
        return None;
    }
    let user = unsafe { &*(buffer.as_ptr() as *const TOKEN_USER) };
    let mut text: *mut u16 = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 || text.is_null() {
        return None;
    }
    let mut len = 0usize;
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    unsafe {
        LocalFree(text as *mut _);
    }
    Some(sid)
}

fn process_name_from_pid(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    let proc_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if proc_handle.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 512];
    let mut size = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(proc_handle, 0, buf.as_mut_ptr(), &mut size) };
    unsafe {
        CloseHandle(proc_handle);
    }
    if ok != 0 && size > 0 {
        let full = from_wide_slice(&buf[..size as usize]);
        if let Some(name) = PathBuf::from(full).file_name() {
            return name.to_string_lossy().into_owned();
        }
    }
    String::new()
}

pub fn query_foreground_info() -> (HWND, String, String, bool) {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return (ptr::null_mut(), String::new(), String::new(), true);
    }
    let mut pid = 0u32;
    let tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    let hkl = unsafe { GetKeyboardLayout(tid) } as usize;
    let lang_id = (hkl & 0xFFFF) as u16;
    let primary = lang_id & 0x03FF;
    let is_latin_us = primary == 0 || primary == 0x09;

    let mut class_buf = [0u16; 128];
    let clen = unsafe { GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32) };
    let class_name = if clen > 0 {
        from_wide_slice(&class_buf[..clen as usize])
    } else {
        String::new()
    };

    let proc_name = process_name_from_pid(pid);
    (hwnd, proc_name, class_name, is_latin_us)
}

pub fn read_clipboard_text() -> Option<String> {
    crate::platform_extra::read_clipboard_text()
}

pub fn write_clipboard_text(text: &str) -> bool {
    crate::platform_extra::write_clipboard_text(text)
}

pub fn play_switch_beep() {
    unsafe {
        MessageBeep(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mskey_core::MacroEntry;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = env::temp_dir().join(format!("mskey-platform-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn config_with(shortcuts: &[&str], sync_path: &Path) -> Config {
        Config {
            macros: shortcuts
                .iter()
                .map(|shortcut| MacroEntry {
                    shortcut: shortcut.to_string(),
                    expansion: "x".into(),
                    enabled: true,
                })
                .collect(),
            sync_config_path: sync_path.to_string_lossy().into_owned(),
            ..Config::default()
        }
    }

    fn write_config(path: &Path, config: &Config) {
        fs::write(path, config.to_json_pretty().unwrap()).unwrap();
    }

    fn shortcuts_in(path: &Path) -> Vec<String> {
        let config = Config::load_json(&fs::read_to_string(path).unwrap()).unwrap().0;
        config.macros.into_iter().map(|entry| entry.shortcut).collect()
    }

    fn load(path: &Path, known: &mut LastKnown) -> (Config, Option<io::Error>) {
        load_config_at(path, known, 2, Duration::from_millis(1))
    }

    fn save(path: &Path, config: &Config) {
        if let Some(push) = save_config_at(path, config, &mut LastKnown::nothing()).unwrap() {
            push.run();
        }
    }

    #[test]
    fn a_locked_config_is_never_replaced_by_defaults() {
        let dir = Scratch::new("locked");
        let path = dir.file("config.json");
        let sync = dir.file("shared.json");
        let mut stored = config_with(&["vn"], &sync);
        stored.modern_tone = !Config::default().modern_tone;
        write_config(&path, &stored);

        let mut known = LastKnown::nothing();
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let (mut config, err) = load(&path, &mut known);
        assert!(err.is_some());
        assert!(config.macros.is_empty());
        config.vietnamese_enabled = !config.vietnamese_enabled;
        assert!(save_config_at(&path, &config, &mut known).is_err());
        drop(lock);

        assert!(save_config_at(&path, &config, &mut known).unwrap().is_none());
        let (restored, err) = load(&path, &mut LastKnown::nothing());
        assert!(err.is_none());
        assert_eq!(restored.macros, stored.macros);
        assert_eq!(restored.modern_tone, stored.modern_tone);
        assert_eq!(restored.sync_config_path, stored.sync_config_path);
        assert_eq!(restored.vietnamese_enabled, config.vietnamese_enabled);

        config.vietnamese_enabled = !config.vietnamese_enabled;
        save_config_at(&path, &config, &mut known).unwrap();
        assert_eq!(load(&path, &mut LastKnown::nothing()).0.vietnamese_enabled, config.vietnamese_enabled);
        assert!(!sync.exists());
    }

    #[test]
    fn a_briefly_locked_config_is_read_on_a_later_attempt() {
        let dir = Scratch::new("brief-lock");
        let path = dir.file("config.json");
        write_config(&path, &config_with(&["vn"], Path::new("")));
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(lock);
        });
        let (config, err) = load_config_at(&path, &mut LastKnown::nothing(), 200, Duration::from_millis(10));
        release.join().unwrap();
        assert!(err.is_none());
        assert_eq!(config.macros.len(), 1);
    }

    #[test]
    fn a_missing_config_starts_from_defaults_and_can_be_saved() {
        let dir = Scratch::new("missing");
        let path = dir.file("MSKey").join("config.json");
        let mut known = LastKnown::nothing();
        let (config, err) = load(&path, &mut known);
        assert!(err.is_none() && !known.detached);
        assert_eq!(config, Config::default());
        save_config_at(&path, &config, &mut known).unwrap();
        assert!(path.is_file());
    }

    #[test]
    fn failed_saves_are_reported_and_keep_the_old_file() {
        let dir = Scratch::new("save-error");
        let path = dir.file("config.json");
        fs::create_dir(&path).unwrap();
        assert!(save_config_at(&path, &Config::default(), &mut LastKnown::nothing()).is_err());
        assert!(!dir.file("config.json.tmp").exists());

        let locked_path = dir.file("locked.json");
        write_config(&locked_path, &config_with(&["vn"], Path::new("")));
        let bytes = fs::read(&locked_path).unwrap();
        for known in [LastKnown::nothing(), LastKnown { detached: true, ..LastKnown::nothing() }] {
            let mut known = known;
            let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&locked_path).unwrap();
            assert!(save_config_at(&locked_path, &Config::default(), &mut known).is_err());
            drop(lock);
            assert_eq!(fs::read(&locked_path).unwrap(), bytes);
        }
        let read_only = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&locked_path)
            .unwrap();
        assert!(save_config_at(&locked_path, &Config::default(), &mut LastKnown::nothing()).is_err());
        drop(read_only);
        assert_eq!(fs::read(&locked_path).unwrap(), bytes);
        assert!(!dir.file("locked.json.tmp").exists());

        let shown = AtomicBool::new(false);
        assert!(first_failure(&shown));
        assert!(!first_failure(&shown));

        let blocked = dir.file("plain");
        fs::write(&blocked, b"x").unwrap();
        assert!(save_config_at(&blocked.join("config.json"), &Config::default(), &mut LastKnown::nothing()).is_err());
    }

    #[test]
    fn a_macro_never_synced_before_an_upgrade_reaches_both_files() {
        let dir = Scratch::new("sync-upgrade");
        let path = dir.file("config.json");
        let sync = dir.file("shared.json");
        write_config(&sync, &config_with(&["vn"], &sync));
        std::thread::sleep(Duration::from_millis(30));
        write_config(&path, &config_with(&["vn", "dc"], &sync));

        let mut known = LastKnown::nothing();
        let (mut config, _) = load(&path, &mut known);
        assert_eq!(config.macros.len(), 2);
        config.vietnamese_enabled = !config.vietnamese_enabled;
        save_config_at(&path, &config, &mut known).unwrap().unwrap().run();
        assert_eq!(shortcuts_in(&sync), ["vn", "dc"]);
        assert_eq!(load(&path, &mut LastKnown::nothing()).0, config);
        assert_eq!(shortcuts_in(&path), ["vn", "dc"]);
        assert_eq!(shortcuts_in(&sync), ["vn", "dc"]);
    }

    #[test]
    fn edits_made_to_the_file_while_the_app_runs_are_kept() {
        let dir = Scratch::new("external-edit");
        let path = dir.file("config.json");
        write_config(&path, &config_with(&["vn", "old"], Path::new("")));
        let mut known = LastKnown::nothing();
        let (mut config, _) = load(&path, &mut known);

        let mut edited = config_with(&["vn", "cli"], Path::new(""));
        edited.modern_tone = !config.modern_tone;
        write_config(&path, &edited);
        for _ in 0..2 {
            config.vietnamese_enabled = !config.vietnamese_enabled;
            save_config_at(&path, &config, &mut known).unwrap();
            let stored = load(&path, &mut LastKnown::nothing()).0;
            assert_eq!(stored.macros, edited.macros);
            assert_eq!(stored.modern_tone, edited.modern_tone);
            assert_eq!(stored.vietnamese_enabled, config.vietnamese_enabled);
        }

        let sync = dir.file("shared.json");
        config.sync_config_path = sync.to_string_lossy().into_owned();
        config.beep_on_switch = !config.beep_on_switch;
        save_config_at(&path, &config, &mut known).unwrap();
        let stored = load(&path, &mut LastKnown::nothing()).0;
        assert_eq!(stored.macros, edited.macros);
        assert_eq!(stored.beep_on_switch, config.beep_on_switch);
        assert_eq!(stored.sync_config_path, config.sync_config_path);

        config.sync_config_path.clear();
        save_config_at(&path, &config, &mut known).unwrap();
        assert_eq!(load(&path, &mut LastKnown::nothing()).0.sync_config_path, "");
    }

    struct RunningApp {
        path: PathBuf,
        known: Mutex<LastKnown>,
        memory: Mutex<Config>,
    }

    impl RunningApp {
        fn start(path: PathBuf) -> Self {
            let mut known = LastKnown::nothing();
            let (config, _) = load(&path, &mut known);
            Self { path, known: Mutex::new(known), memory: Mutex::new(config) }
        }

        fn config(&self) -> Config {
            locked(&self.memory).clone()
        }

        fn swap(&self, before: &Config, after: &Config) -> bool {
            let mut memory = locked(&self.memory);
            let unchanged = *memory == *before;
            if unchanged {
                *memory = after.clone();
            }
            unchanged
        }

        fn reload(&self) -> io::Result<Option<Reloaded>> {
            reload_config_at(&self.path, &self.known, || self.config(), |a, b| self.swap(a, b))
        }

        fn save(&self) {
            save_current_config_at(&self.path, &self.known, || self.config()).unwrap();
        }

        fn stored(&self) -> Config {
            load(&self.path, &mut LastKnown::nothing()).0
        }
    }

    #[test]
    fn a_change_from_another_program_reaches_the_running_app() {
        let dir = Scratch::new("reload");
        let path = dir.file("config.json");
        write_config(&path, &config_with(&["vn", "old"], Path::new("")));
        let app = RunningApp::start(path.clone());
        assert!(app.reload().unwrap().is_none());

        let mut edited = config_with(&["vn", "cli"], Path::new(""));
        edited.modern_tone = !edited.modern_tone;
        edited.sync_config_path = dir.file("shared.json").to_string_lossy().into_owned();
        write_config(&path, &edited);
        let reloaded = app.reload().unwrap().unwrap();
        assert!(!reloaded.has_unsaved_changes);
        assert_eq!(app.config(), edited);
        assert!(app.reload().unwrap().is_none());

        locked(&app.memory).beep_on_switch ^= true;
        app.save();
        assert_eq!(app.stored(), app.config());
        assert_eq!(app.stored().macros, edited.macros);
        assert!(app.reload().unwrap().is_none());
    }

    #[test]
    fn reloading_keeps_changes_that_are_not_saved_yet() {
        let dir = Scratch::new("reload-unsaved");
        let path = dir.file("config.json");
        write_config(&path, &config_with(&["vn"], Path::new("")));
        let app = RunningApp::start(path.clone());
        let beep = !app.config().beep_on_switch;
        locked(&app.memory).beep_on_switch = beep;
        locked(&app.memory).macros.extend(config_with(&["mine"], Path::new("")).macros);

        let mut edited = config_with(&["vn", "cli"], Path::new(""));
        edited.modern_tone = !edited.modern_tone;
        write_config(&path, &edited);
        assert!(app.reload().unwrap().unwrap().has_unsaved_changes);
        let merged = app.config();
        assert_eq!((merged.beep_on_switch, merged.modern_tone), (beep, edited.modern_tone));
        for shortcut in ["vn", "cli", "mine"] {
            assert!(merged.macros.iter().any(|entry| entry.shortcut == shortcut), "{shortcut}");
        }
        app.save();
        assert_eq!(app.stored(), merged);
        assert!(app.reload().unwrap().is_none());
    }

    #[test]
    fn a_change_made_while_the_file_is_merged_is_not_lost() {
        let dir = Scratch::new("reload-race");
        let path = dir.file("config.json");
        write_config(&path, &config_with(&["vn"], Path::new("")));
        let app = RunningApp::start(path.clone());
        let beep = !app.config().beep_on_switch;
        write_config(&path, &config_with(&["vn", "cli"], Path::new("")));
        let interrupted = AtomicBool::new(false);
        let swap = |before: &Config, after: &Config| {
            if first_failure(&interrupted) {
                locked(&app.memory).beep_on_switch = beep;
            }
            app.swap(before, after)
        };
        let reloaded = reload_config_at(&path, &app.known, || app.config(), swap).unwrap().unwrap();
        assert!(reloaded.has_unsaved_changes);
        assert_eq!(app.config().beep_on_switch, beep);
        assert_eq!(app.config().macros.len(), 2);
    }

    #[test]
    fn a_save_waiting_during_a_reload_writes_the_reloaded_settings() {
        let dir = Scratch::new("reload-save");
        let path = dir.file("config.json");
        write_config(&path, &config_with(&["vn"], Path::new("")));
        let app = RunningApp::start(path.clone());
        let known = locked(&app.known);
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| app.save());
            std::thread::sleep(Duration::from_millis(50));
            assert!(!waiting.is_finished());
            locked(&app.memory).beep_on_switch ^= true;
            drop(known);
            waiting.join().unwrap();
        });
        assert_eq!(app.stored(), app.config());
    }

    #[test]
    fn a_missing_or_half_written_file_leaves_the_running_app_alone() {
        let dir = Scratch::new("reload-broken");
        let path = dir.file("config.json");
        write_config(&path, &config_with(&["vn"], Path::new("")));
        let app = RunningApp::start(path.clone());
        let before = app.config();
        for raw in ["", "{\"macros\": [", r#"{"send_delay_ms": "x"}"#] {
            fs::write(&path, raw).unwrap();
            assert!(app.reload().unwrap().is_none(), "{raw}");
        }
        fs::remove_file(&path).unwrap();
        assert!(app.reload().unwrap().is_none());
        assert_eq!(app.config(), before);
        assert_eq!(fs::read_dir(&dir.0).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "bak")).count(), 0);
    }

    #[test]
    fn settings_that_were_unreadable_at_start_arrive_later() {
        let dir = Scratch::new("reload-late");
        let path = dir.file("config.json");
        let stored = config_with(&["vn"], &dir.file("shared.json"));
        write_config(&path, &stored);
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let app = RunningApp::start(path);
        assert!(locked(&app.known).detached);
        assert!(app.reload().is_err());
        drop(lock);
        assert!(app.reload().unwrap().is_some());
        assert_eq!(app.config(), stored);
        assert!(!locked(&app.known).detached);
    }

    #[test]
    fn the_folder_watcher_sees_a_replaced_file() {
        let dir = Scratch::new("watch");
        let path = dir.file("config.json");
        write_config(&path, &Config::default());
        let folder = dir.0.clone();
        let watched = path.clone();
        let (seen, wait_seen) = std::sync::mpsc::channel();
        let watcher = std::thread::spawn(move || {
            watch_folder(&folder, || {
                let bytes = fs::read(&watched).unwrap_or_default();
                let more = bytes != b"done";
                seen.send(bytes).unwrap();
                more
            })
        });
        let first = wait_seen.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(first, fs::read(&path).unwrap());
        write_file_atomically(&path, b"done").unwrap();
        while wait_seen.recv_timeout(Duration::from_secs(10)).unwrap() != b"done" {}
        watcher.join().unwrap().unwrap();
        assert!(watch_folder(&dir.file("missing"), || true).is_err());
    }

    #[test]
    fn a_save_waits_for_another_program_that_is_writing() {
        let dir = Scratch::new("save-lock");
        let path = dir.file("config.json");
        write_config(&path, &config_with(&["vn"], Path::new("")));
        let mut known = LastKnown::nothing();
        let (mut config, _) = load(&path, &mut known);
        config.beep_on_switch = !config.beep_on_switch;
        let prepared = dir.file("prepared.json");
        write_config(&prepared, &config_with(&["vn", "cli"], Path::new("")));
        let writer = ConfigLock::acquire(&path);
        assert!(writer.is_held());
        std::thread::scope(|scope| {
            let saving = scope.spawn(|| save_config_at(&path, &config, &mut known).map(drop));
            std::thread::sleep(ConfigLock::WAIT / 4);
            fs::rename(&prepared, &path).unwrap();
            drop(writer);
            saving.join().unwrap().unwrap();
        });
        assert_eq!(shortcuts_in(&path), ["vn", "cli"]);
        assert_eq!(load(&path, &mut LastKnown::nothing()).0.beep_on_switch, config.beep_on_switch);
    }

    #[test]
    fn an_untouched_file_is_rewritten_exactly_and_a_broken_edit_is_set_aside() {
        let dir = Scratch::new("own-file");
        let path = dir.file("config.json");
        fs::write(&path, r#"{"macros":[{"shortcut":"vn","expansion":"x"}],"future_option":7}"#).unwrap();
        let mut known = LastKnown::nothing();
        let (mut config, _) = load(&path, &mut known);
        for _ in 0..2 {
            config.macros.clear();
            config.vietnamese_enabled = !config.vietnamese_enabled;
            save_config_at(&path, &config, &mut known).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), config.to_json_pretty().unwrap());
        }
        fs::write(&path, "half a file").unwrap();
        save_config_at(&path, &config, &mut known).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), config.to_json_pretty().unwrap());
        let copies = fs::read_dir(&dir.0)
            .unwrap()
            .flatten()
            .filter(|file| fs::read(file.path()).is_ok_and(|bytes| bytes == b"half a file"))
            .count();
        assert_eq!(copies, 1);
    }

    #[test]
    fn only_the_newest_waiting_save_is_written() {
        static WRITTEN: Mutex<Vec<(u32, bool)>> = Mutex::new(Vec::new());
        static CALLER: Mutex<Option<std::thread::ThreadId>> = Mutex::new(None);
        fn record(value: u32) {
            let elsewhere = *locked(&CALLER) != Some(std::thread::current().id());
            locked(&WRITTEN).push((value, elsewhere));
        }
        static QUEUE: JobQueue<u32> = JobQueue::new("mskey-test-queue", record, |_, _| {});
        *locked(&CALLER) = Some(std::thread::current().id());
        locked(&QUEUE.state).running = true;
        for value in 1..=3 {
            QUEUE.push(value);
        }
        assert!(locked(&WRITTEN).is_empty());
        QUEUE.drain();
        assert_eq!(*locked(&WRITTEN), [(3, false)]);
        QUEUE.push(4);
        assert!(QUEUE.wait_idle(Duration::from_secs(20)));
        assert_eq!(*locked(&WRITTEN), [(3, false), (4, true)]);
    }

    #[test]
    fn a_macro_added_while_the_sync_drive_was_away_reaches_both_files() {
        let dir = Scratch::new("sync-away");
        let path = dir.file("config.json");
        let drive = dir.file("drive");
        let away = dir.file("drive-away");
        fs::create_dir(&drive).unwrap();
        let sync = drive.join("shared.json");
        save(&path, &config_with(&["vn"], &sync));
        assert_eq!(shortcuts_in(&sync), ["vn"]);

        fs::rename(&drive, &away).unwrap();
        fs::write(&drive, b"offline").unwrap();
        let mut config = config_with(&["vn", "dc"], &sync);
        save(&path, &config);
        fs::remove_file(&drive).unwrap();
        fs::rename(&away, &drive).unwrap();
        assert_eq!(shortcuts_in(&sync), ["vn"]);

        config.vietnamese_enabled = !config.vietnamese_enabled;
        save(&path, &config);
        assert_eq!(shortcuts_in(&sync), ["vn", "dc"]);
        assert_eq!(load(&path, &mut LastKnown::nothing()).0.macros.len(), 2);
        assert_eq!(shortcuts_in(&path), ["vn", "dc"]);
    }

    #[test]
    fn choosing_a_sync_file_keeps_this_machines_own_settings() {
        let dir = Scratch::new("adopt-machine-settings");
        let shared_path = dir.0.join("shared.json");
        let shared = Config::default();
        fs::write(&shared_path, shared.to_json_pretty().unwrap()).unwrap();
        let machine = Config {
            vietnamese_enabled: !shared.vietnamese_enabled,
            run_as_admin: !shared.run_as_admin,
            auto_start: !shared.auto_start,
            ..Config::default()
        };
        let kept = adopt_sync_file(&machine, &shared_path.to_string_lossy()).unwrap();
        assert_eq!(kept.vietnamese_enabled, machine.vietnamese_enabled);
        assert_eq!(kept.run_as_admin, machine.run_as_admin);
        assert_eq!(kept.auto_start, machine.auto_start);
    }

    #[test]
    fn a_newer_sync_file_does_not_delete_macros_added_offline() {
        let dir = Scratch::new("sync-newer");
        let path = dir.file("config.json");
        let sync = dir.file("shared.json");
        save(&path, &config_with(&["vn"], &sync));
        save_config_at(&path, &config_with(&["vn", "dc"], &sync), &mut LastKnown::nothing()).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        write_config(&sync, &config_with(&["vn", "other-pc"], &sync));

        let (merged, _) = load(&path, &mut LastKnown::nothing());
        let mut names: Vec<_> = merged.macros.iter().map(|entry| entry.shortcut.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["dc", "other-pc", "vn"]);
        assert_eq!(shortcuts_in(&path).len(), 3);
    }

    #[test]
    fn sync_pushes_run_off_thread_and_keep_the_oldest_unsent_base() {
        static QUEUE: SyncQueue = new_sync_queue();
        let dir = Scratch::new("sync-queue");
        let path = dir.file("config.json");
        let sync = dir.file("shared.json");
        write_config(&path, &config_with(&[], &sync));
        write_config(&sync, &config_with(&["other-pc"], &sync));
        locked(&QUEUE.state).running = true;
        for shortcuts in [&["dc"][..], &["dc", "vn"][..]] {
            let config = config_with(shortcuts, &sync);
            let push = save_config_at(&path, &config, &mut LastKnown::nothing()).unwrap().unwrap();
            QUEUE.push(push);
        }
        assert!(!QUEUE.wait_idle(Duration::from_millis(5)));
        assert_eq!(shortcuts_in(&sync), ["other-pc"]);
        QUEUE.drain();
        assert!(QUEUE.wait_idle(Duration::ZERO));
        assert_eq!(shortcuts_in(&sync), ["other-pc", "dc", "vn"]);

        let config = config_with(&["dc"], &sync);
        QUEUE.push(save_config_at(&path, &config, &mut LastKnown::nothing()).unwrap().unwrap());
        assert!(QUEUE.wait_idle(Duration::from_secs(20)));
        assert_eq!(shortcuts_in(&sync), ["other-pc", "dc"]);
    }

    #[test]
    fn autostart_falls_back_to_the_run_value_when_the_task_cannot_be_created() {
        let save = TaskPolicy::CreateOrRefresh;
        let missing = || false;
        let present = || true;
        assert_eq!(choose_startup_entry(true, true, true, save, missing, || false), StartupEntry::RunValue);
        assert_eq!(choose_startup_entry(true, true, true, save, present, || false), StartupEntry::ElevatedTask);
        assert_eq!(choose_startup_entry(true, true, true, save, missing, || true), StartupEntry::ElevatedTask);
        let never = || -> bool { unreachable!() };
        assert_eq!(choose_startup_entry(true, true, false, save, missing, never), StartupEntry::RunValue);
        assert_eq!(choose_startup_entry(true, true, false, save, present, never), StartupEntry::ElevatedTask);
        assert_eq!(choose_startup_entry(true, false, true, save, present, never), StartupEntry::RunValue);
        assert_eq!(choose_startup_entry(false, true, true, save, present, never), StartupEntry::Nothing);
    }

    #[test]
    fn launching_refreshes_the_elevated_task_but_never_creates_it() {
        let launch = TaskPolicy::RefreshOnly;
        let never = || -> bool { unreachable!() };
        assert_eq!(choose_startup_entry(true, true, true, launch, || false, never), StartupEntry::RunValue);
        let mut refreshed = false;
        let refresh = || {
            refreshed = true;
            true
        };
        assert_eq!(choose_startup_entry(true, true, true, launch, || true, refresh), StartupEntry::ElevatedTask);
        assert!(refreshed);
        assert_eq!(choose_startup_entry(true, true, false, launch, || true, never), StartupEntry::ElevatedTask);
        assert_eq!(choose_startup_entry(true, true, false, launch, || false, never), StartupEntry::RunValue);
    }

    #[test]
    fn launching_another_copy_never_moves_a_working_startup_entry() {
        let installed = Path::new(r"C:\Programs\MS Key\MSKey.exe");
        let portable = Path::new(r"D:\Tải về\MSKey.exe");
        let entry = || StartupTarget::Exe(installed.to_path_buf());
        let keeps = |entries: [StartupTarget; 2], current: &Path, exists: bool| {
            launch_keeps_startup_entries(&entries, current, |_| exists)
        };
        assert!(keeps([entry(), StartupTarget::Missing], portable, true));
        assert!(keeps([StartupTarget::Missing, entry()], portable, true));
        assert!(!keeps([entry(), StartupTarget::Missing], portable, false));
        assert!(!keeps([entry(), entry()], Path::new(r"c:\programs\ms key\mskey.exe"), true));
        assert!(!keeps([StartupTarget::Missing, StartupTarget::Missing], portable, true));
        assert!(keeps([StartupTarget::Missing, StartupTarget::Disabled], installed, true));
        assert!(keeps([entry(), StartupTarget::Unreadable], installed, true));
    }

    #[test]
    fn startup_entries_are_read_back_as_they_were_written() {
        let exe = Path::new(r"C:\Người dùng\A&B 'x'\MSKey.exe");
        let stored = |xml: &str| -> Vec<u8> {
            std::iter::once(0xFEFF).chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect()
        };
        let xml = autostart_task_xml(exe, "S-1-5-21-1");
        assert_eq!(task_target(Ok(stored(&xml))), StartupTarget::Exe(exe.to_path_buf()));
        let disabled = xml.replace("<Priority>", "<Enabled>false</Enabled><Priority>");
        assert_eq!(task_target(Ok(stored(&disabled))), StartupTarget::Disabled);
        assert_eq!(task_target(Ok(Vec::new())), StartupTarget::Unreadable);
        assert_eq!(task_target(Err(io::ErrorKind::NotFound.into())), StartupTarget::Missing);
        assert_eq!(task_target(Err(io::ErrorKind::PermissionDenied.into())), StartupTarget::Unreadable);

        for command in [r#""C:\A b\MSKey.exe" --tray"#, r"C:\A b\MSKey.exe --tray", r"C:\A b\MSKey.exe"] {
            assert_eq!(command_exe(command), Path::new(r"C:\A b\MSKey.exe"), "{command}");
        }
    }

    #[test]
    fn a_pinned_file_can_be_read_but_not_swapped() {
        let dir = Scratch::new("pinned");
        let path = dir.file("task.xml");
        let pinned = write_pinned_file(&path, b"task").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"task");
        assert!(fs::write(&path, b"swapped").is_err());
        assert!(fs::remove_file(&path).is_err());
        assert!(fs::rename(&path, dir.file("moved.xml")).is_err());
        drop(pinned);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn autostart_task_xml_never_expires_and_runs_at_normal_priority() {
        let xml = autostart_task_xml(
            Path::new(r"C:\Users\A&B\AppData\Local\Programs\MS Key\MSKey.exe"),
            "S-1-5-21-1-2-3-1001",
        );
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<Priority>4</Priority>"));
        assert!(xml.contains("<Delay>PT5S</Delay>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<LogonType>InteractiveToken</LogonType>"));
        assert_eq!(xml.matches("<UserId>S-1-5-21-1-2-3-1001</UserId>").count(), 2);
        assert!(xml.contains(
            r"<Command>C:\Users\A&amp;B\AppData\Local\Programs\MS Key\MSKey.exe</Command>"
        ));
        assert!(xml.contains(
            r"<WorkingDirectory>C:\Users\A&amp;B\AppData\Local\Programs\MS Key</WorkingDirectory>"
        ));
    }

    #[test]
    fn current_user_sid_is_a_user_sid() {
        let sid = current_user_sid().expect("token user sid");
        assert!(sid.starts_with("S-1-5-"), "{sid}");
    }

    #[test]
    fn desktop_scoped_mutex_names_differ_across_desktops() {
        let interactive = single_instance_mutex_name_for("WinSta0\\Default");
        let same_case_insensitive = single_instance_mutex_name_for("winsta0\\default");
        let isolated = single_instance_mutex_name_for("WinSta0\\exebox-test");
        assert_eq!(interactive, same_case_insensitive);
        assert_ne!(interactive, isolated);
        assert!(interactive.starts_with("Local\\MSKey_SingleInstance_"));
        assert!(!current_desktop_tag().is_empty());

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let test_name = format!(
            "Local\\MSKey_SingleInstance_Test_{}_{nanos}",
            std::process::id()
        );
        let first = acquire_named_instance(&test_name, false).expect("first instance lock");
        assert!(acquire_named_instance(&test_name, false).is_none());
        assert!(acquire_named_instance(&test_name, true).is_none());
        drop(first);
        assert!(acquire_named_instance(&test_name, false).is_some());
    }
}