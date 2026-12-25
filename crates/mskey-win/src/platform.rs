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
use std::time::Duration;

use mskey_core::Config;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, GetLastError, HANDLE, HWND, LocalFree,
};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegSetValueExW,
};
use windows_sys::Win32::System::StationsAndDesktops::{
    GetProcessWindowStation, GetThreadDesktop, GetUserObjectInformationW, UOI_NAME,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetClassNameW, GetForegroundWindow,
    GetWindowThreadProcessId, PostMessageW, SW_SHOWNORMAL,
};

use crate::state::WM_APP_OPEN_MAIN;

const ERROR_ALREADY_EXISTS: u32 = 183;
const RELAUNCH_WAIT_ATTEMPTS: u32 = 160;
const CONFIG_READ_ATTEMPTS: u32 = 10;
const CONFIG_READ_PAUSE: Duration = Duration::from_millis(100);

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

fn read_stored_config(path: &Path, attempts: u32, pause: Duration) -> io::Result<Option<Config>> {
    let mut attempt = 1;
    let bytes = loop {
        match fs::read(path) {
            Ok(bytes) => break bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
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
    Ok(loaded.map(|(config, _)| config))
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
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.to_string()),
        }
    }
    next.sync_config_path = path.to_string();
    Ok(next)
}

static DETACHED_BASE: Mutex<Option<String>> = Mutex::new(None);
static SAVE_FAILURE_SHOWN: AtomicBool = AtomicBool::new(false);
static SYNC_QUEUE: SyncQueue = SyncQueue::new();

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
    match load_config_at(&path, &mut locked(&DETACHED_BASE), CONFIG_READ_ATTEMPTS, CONFIG_READ_PAUSE) {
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
    detached: &mut Option<String>,
    attempts: u32,
    pause: Duration,
) -> (Config, Option<io::Error>) {
    let local = match read_stored_config(path, attempts, pause) {
        Ok(stored) => stored.unwrap_or_default(),
        Err(err) => {
            let fallback = Config::default();
            *detached = Some(fallback.to_json_pretty().unwrap_or_default());
            return (fallback, Some(err));
        }
    };
    *detached = None;
    let sync_path = PathBuf::from(local.sync_config_path.trim());
    if sync_path.as_os_str().is_empty() {
        return (local, None);
    }
    match local.pull_from_sync_file(path, &sync_path) {
        Ok(Some(merged)) => (merged, None),
        Ok(None) => (local, None),
        Err(err) => {
            crate::crash::log_error(&format!("cannot read {}: {err}", sync_path.display()));
            (local, None)
        }
    }
}

pub fn save_config(cfg: &Config) {
    let path = config_file_path();
    match save_config_at(&path, cfg, &mut locked(&DETACHED_BASE)) {
        Ok(push) => {
            SAVE_FAILURE_SHOWN.store(false, Ordering::Release);
            if let Some(push) = push {
                SYNC_QUEUE.push(push);
            }
        }
        Err(err) => {
            crate::crash::log_error(&format!("cannot write {}: {err}", path.display()));
            if !SAVE_FAILURE_SHOWN.swap(true, Ordering::AcqRel) {
                warn_in_background(format!(
                    "Không lưu được cấu hình. Thay đổi vừa rồi sẽ mất khi MS Key đóng.\n\n{}\n{err}",
                    path.display()
                ));
            }
        }
    }
}

fn save_config_at(
    path: &Path,
    cfg: &Config,
    detached: &mut Option<String>,
) -> io::Result<Option<SyncPush>> {
    let json = cfg.to_json_pretty()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if let Some(base) = detached.as_deref() {
        let body = match fs::read(path) {
            Ok(stored) => merge_into_unseen_config(cfg, base, &String::from_utf8_lossy(&stored))
                .unwrap_or_else(|| {
                    set_aside(path, &stored);
                    json.clone()
                }),
            Err(err) if err.kind() == io::ErrorKind::NotFound => json.clone(),
            Err(err) => return Err(err),
        };
        write_file_atomically(path, body.as_bytes())?;
        *detached = Some(json);
        return Ok(None);
    }
    let previous_local = fs::read_to_string(path).ok();
    write_file_atomically(path, json.as_bytes())?;

    let sync_path = PathBuf::from(cfg.sync_config_path.trim());
    if sync_path.as_os_str().is_empty() || sync_path == path {
        return Ok(None);
    }
    Ok(Some(SyncPush { config: cfg.clone(), local_path: path.to_path_buf(), previous_local, sync_path }))
}

