use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr;

use mskey_core::trace;
use windows_sys::Win32::Foundation::{HWND, SYSTEMTIME};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_YESNO, MessageBoxW, SW_SHOWNORMAL,
};

use crate::platform::{config_file_path, to_wide};

const PLATFORM: &str = "windows";
const TIME_ZONE_DAYLIGHT: u32 = 2;
const DIALOG_TITLE: &str = "Ghi vết gõ";
const ENABLE_PROMPT: &str = "Khi bật, MS Key nhớ vài trăm thao tác phím gần nhất trong bộ nhớ, gồm cả chữ bạn gõ (trừ ô mật khẩu mà MS Key nhận ra).\n\nKhông có gì được ghi ra đĩa hay gửi đi đâu cho tới khi bạn chọn “Lưu vết gõ vừa rồi”. Tắt ghi vết sẽ xoá phần đang nhớ.\n\nBật ghi vết gõ?";

pub struct LocalStamp {
    pub saved_at: String,
    pub file_stamp: String,
}

pub fn data_dir() -> PathBuf {
    config_file_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn marker_exists(dir: &Path) -> bool {
    dir.join(trace::MARKER_FILE).is_file()
}

fn switch(on: bool) {
    let was_on = trace::enabled();
    trace::set_enabled(on);
    if on && !was_on {
        mskey_core::trace_event!("on", "version={} platform={PLATFORM}", env!("CARGO_PKG_VERSION"));
    }
}

pub fn apply_enabled(dir: &Path, on: bool) -> io::Result<()> {
    let marker = dir.join(trace::MARKER_FILE);
    if on {
        fs::create_dir_all(dir)?;
        fs::write(&marker, b"")?;
        switch(true);
        return Ok(());
    }
    switch(false);
    match fs::remove_file(&marker) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

pub fn load_at_startup() {
    switch(marker_exists(&data_dir()));
}

pub fn format_stamp(now: &SYSTEMTIME, offset_minutes: i32) -> LocalStamp {
    let sign = if offset_minutes < 0 { '-' } else { '+' };
    let offset = offset_minutes.unsigned_abs();
    LocalStamp {
        saved_at: format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {sign}{:02}:{:02}",
            now.wYear,
            now.wMonth,
            now.wDay,
            now.wHour,
            now.wMinute,
            now.wSecond,
            offset / 60,
            offset % 60
        ),
        file_stamp: format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
        ),
    }
}

fn local_stamp() -> LocalStamp {
    let mut now: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut now) };
    let mut zone: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    let zone_id = unsafe { GetTimeZoneInformation(&mut zone) };
    let seasonal = if zone_id == TIME_ZONE_DAYLIGHT { zone.DaylightBias } else { zone.StandardBias };
    format_stamp(&now, -(zone.Bias + seasonal))
}

pub fn save_to(dir: &Path, stamp: &LocalStamp) -> Result<PathBuf, String> {
    let text = trace::render(env!("CARGO_PKG_VERSION"), PLATFORM, &stamp.saved_at)
        .ok_or_else(|| "chưa bật ghi vết gõ".to_string())?;
    let folder = dir.join(trace::TRACE_DIR);
    fs::create_dir_all(&folder).map_err(|err| err.to_string())?;
    let path = folder.join(trace::file_name(&stamp.file_stamp));
    fs::write(&path, text).map_err(|err| err.to_string())?;
    Ok(path)
}

fn message(owner: HWND, body: &str, flags: u32) -> i32 {
    let title = to_wide(DIALOG_TITLE);
    let body = to_wide(body);
    unsafe { MessageBoxW(owner, body.as_ptr(), title.as_ptr(), flags) }
}

#[cfg(not(test))]
pub fn warn(owner: HWND, body: &str) {
    let title = to_wide("MS Key");
    let body = to_wide(body);
    unsafe { MessageBoxW(owner, body.as_ptr(), title.as_ptr(), MB_OK | MB_ICONWARNING) };
}

