use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use mskey_core::{
    Config, ConfigLock, HotkeyAction, HotkeyCombo, InputMethod, SwitchPreset, config_lock_path,
    sync_base_path,
};
use serde_json::Value;

const MACHINE_ONLY: [&str; 3] = ["vietnamese_enabled", "run_as_admin", "auto_start"];
const CHILD_COUNTER: &str = "MSKEY_LOCK_TEST_COUNTER";
const CHILD_HOLDER: &str = "MSKEY_LOCK_TEST_HOLDER";
const ROUNDS: usize = 25;

struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("mskey_third_pass_{name}_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn local(&self) -> PathBuf {
        self.dir.join("config.json")
    }

    fn shared(&self) -> PathBuf {
        self.dir.join("shared.json")
    }

    fn config(&self) -> Config {
        Config {
            sync_config_path: self.shared().to_string_lossy().into_owned(),
            ..Config::default()
        }
    }

    fn save(&self, config: &Config) {
        let previous = fs::read_to_string(self.local()).ok();
        fs::write(self.local(), config.to_json_pretty().unwrap()).unwrap();
        config.push_to_sync_file(&self.local(), previous.as_deref(), &self.shared()).unwrap();
    }

    fn start(&self) -> Config {
        let local = Config::from_json_str(&fs::read_to_string(self.local()).unwrap()).unwrap();
        local.pull_from_sync_file(&self.local(), &self.shared()).unwrap().unwrap_or(local)
    }

    fn shared_json(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(self.shared()).unwrap()).unwrap()
    }

    fn edit_shared(&self, edit: impl FnOnce(&mut Value)) {
        let mut json = self.shared_json();
        edit(&mut json);
        fs::write(self.shared(), serde_json::to_string_pretty(&json).unwrap()).unwrap();
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if let Ok(files) = fs::read_dir(&self.dir) {
            for file in files.flatten() {
                let _ = fs::remove_file(file.path());
            }
        }
        let _ = fs::remove_dir(&self.dir);
    }
}

fn machine_settings(config: &Config) -> (bool, bool, bool) {
    (config.vietnamese_enabled, config.run_as_admin, config.auto_start)
}

#[test]
fn a_new_shared_file_carries_no_machine_settings_and_still_loads() {
    let disk = Sandbox::new("push_new");
    let mut config = disk.config();
    config.vietnamese_enabled = false;
    config.run_as_admin = true;
    config.auto_start = false;
    config.input_method = InputMethod::Vni;
    disk.save(&config);

    let shared = disk.shared_json();
    for name in MACHINE_ONLY {
        assert!(shared.get(name).is_none(), "{name}");
    }
    assert_eq!(shared["input_method"], "Vni");
    let read_elsewhere = Config::from_json_str(&fs::read_to_string(disk.shared()).unwrap()).unwrap();
    assert_eq!(read_elsewhere.input_method, InputMethod::Vni);
    assert_eq!(machine_settings(&read_elsewhere), machine_settings(&Config::default()));
}

#[test]
fn switching_a_machine_setting_leaves_the_shared_file_untouched() {
    let disk = Sandbox::new("push_toggle");
    let mut config = disk.config();
    disk.save(&config);
    let before = fs::read_to_string(disk.shared()).unwrap();

    config.vietnamese_enabled = false;
    config.run_as_admin = true;
    config.auto_start = false;
    disk.save(&config);
    assert_eq!(fs::read_to_string(disk.shared()).unwrap(), before);

    config.modern_tone = false;
    disk.save(&config);
    let shared = disk.shared_json();
    assert_eq!(shared["modern_tone"], false);
    for name in MACHINE_ONLY {
        assert!(shared.get(name).is_none(), "{name}");
    }
}

#[test]
fn machine_settings_in_an_older_shared_file_are_kept_there_and_not_adopted() {
    let disk = Sandbox::new("pull_old");
    let mut config = disk.config();
    config.vietnamese_enabled = false;
    config.run_as_admin = true;
    config.auto_start = false;
    disk.save(&config);
    disk.edit_shared(|json| {
        json["vietnamese_enabled"] = true.into();
        json["run_as_admin"] = false.into();
        json["auto_start"] = true.into();
        json["input_method"] = "Vni".into();
    });

    let merged = disk.start();
    assert_eq!(merged.input_method, InputMethod::Vni);
    assert_eq!(machine_settings(&merged), (false, true, false));
    let stored = Config::from_json_str(&fs::read_to_string(disk.local()).unwrap()).unwrap();
    assert_eq!(machine_settings(&stored), (false, true, false));

    let mut next = merged.clone();
    next.vietnamese_enabled = true;
    next.spelling_check = false;
    disk.save(&next);
    let shared = disk.shared_json();
    assert_eq!(shared["spelling_check"], false);
    assert_eq!(shared["vietnamese_enabled"], true);
    assert_eq!(shared["run_as_admin"], false);
    assert_eq!(shared["auto_start"], true);
    assert_eq!(shared["input_method"], "Vni");
}

