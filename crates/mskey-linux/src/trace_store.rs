use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mskey_core::trace;

use crate::config_store::{config_dir, local_utc_offset_secs};

pub const PLATFORM: &str = "linux";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SAVE_WAIT: Duration = Duration::from_secs(10);
const SAVE_POLL: Duration = Duration::from_millis(100);
const TRACE_PREFIX: &str = "mskey-trace-";
const TRACE_SUFFIX: &str = ".txt";

pub struct TraceStore {
    dir: PathBuf,
    marker: PathBuf,
    request: PathBuf,
    traces: PathBuf,
}

impl TraceStore {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            dir: config_dir.to_path_buf(),
            marker: config_dir.join(trace::MARKER_FILE),
            request: config_dir.join(trace::SAVE_REQUEST_FILE),
            traces: config_dir.join(trace::TRACE_DIR),
        }
    }

    pub fn marker_path(&self) -> &Path {
        &self.marker
    }

    pub fn request_path(&self) -> &Path {
        &self.request
    }

    pub fn traces_dir(&self) -> &Path {
        &self.traces
    }

    pub fn marker_exists(&self) -> bool {
        fs::metadata(&self.marker).is_ok()
    }

    pub fn request_exists(&self) -> bool {
        fs::metadata(&self.request).is_ok()
    }

    pub fn set_marker(&self, on: bool) -> io::Result<()> {
        if on {
            fs::create_dir_all(&self.dir)?;
            write_private_file(&self.marker, b"")
        } else {
            remove_if_present(&self.request)?;
            remove_if_present(&self.marker)
        }
    }

    pub fn request_save(&self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        write_private_file(&self.request, b"")
    }

    pub fn clear_request(&self) {
        let _ = fs::remove_file(&self.request);
    }

    pub fn trace_files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = fs::read_dir(&self.traces)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| is_trace_file(path))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        files
    }

    pub fn newest_trace(&self) -> Option<PathBuf> {
        self.trace_files().pop()
    }

    pub fn sync_enabled(&self, version: &str) -> bool {
        let wanted = self.marker_exists();
        if wanted != trace::enabled() {
            trace::set_enabled(wanted);
            if wanted {
                mskey_core::trace_event!("on", "ver={} plat={}", version, PLATFORM);
            }
        }
        wanted
    }

    pub fn save(&self, version: &str) -> io::Result<Option<PathBuf>> {
        let (saved_at, stamp) = local_clock();
        self.save_at(version, &saved_at, &stamp)
    }

    pub fn save_at(&self, version: &str, saved_at: &str, stamp: &str) -> io::Result<Option<PathBuf>> {
        let Some(text) = trace::render(version, PLATFORM, saved_at) else {
            return Ok(None);
        };
        create_private_dir(&self.traces)?;
        let path = self.traces.join(trace::file_name(stamp));
        write_private_file(&path, text.as_bytes())?;
        Ok(Some(path))
    }

    pub fn serve_save_request(&self, version: &str) -> Option<PathBuf> {
        if !trace::enabled() || !self.request_exists() {
            return None;
        }
        let saved = self.save(version).ok().flatten();
        self.clear_request();
        saved
    }
}

fn is_trace_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(TRACE_PREFIX) && name.ends_with(TRACE_SUFFIX))
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn write_private_file(path: &Path, body: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(body)
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

pub fn clock_strings(unix_secs: i64, offset_secs: i32) -> (String, String) {
    let local = unix_secs + i64::from(offset_secs);
    let (year, month, day) = civil_from_days(local.div_euclid(86_400));
    let second_of_day = local.rem_euclid(86_400);
    let (hour, minute, second) = (second_of_day / 3_600, second_of_day % 3_600 / 60, second_of_day % 60);
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let offset = offset_secs.unsigned_abs();
    let saved_at = format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} {sign}{:02}:{:02}",
        offset / 3_600,
        offset % 3_600 / 60
    );
    let stamp = format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}");
    (saved_at, stamp)
}

pub fn local_clock() -> (String, String) {
    let unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0);
    clock_strings(unix_secs, local_utc_offset_secs())
}

fn trace_identity(path: &Path) -> Option<(PathBuf, Option<SystemTime>, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((path.to_path_buf(), meta.modified().ok(), meta.len()))
}

pub fn run_trace_cli(
    action: Option<&str>,
    store: &TraceStore,
    out: &mut dyn Write,
    err: &mut dyn Write,
    wait: Duration,
) -> i32 {
    match action {
        Some("on") => match store.set_marker(true) {
            Ok(()) => {
                let _ = writeln!(
                    out,
                    "mskey-linux: typing trace turned on; it starts when the next text field gets focus"
                );
                0
            }
            Err(error) => {
                let _ = writeln!(err, "mskey-linux: cannot turn the typing trace on: {error}");
                1
            }
        },
        Some("off") => match store.set_marker(false) {
            Ok(()) => {
                let _ = writeln!(
                    out,
                    "mskey-linux: typing trace turned off; it stops when the next text field gets focus"
                );
                0
            }
            Err(error) => {
                let _ = writeln!(err, "mskey-linux: cannot turn the typing trace off: {error}");
                1
            }
        },
        Some("status") => {
            let state = if store.marker_exists() { "on" } else { "off" };
            let _ = writeln!(out, "mskey-linux: typing trace is {state}");
            if store.request_exists() {
                let _ = writeln!(out, "mskey-linux: a save request is waiting for the next key press");
            }
            let files = store.trace_files();
            if files.is_empty() {
                let _ = writeln!(out, "mskey-linux: no trace files in {}", store.traces_dir().display());
            } else {
                let _ = writeln!(out, "mskey-linux: trace files in {}:", store.traces_dir().display());
                for file in files {
                    let _ = writeln!(out, "{}", file.display());
                }
            }
            0
        }
        Some("save") => run_save(store, out, err, wait),
        _ => {
            let _ = writeln!(err, "usage: mskey-linux --trace on|off|status|save");
            2
        }
    }
}

fn run_save(store: &TraceStore, out: &mut dyn Write, err: &mut dyn Write, wait: Duration) -> i32 {
    if !store.marker_exists() {
        let _ = writeln!(
            err,
            "mskey-linux: typing trace is off; turn it on first with: mskey-linux --trace on"
        );
        return 1;
    }
    let before = store.newest_trace().and_then(|path| trace_identity(&path));
    if let Err(error) = store.request_save() {
        let _ = writeln!(err, "mskey-linux: cannot request a typing trace: {error}");
        return 1;
    }
    let deadline = Instant::now() + wait;
    while store.request_exists() {
        if Instant::now() >= deadline {
            let _ = writeln!(
                out,
                "mskey-linux: no key press seen yet; the typing trace will be written to {} at the next key press in an app using MS Key",
                store.traces_dir().display()
            );
            return 0;
        }
        thread::sleep(SAVE_POLL.min(wait));
    }
    let after = store.newest_trace().and_then(|path| trace_identity(&path));
    let written = after != before;
    match after {
        Some((path, ..)) if written => {
            let _ = writeln!(out, "mskey-linux: typing trace saved to {}", path.display());
            0
        }
        _ => {
            let _ = writeln!(
                err,
                "mskey-linux: the typing trace could not be written to {}",
                store.traces_dir().display()
            );
            1
        }
    }
}

pub fn run_trace_command(action: Option<&str>) -> i32 {
    let store = TraceStore::new(&config_dir());
    run_trace_cli(action, &store, &mut io::stdout(), &mut io::stderr(), SAVE_WAIT)
}