fn merge_into_unseen_config(cfg: &Config, base: &str, stored: &str) -> Option<String> {
    let (before, _) = Config::load_json(stored)?;
    let mut merged = cfg.sync_file_update(Some(base), Some(stored))?;
    if cfg.sync_config_path.trim().is_empty() && !before.sync_config_path.trim().is_empty() {
        let mut value: serde_json::Value = serde_json::from_str(&merged).ok()?;
        value["sync_config_path"] = before.sync_config_path.into();
        merged = serde_json::to_string_pretty(&value).ok()?;
    }
    Some(merged)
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

struct SyncQueue {
    state: Mutex<SyncQueueState>,
    idle: Condvar,
}

struct SyncQueueState {
    waiting: Option<SyncPush>,
    running: bool,
}

impl SyncQueue {
    const fn new() -> Self {
        Self {
            state: Mutex::new(SyncQueueState { waiting: None, running: false }),
            idle: Condvar::new(),
        }
    }

    fn push(&'static self, mut next: SyncPush) {
        let mut state = locked(&self.state);
        if let Some(replaced) = state.waiting.take()
            && replaced.sync_path == next.sync_path
        {
            next.previous_local = replaced.previous_local;
        }
        state.waiting = Some(next);
        if state.running {
            return;
        }
        let worker = std::thread::Builder::new()
            .name("mskey-config-sync".into())
            .spawn(|| self.drain());
        match worker {
            Ok(_) => state.running = true,
            Err(err) => crate::crash::log_error(&format!("cannot start the sync worker: {err}")),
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
            next.run();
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

pub fn finish_config_sync(timeout: Duration) {
    if !SYNC_QUEUE.wait_idle(timeout) {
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
    let config_unreadable = locked(&DETACHED_BASE).is_some();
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
    let run_key = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let value_name = to_wide("MSKey");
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

    fn load(path: &Path, detached: &mut Option<String>) -> (Config, Option<io::Error>) {
        load_config_at(path, detached, 2, Duration::from_millis(1))
    }

    fn save(path: &Path, config: &Config) {
        if let Some(push) = save_config_at(path, config, &mut None).unwrap() {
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

        let mut detached = None;
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let (mut config, err) = load(&path, &mut detached);
        assert!(err.is_some());
        assert!(config.macros.is_empty());
        config.vietnamese_enabled = !config.vietnamese_enabled;
        assert!(save_config_at(&path, &config, &mut detached).is_err());
        drop(lock);

        assert!(save_config_at(&path, &config, &mut detached).unwrap().is_none());
        let (restored, err) = load(&path, &mut None);
        assert!(err.is_none());
        assert_eq!(restored.macros, stored.macros);
        assert_eq!(restored.modern_tone, stored.modern_tone);
        assert_eq!(restored.sync_config_path, stored.sync_config_path);
        assert_eq!(restored.vietnamese_enabled, config.vietnamese_enabled);

        config.vietnamese_enabled = !config.vietnamese_enabled;
        save_config_at(&path, &config, &mut detached).unwrap();
        assert_eq!(load(&path, &mut None).0.vietnamese_enabled, config.vietnamese_enabled);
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
        let (config, err) = load_config_at(&path, &mut None, 200, Duration::from_millis(10));
        release.join().unwrap();
        assert!(err.is_none());
        assert_eq!(config.macros.len(), 1);
    }

    #[test]
    fn a_missing_config_starts_from_defaults_and_can_be_saved() {
        let dir = Scratch::new("missing");
        let path = dir.file("MSKey").join("config.json");
        let mut detached = None;
        let (config, err) = load(&path, &mut detached);
        assert!(err.is_none() && detached.is_none());
        assert_eq!(config, Config::default());
        save_config_at(&path, &config, &mut detached).unwrap();
        assert!(path.is_file());
    }

    #[test]
    fn failed_saves_are_reported_and_keep_the_old_file() {
        let dir = Scratch::new("save-error");
        let path = dir.file("config.json");
        fs::create_dir(&path).unwrap();
        assert!(save_config_at(&path, &Config::default(), &mut None).is_err());
        assert!(!dir.file("config.json.tmp").exists());

        let blocked = dir.file("plain");
        fs::write(&blocked, b"x").unwrap();
        assert!(save_config_at(&blocked.join("config.json"), &Config::default(), &mut None).is_err());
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
        assert_eq!(load(&path, &mut None).0.macros.len(), 2);
        assert_eq!(shortcuts_in(&path), ["vn", "dc"]);
    }

    #[test]
    fn a_newer_sync_file_does_not_delete_macros_added_offline() {
        let dir = Scratch::new("sync-newer");
        let path = dir.file("config.json");
        let sync = dir.file("shared.json");
        save(&path, &config_with(&["vn"], &sync));
        save_config_at(&path, &config_with(&["vn", "dc"], &sync), &mut None).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        write_config(&sync, &config_with(&["vn", "other-pc"], &sync));

        let (merged, _) = load(&path, &mut None);
        let mut names: Vec<_> = merged.macros.iter().map(|entry| entry.shortcut.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["dc", "other-pc", "vn"]);
        assert_eq!(shortcuts_in(&path).len(), 3);
    }

    #[test]
    fn sync_pushes_run_off_thread_and_keep_the_oldest_unsent_base() {
        static QUEUE: SyncQueue = SyncQueue::new();
        let dir = Scratch::new("sync-queue");
        let path = dir.file("config.json");
        let sync = dir.file("shared.json");
        write_config(&path, &config_with(&[], &sync));
        write_config(&sync, &config_with(&["other-pc"], &sync));
        locked(&QUEUE.state).running = true;
        for shortcuts in [&["dc"][..], &["dc", "vn"][..]] {
            let config = config_with(shortcuts, &sync);
            let push = save_config_at(&path, &config, &mut None).unwrap().unwrap();
            QUEUE.push(push);
        }
        assert!(!QUEUE.wait_idle(Duration::from_millis(5)));
        assert_eq!(shortcuts_in(&sync), ["other-pc"]);
        QUEUE.drain();
        assert!(QUEUE.wait_idle(Duration::ZERO));
        assert_eq!(shortcuts_in(&sync), ["other-pc", "dc", "vn"]);

        let config = config_with(&["dc"], &sync);
        QUEUE.push(save_config_at(&path, &config, &mut None).unwrap().unwrap());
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