#[test]
fn the_first_pull_without_a_merge_base_keeps_machine_settings() {
    let disk = Sandbox::new("pull_first");
    let mut local = disk.config();
    local.vietnamese_enabled = false;
    local.run_as_admin = true;
    local.auto_start = false;
    fs::write(disk.local(), local.to_json_pretty().unwrap()).unwrap();
    let old = SystemTime::now() - Duration::from_secs(120);
    File::options().write(true).open(disk.local()).unwrap().set_modified(old).unwrap();
    let written_by_0_2_24 = r#"{"vietnamese_enabled":true,"run_as_admin":false,"auto_start":true,
        "input_method":"Vni","macros":[{"shortcut":"vn","expansion":"Việt Nam"}]}"#;
    fs::write(disk.shared(), written_by_0_2_24).unwrap();
    assert!(!sync_base_path(&disk.local()).exists());

    let merged = disk.start();
    assert_eq!(merged.input_method, InputMethod::Vni);
    assert_eq!(merged.macros.len(), 1);
    assert_eq!(machine_settings(&merged), (false, true, false));
}

#[test]
fn merging_into_a_local_file_still_writes_machine_settings() {
    let base = Config::default();
    let mut ours = base.clone();
    ours.vietnamese_enabled = false;
    let stored = base.to_json_pretty().unwrap();
    let local = ours.sync_file_update(Some(&stored), Some(&stored)).unwrap();
    assert!(!Config::from_json_str(&local).unwrap().vietnamese_enabled);
    let shared = ours.shared_file_update(Some(&stored), Some(&stored)).unwrap();
    assert!(Config::from_json_str(&shared).unwrap().vietnamese_enabled);
}

#[test]
fn a_switch_preset_that_another_action_uses_is_reported() {
    let mut config = Config::default();
    for preset in [
        SwitchPreset::CtrlShift,
        SwitchPreset::ShiftShift,
        SwitchPreset::AltZ,
        SwitchPreset::CtrlSpace,
        SwitchPreset::Custom,
    ] {
        assert_eq!(config.switch_preset_conflict(preset), None, "{preset:?}");
        assert_eq!(config.switch_preset_refusal(preset, "x"), None, "{preset:?}");
    }

    config.undo_last_word_hotkey = HotkeyCombo::ALT_Z;
    config.convert_selection_hotkey = HotkeyCombo::CTRL_SPACE;
    config.custom_switch_hotkey = config.clipboard_convert_hotkey;
    assert_eq!(config.switch_preset_conflict(SwitchPreset::AltZ), Some(HotkeyAction::UndoLastWord));
    assert_eq!(
        config.switch_preset_conflict(SwitchPreset::CtrlSpace),
        Some(HotkeyAction::ConvertSelection)
    );
    assert_eq!(
        config.switch_preset_conflict(SwitchPreset::Custom),
        Some(HotkeyAction::ClipboardConvert)
    );
    assert_eq!(config.switch_preset_conflict(SwitchPreset::CtrlShift), None);
    assert_eq!(config.switch_preset_conflict(SwitchPreset::ShiftShift), None);
    assert_eq!(
        config.switch_preset_refusal(SwitchPreset::AltZ, "Alt + Z").unwrap(),
        "Tổ hợp Alt + Z đang được dùng cho “Hoàn tác từ vừa gõ”. Hãy chọn tổ hợp khác."
    );
    assert_eq!(
        config.switch_preset_refusal(SwitchPreset::CtrlSpace, " ").unwrap(),
        "Tổ hợp này đang được dùng cho “Chuyển đổi vùng chọn”. Hãy chọn tổ hợp khác."
    );

    config.custom_switch_hotkey.key_code = 0;
    assert_eq!(config.switch_preset_conflict(SwitchPreset::Custom), None);
    assert_eq!(config.switch_preset_combo(SwitchPreset::AltZ), Some(HotkeyCombo::ALT_Z));
    config.switch_preset = SwitchPreset::CtrlSpace;
    assert_eq!(config.hotkey_for(HotkeyAction::SwitchLanguage), Some(HotkeyCombo::CTRL_SPACE));
}

fn lock_like_another_process(config_path: &Path) -> File {
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(config_lock_path(config_path))
        .unwrap();
    file.lock().unwrap();
    file
}

fn add_one(counter: &Path) {
    let lock = ConfigLock::acquire_within(counter, Duration::from_secs(60));
    assert!(lock.is_held());
    let seen: usize = fs::read_to_string(counter).ok().and_then(|raw| raw.trim().parse().ok()).unwrap_or(0);
    thread::sleep(Duration::from_millis(1));
    fs::write(counter, (seen + 1).to_string()).unwrap();
}

