use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

struct Held {
    key: PathBuf,
    owner: ThreadId,
    depth: usize,
    excludes_others: bool,
    file: Option<File>,
}

static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());

const POLL: Duration = Duration::from_millis(2);

#[derive(Debug)]
pub struct ConfigLock {
    key: PathBuf,
    owner: ThreadId,
    is_held: bool,
}

impl ConfigLock {
    pub const WAIT: Duration = Duration::from_millis(200);

    pub fn acquire(config_path: &Path) -> Self {
        Self::acquire_within(config_path, Self::WAIT)
    }

    pub fn acquire_within(config_path: &Path, wait: Duration) -> Self {
        if let Some(parent) = config_path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            let _ = fs::create_dir_all(parent);
        }
        let key = lock_key(config_path);
        let owner = thread::current().id();
        let deadline = Instant::now() + wait;
        let mut file = None;
        loop {
            {
                let mut held = held();
                if let Some(entry) =
                    held.iter_mut().find(|entry| entry.owner == owner && entry.key == key)
                {
                    entry.depth += 1;
                    return Self { is_held: entry.file.is_some(), key, owner };
                }
                let mut is_locked = false;
                if !held.iter().any(|entry| entry.excludes_others && entry.key == key) {
                    if file.is_none() {
                        file = open_lock_file(config_path);
                    }
                    is_locked = match file.as_ref().map(File::try_lock) {
                        Some(Ok(())) => true,
                        Some(Err(TryLockError::WouldBlock)) => false,
                        Some(Err(TryLockError::Error(_))) | None => {
                            file = None;
                            true
                        }
                    };
                }
                if is_locked || Instant::now() >= deadline {
                    let file = file.filter(|_| is_locked);
                    let is_held = file.is_some();
                    held.push(Held {
                        key: key.clone(),
                        owner,
                        depth: 1,
                        excludes_others: is_locked,
                        file,
                    });
                    return Self { is_held, key, owner };
                }
            }
            thread::sleep(POLL);
        }
    }

    pub fn is_held(&self) -> bool {
        self.is_held
    }
}

impl Drop for ConfigLock {
    fn drop(&mut self) {
        let mut held = held();
        let Some(index) =
            held.iter().position(|entry| entry.owner == self.owner && entry.key == self.key)
        else {
            return;
        };
        held[index].depth -= 1;
        if held[index].depth == 0
            && let Some(file) = held.swap_remove(index).file
        {
            let _ = file.unlock();
        }
    }
}

fn held() -> MutexGuard<'static, Vec<Held>> {
    HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn config_lock_path(config_path: &Path) -> PathBuf {
    let mut name = OsString::from(config_path.as_os_str());
    name.push(".lock");
    PathBuf::from(name)
}

fn lock_key(config_path: &Path) -> PathBuf {
    let parent = config_path.parent().filter(|parent| !parent.as_os_str().is_empty());
    let folder = parent.unwrap_or(Path::new("."));
    match (fs::canonicalize(folder), config_path.file_name()) {
        (Ok(folder), Some(name)) => folder.join(name),
        _ => config_path.to_path_buf(),
    }
}

fn open_lock_file(config_path: &Path) -> Option<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(config_lock_path(config_path))
        .ok()
}