#[cfg(test)]
thread_local! {
    static WARNINGS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub fn warn(_owner: HWND, body: &str) {
    WARNINGS.with(|shown| shown.borrow_mut().push(body.to_string()));
}

#[cfg(test)]
pub fn take_warnings() -> Vec<String> {
    WARNINGS.with(|shown| std::mem::take(&mut *shown.borrow_mut()))
}

fn reveal(path: &Path) {
    let verb = to_wide("open");
    let explorer = to_wide("explorer.exe");
    let args = to_wide(&format!("/select,\"{}\"", path.display()));
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            explorer.as_ptr(),
            args.as_ptr(),
            ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn toggle_from_menu(owner: HWND) {
    let dir = data_dir();
    if trace::enabled() {
        if let Err(err) = apply_enabled(&dir, false) {
            message(
                owner,
                &format!("Đã tắt ghi vết gõ, nhưng không xoá được tệp đánh dấu nên lần mở sau sẽ bật lại: {err}"),
                MB_OK | MB_ICONWARNING,
            );
        }
        return;
    }
    if message(owner, ENABLE_PROMPT, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    if let Err(err) = apply_enabled(&dir, true) {
        message(owner, &format!("Không bật được ghi vết gõ: {err}"), MB_OK | MB_ICONWARNING);
    }
}

pub fn save_from_menu(owner: HWND) {
    match save_to(&data_dir(), &local_stamp()) {
        Ok(path) => reveal(&path),
        Err(reason) => {
            message(owner, &format!("Không lưu được vết gõ: {reason}"), MB_OK | MB_ICONWARNING);
        }
    }
}

#[cfg(test)]
pub(crate) fn test_guard() -> std::sync::MutexGuard<'static, ()> {
    static GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GUARD.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mskey-trace-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn stamp() -> LocalStamp {
        let now = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDayOfWeek: 3,
            wDay: 9,
            wHour: 8,
            wMinute: 5,
            wSecond: 7,
            wMilliseconds: 0,
        };
        format_stamp(&now, 420)
    }

    #[test]
    fn stamp_formats_local_time_with_offset() {
        let stamp = stamp();
        assert_eq!(stamp.saved_at, "2026-12-09 08:05:07 +07:00");
        assert_eq!(stamp.file_stamp, "20261209-080507");
        let west = format_stamp(&unsafe { std::mem::zeroed() }, -210);
        assert!(west.saved_at.ends_with(" -03:30"), "{}", west.saved_at);
    }

    #[test]
    fn marker_follows_the_switch_and_saving_needs_tracing_on() {
        let _guard = test_guard();
        let dir = scratch("marker");
        assert!(!marker_exists(&dir));
        assert_eq!(save_to(&dir, &stamp()).unwrap_err(), "chưa bật ghi vết gõ");
        assert!(!dir.join(trace::TRACE_DIR).exists());

        apply_enabled(&dir, true).unwrap();
        assert!(marker_exists(&dir));
        assert!(trace::enabled());
        mskey_core::trace_event!("key", "vk=4B sc=25 dn -> pass");
        let path = save_to(&dir, &stamp()).unwrap();
        assert_eq!(path, dir.join("traces").join("mskey-trace-20261209-080507.txt"));
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("MS Key typing trace\n"), "{text}");
        assert!(text.contains(&format!("app: MS Key {} (windows)", env!("CARGO_PKG_VERSION"))));
        assert!(text.contains("saved: 2026-12-09 08:05:07 +07:00"));
        assert!(text.contains(" on    version="));
        assert!(text.contains(" key   vk=4B sc=25 dn -> pass"));

        apply_enabled(&dir, false).unwrap();
        assert!(!marker_exists(&dir));
        assert!(!trace::enabled());
        assert!(save_to(&dir, &stamp()).is_err());
        apply_enabled(&dir, false).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