fn spawn_self(test: &str, name: &str, path: &Path) -> std::process::Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--test-threads=1"])
        .env(name, path)
        .spawn()
        .unwrap()
}

#[test]
fn the_lock_is_reentrant_and_gives_up_after_a_bounded_wait() {
    let disk = Sandbox::new("lock_wait");
    let outer = ConfigLock::acquire(&disk.local());
    let started = Instant::now();
    let inner = ConfigLock::acquire(&disk.local());
    assert!(outer.is_held() && inner.is_held());
    assert!(started.elapsed() < Duration::from_millis(100));
    drop(inner);
    let other_thread = {
        let path = disk.local();
        thread::spawn(move || ConfigLock::acquire_within(&path, Duration::from_millis(40)).is_held())
    };
    assert!(!other_thread.join().unwrap());
    drop(outer);

    let foreign = lock_like_another_process(&disk.local());
    let started = Instant::now();
    let refused = ConfigLock::acquire(&disk.local());
    let waited = started.elapsed();
    assert!(!refused.is_held());
    assert!(waited >= ConfigLock::WAIT && waited < ConfigLock::WAIT + Duration::from_secs(2), "{waited:?}");
    drop(refused);
    foreign.unlock().unwrap();
    assert!(ConfigLock::acquire(&disk.local()).is_held());
}

#[test]
fn a_thread_that_gave_up_waits_once_and_does_not_block_others() {
    let disk = Sandbox::new("lock_once");
    let foreign = lock_like_another_process(&disk.local());
    let refused = ConfigLock::acquire(&disk.local());
    assert!(!refused.is_held());
    let started = Instant::now();
    let nested = ConfigLock::acquire(&disk.local());
    assert!(!nested.is_held());
    assert!(started.elapsed() < ConfigLock::WAIT);
    foreign.unlock().unwrap();

    let path = disk.local();
    let other = thread::spawn(move || ConfigLock::acquire(&path)).join().unwrap();
    assert!(other.is_held());
    drop(nested);
    drop(refused);
    assert!(!ConfigLock::acquire_within(&disk.local(), Duration::from_millis(20)).is_held());
    drop(other);
    assert!(ConfigLock::acquire(&disk.local()).is_held());
}

#[test]
fn sync_reads_and_writes_wait_for_the_lock_but_never_hang() {
    let disk = Sandbox::new("lock_sync");
    let config = disk.config();
    disk.save(&config);
    let foreign = lock_like_another_process(&disk.local());

    let started = Instant::now();
    disk.save(&Config { modern_tone: false, ..config.clone() });
    let waited = started.elapsed();
    assert!(waited >= ConfigLock::WAIT && waited < ConfigLock::WAIT + Duration::from_secs(5), "{waited:?}");
    assert_eq!(disk.shared_json()["modern_tone"], false);

    let started = Instant::now();
    disk.start();
    assert!(started.elapsed() >= ConfigLock::WAIT);
    foreign.unlock().unwrap();

    let started = Instant::now();
    disk.start();
    assert!(started.elapsed() < ConfigLock::WAIT);
}

#[test]
fn threads_and_processes_sharing_the_lock_lose_no_update() {
    if let Some(counter) = std::env::var_os(CHILD_COUNTER) {
        for _ in 0..ROUNDS {
            add_one(Path::new(&counter));
        }
        return;
    }
    let disk = Sandbox::new("lock_counter");
    let counter = disk.dir.join("counter.json");
    let children: Vec<_> = (0..3)
        .map(|_| spawn_self("threads_and_processes_sharing_the_lock_lose_no_update", CHILD_COUNTER, &counter))
        .collect();
    let threads: Vec<_> = (0..3)
        .map(|_| {
            let counter = counter.clone();
            thread::spawn(move || (0..ROUNDS).for_each(|_| add_one(&counter)))
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    assert_eq!(fs::read_to_string(&counter).unwrap(), (6 * ROUNDS).to_string());
}

#[test]
fn a_process_that_dies_holding_the_lock_releases_it() {
    if let Some(path) = std::env::var_os(CHILD_HOLDER) {
        let lock = ConfigLock::acquire(Path::new(&path));
        assert!(lock.is_held());
        fs::write(Path::new(&path), "held").unwrap();
        std::mem::forget(lock);
        std::process::exit(0);
    }
    let disk = Sandbox::new("lock_dead");
    let mut child = spawn_self("a_process_that_dies_holding_the_lock_releases_it", CHILD_HOLDER, &disk.local());
    assert!(child.wait().unwrap().success());
    assert_eq!(fs::read_to_string(disk.local()).unwrap(), "held");
    assert!(ConfigLock::acquire(&disk.local()).is_held());
}
