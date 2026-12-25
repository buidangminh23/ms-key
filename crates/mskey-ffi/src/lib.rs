#![allow(clippy::missing_safety_doc)]

use std::ffi::{CStr, CString, c_char};
use std::fs::{self, File};
use std::io::{self, Write};
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Mutex;

use mskey_core::{
    CaseTransform, Charset, Config, ConfigLock, ConvertEncoding, Engine, EngineAction, SwitchPreset,
    convert_text, convert_with_encoding, detect_convert_encoding, normalize_tone_style, trace,
    update,
};
use serde_json::{Map, Value};

pub struct MsKeyHandle {
    engine: Mutex<Engine>,
}

pub struct MsKeyConfigLock {
    _guard: ConfigLock,
}

#[repr(C)]
pub struct MsKeyAction {
    pub kind: u8,
    pub backspaces: u32,
    pub text: *mut c_char,
}

impl MsKeyAction {
    fn pass_through() -> Self {
        Self {
            kind: 0,
            backspaces: 0,
            text: ptr::null_mut(),
        }
    }
}

fn to_c_string(s: &str) -> *mut c_char {
    let cleaned = if s.contains('\0') {
        s.replace('\0', "")
    } else {
        s.to_string()
    };
    CString::new(cleaned)
        .map(CString::into_raw)
        .unwrap_or(ptr::null_mut())
}

fn from_c_str(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .ok()
        .map(ToOwned::to_owned)
}

fn from_c_str_lossy(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    Some(unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned())
}

fn load_config(config_json: *const c_char) -> Option<Config> {
    from_c_str_lossy(config_json)
        .and_then(|raw| Config::load_json(&raw))
        .map(|(config, _)| config)
}

fn read_config_object(path: &Path) -> io::Result<Option<Map<String, Value>>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let text = String::from_utf8_lossy(&bytes);
    let raw = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    if raw.trim().is_empty() {
        return Ok(None);
    }
    if Config::load_json(raw).is_none() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(serde_json::from_str(raw)?))
}

fn config_from(fields: &Map<String, Value>) -> io::Result<Config> {
    Config::load_json(&serde_json::to_string(fields)?)
        .map(|(config, _)| config)
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

fn replace_file(path: &Path, body: &str) -> io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(parent) = target.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let mut staged = target.as_os_str().to_owned();
    staged.push(format!(".{}.tmp", std::process::id()));
    let staged = PathBuf::from(staged);
    let written = File::create(&staged).and_then(|mut file| {
        file.write_all(body.as_bytes())?;
        if let Ok(meta) = fs::metadata(&target) {
            file.set_permissions(meta.permissions())?;
        }
        file.sync_all()
    });
    let replaced = written.and_then(|()| fs::rename(&staged, &target));
    if replaced.is_err() {
        let _ = fs::remove_file(&staged);
    }
    replaced
}

const MIGRATED_FIELDS: [&str; 3] = ["config_version", "show_switch_osd", "show_caret_osd"];

fn adopt_shared_changes(
    path: &Path,
    sync_path: &Path,
    fields: &mut Map<String, Value>,
) -> io::Result<()> {
    let local = config_from(fields)?;
    if local.sync_config_path.trim().is_empty() {
        return Ok(());
    }
    let Some(merged) = local.pull_from_sync_file(path, sync_path)? else {
        return Ok(());
    };
    let (before, after) = (serde_json::to_value(&local)?, serde_json::to_value(&merged)?);
    let stored_version = fields.get("config_version").and_then(Value::as_u64).unwrap_or(0);
    let is_migrated = stored_version < u64::from(local.config_version);
    for (name, value) in after.as_object().into_iter().flatten() {
        if before[name] != *value || (is_migrated && MIGRATED_FIELDS.contains(&name.as_str())) {
            fields.insert(name.clone(), value.clone());
        }
    }
    replace_file(path, &serde_json::to_string_pretty(fields)?)
}

fn share_changes(
    path: &Path,
    sync_path: &Path,
    previous: Option<&str>,
    current: &Config,
) -> io::Result<()> {
    if current.sync_config_path.trim().is_empty() {
        return Ok(());
    }
    current.push_to_sync_file(path, previous, sync_path)
}

fn report_sync_failure(sync_path: &Path, result: io::Result<()>) {
    if let Err(err) = result {
        eprintln!("mskey: cannot sync {}: {err}", sync_path.display());
    }
}

fn store_vietnamese_enabled(path: &Path, sync_path: Option<&Path>, enabled: bool) -> io::Result<()> {
    let _lock = ConfigLock::acquire(path);
    let mut fields = match read_config_object(path)? {
        Some(fields) => fields,
        None => serde_json::from_str(&Config::default().to_json_pretty()?)?,
    };
    if let Some(sync_path) = sync_path {
        report_sync_failure(sync_path, adopt_shared_changes(path, sync_path, &mut fields));
    }
    let previous = config_from(&fields)?.to_json_pretty()?;
    fields.insert("vietnamese_enabled".to_string(), Value::Bool(enabled));
    replace_file(path, &serde_json::to_string_pretty(&fields)?)?;
    if let Some(sync_path) = sync_path {
        let shared = share_changes(path, sync_path, Some(&previous), &config_from(&fields)?);
        report_sync_failure(sync_path, shared);
    }
    Ok(())
}

fn load_synced_config(path: &Path, sync_path: &Path) -> io::Result<Config> {
    let _lock = ConfigLock::acquire(path);
    let mut fields = read_config_object(path)?.ok_or(io::ErrorKind::NotFound)?;
    adopt_shared_changes(path, sync_path, &mut fields)?;
    config_from(&fields)
}

fn store_synced_config(path: &Path, sync_path: Option<&Path>, config: &Config) -> io::Result<()> {
    let _lock = ConfigLock::acquire(path);
    let previous = match fs::read(path) {
        Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    let mut fields = match read_config_object(path) {
        Ok(stored) => stored.unwrap_or_default(),
        Err(err) if err.kind() == io::ErrorKind::InvalidData => Map::new(),
        Err(err) => return Err(err),
    };
    if let Value::Object(current) = serde_json::to_value(config)? {
        fields.extend(current);
    }
    replace_file(path, &serde_json::to_string_pretty(&fields)?)?;
    if let Some(sync_path) = sync_path {
        let shared = share_changes(path, sync_path, previous.as_deref(), config);
        report_sync_failure(sync_path, shared);
    }
    Ok(())
}

fn trace_kind(kind: Option<&str>) -> &'static str {
    match kind {
        Some("on") => "on",
        Some("key") => "key",
        Some("eng") => "eng",
        Some("out") => "out",
        Some("send") => "send",
        Some("echo") => "echo",
        Some("reset") => "reset",
        Some("focus") => "focus",
        Some("sur") => "sur",
        _ => "info",
    }
}

fn map_action(action: EngineAction) -> MsKeyAction {
    match action {
        EngineAction::PassThrough => MsKeyAction::pass_through(),
        EngineAction::Replace { backspaces, text } => MsKeyAction {
            kind: 1,
            backspaces: backspaces.min(u32::MAX as usize) as u32,
            text: to_c_string(&text),
        },
    }
}

fn parse_charset(code: u8) -> Charset {
    match code {
        1 => Charset::Tcvn3,
        2 => Charset::VniWindows,
        3 => Charset::UnicodeComposite,
        _ => Charset::Unicode,
    }
}

fn parse_case(code: u8) -> CaseTransform {
    match code {
        1 => CaseTransform::Upper,
        2 => CaseTransform::Lower,
        3 => CaseTransform::Sentence,
        4 => CaseTransform::Title,
        5 => CaseTransform::StripDiacritics,
        6 => CaseTransform::NormalizeModernTone,
        7 => CaseTransform::NormalizeClassicTone,
        _ => CaseTransform::None,
    }
}

fn parse_convert_encoding(code: u8) -> ConvertEncoding {
    match code {
        1 => ConvertEncoding::Tcvn3,
        2 => ConvertEncoding::VniWindows,
        3 => ConvertEncoding::UnicodeComposite,
        4 => ConvertEncoding::Viqr,
        _ => ConvertEncoding::Unicode,
    }
}

fn encode_convert_encoding(enc: ConvertEncoding) -> u8 {
    match enc {
        ConvertEncoding::Unicode => 0,
        ConvertEncoding::Tcvn3 => 1,
        ConvertEncoding::VniWindows => 2,
        ConvertEncoding::UnicodeComposite => 3,
        ConvertEncoding::Viqr => 4,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_create(config_json: *const c_char) -> *mut MsKeyHandle {
    catch_unwind(|| {
        let cfg = load_config(config_json).unwrap_or_default();
        Box::into_raw(Box::new(MsKeyHandle {
            engine: Mutex::new(Engine::new(cfg)),
        }))
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_destroy(handle: *mut MsKeyHandle) {
    let _ = catch_unwind(|| {
        if !handle.is_null() {
            unsafe {
                drop(Box::from_raw(handle));
            }
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn mskey_default_config_json() -> *mut c_char {
    catch_unwind(|| {
        Config::default()
            .to_json_pretty()
            .map(|s| to_c_string(&s))
            .unwrap_or(ptr::null_mut())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_get_config_json(handle: *mut MsKeyHandle) -> *mut c_char {
    catch_unwind(|| {
        let Some(h) = (unsafe { handle.as_ref() }) else {
            return ptr::null_mut();
        };
        let guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .config()
            .to_json_pretty()
            .map(|s| to_c_string(&s))
            .unwrap_or(ptr::null_mut())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_set_config_json(
    handle: *mut MsKeyHandle,
    config_json: *const c_char,
) -> bool {
    catch_unwind(|| {
        let Some(h) = (unsafe { handle.as_ref() }) else {
            return false;
        };
        let Some(cfg) = load_config(config_json) else {
            return false;
        };
        let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
        guard.update_config(cfg);
        true
    })
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_load_config_json(raw_json: *const c_char) -> *mut c_char {
    catch_unwind(|| {
        load_config(raw_json)
            .and_then(|cfg| cfg.to_json_pretty().ok())
            .map(|s| to_c_string(&s))
            .unwrap_or(ptr::null_mut())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_load_synced_config_json(
    config_path: *const c_char,
    sync_path: *const c_char,
) -> *mut c_char {
    catch_unwind(|| {
        let path = |raw| from_c_str(raw).filter(|path| !path.is_empty()).map(PathBuf::from);
        let (Some(config_path), Some(sync_path)) = (path(config_path), path(sync_path)) else {
            return ptr::null_mut();
        };
        load_synced_config(&config_path, &sync_path)
            .and_then(|config| Ok(config.to_json_pretty()?))
            .map(|json| to_c_string(&json))
            .unwrap_or(ptr::null_mut())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_save_synced_config_json(
    config_path: *const c_char,
    sync_path: *const c_char,
    config_json: *const c_char,
) -> bool {
    catch_unwind(|| {
        let path = |raw| from_c_str(raw).filter(|path| !path.is_empty()).map(PathBuf::from);
        let config = from_c_str(config_json).and_then(|raw| Config::from_json_str(&raw).ok());
        let (Some(config_path), Some(config)) = (path(config_path), config) else {
            return false;
        };
        store_synced_config(&config_path, path(sync_path).as_deref(), &config).is_ok()
    })
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_keep_user_data(
    config_json: *const c_char,
    previous_json: *const c_char,
) -> *mut c_char {
    catch_unwind(|| {
        let load = |raw| from_c_str(raw).and_then(|raw| Config::load_json(&raw));
        let (Some((mut cfg, _)), Some((previous, _))) = (load(config_json), load(previous_json))
        else {
            return ptr::null_mut();
        };
        cfg.keep_user_data_from(&previous);
        cfg.to_json_pretty()
            .map(|s| to_c_string(&s))
            .unwrap_or(ptr::null_mut())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_sync_file_update(
    config_json: *const c_char,
    previous_local_json: *const c_char,
    sync_file_json: *const c_char,
) -> *mut c_char {
    catch_unwind(|| {
        from_c_str(config_json)
            .and_then(|raw| Config::from_json_str(&raw).ok())
            .and_then(|cfg| {
                cfg.sync_file_update(
                    from_c_str(previous_local_json).as_deref(),
                    from_c_str(sync_file_json).as_deref(),
                )
            })
            .map(|s| to_c_string(&s))
            .unwrap_or(ptr::null_mut())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_shared_file_update(
    config_json: *const c_char,
    previous_local_json: *const c_char,
    shared_file_json: *const c_char,
) -> *mut c_char {
    catch_unwind(|| {
        from_c_str(config_json)
            .and_then(|raw| Config::from_json_str(&raw).ok())
            .and_then(|cfg| {
                cfg.shared_file_update(
                    from_c_str(previous_local_json).as_deref(),
                    from_c_str(shared_file_json).as_deref(),
                )
            })
            .map(|json| to_c_string(&json))
            .unwrap_or(ptr::null_mut())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_switch_preset_refusal(
    config_json: *const c_char,
    preset: *const c_char,
    shown: *const c_char,
) -> *mut c_char {
    catch_unwind(|| {
        let Some(config) = load_config(config_json) else {
            return ptr::null_mut();
        };
        let preset = match from_c_str(preset) {
            Some(name) => serde_json::from_value::<SwitchPreset>(Value::String(name)).ok(),
            None => Some(config.switch_preset),
        };
        let shown = from_c_str_lossy(shown).unwrap_or_default();
        preset
            .and_then(|preset| config.switch_preset_refusal(preset, &shown))
            .map(|reason| to_c_string(&reason))
            .unwrap_or(ptr::null_mut())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_config_lock_acquire(
    config_path: *const c_char,
) -> *mut MsKeyConfigLock {
    catch_unwind(|| {
        from_c_str(config_path)
            .filter(|path| !path.is_empty())
            .map(|path| {
                Box::into_raw(Box::new(MsKeyConfigLock {
                    _guard: ConfigLock::acquire(Path::new(&path)),
                }))
            })
            .unwrap_or(ptr::null_mut())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_config_lock_release(lock: *mut MsKeyConfigLock) {
    let _ = catch_unwind(|| {
        if !lock.is_null() {
            unsafe {
                drop(Box::from_raw(lock));
            }
        }
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_import_evkey_tree(tree_text: *const c_char) -> *mut c_char {
    catch_unwind(|| {
        let Some(raw) = from_c_str(tree_text) else {
            return ptr::null_mut();
        };
        let cfg = Config::import_evkey_tree(&raw);
        cfg.to_json_pretty()
            .map(|s| to_c_string(&s))
            .unwrap_or(ptr::null_mut())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_set_enabled(handle: *mut MsKeyHandle, enabled: bool) {
    let _ = catch_unwind(|| {
        if let Some(h) = unsafe { handle.as_ref() } {
            let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
            guard.set_vietnamese_enabled(enabled);
        }
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_is_enabled(handle: *mut MsKeyHandle) -> bool {
    catch_unwind(|| {
        let Some(h) = (unsafe { handle.as_ref() }) else {
            return false;
        };
        let guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
        guard.config().vietnamese_enabled
    })
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_reset_word(handle: *mut MsKeyHandle) {
    let _ = catch_unwind(|| {
        if let Some(h) = unsafe { handle.as_ref() } {
            let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
            guard.reset_word();
        }
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_step_back_delimiter(handle: *mut MsKeyHandle) {
    let _ = catch_unwind(|| {
        if let Some(h) = unsafe { handle.as_ref() } {
            let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
            guard.step_back_delimiter();
        }
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_reset_all(handle: *mut MsKeyHandle) {
    let _ = catch_unwind(|| {
        if let Some(h) = unsafe { handle.as_ref() } {
            let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
            guard.reset_all();
        }
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_process_key(handle: *mut MsKeyHandle, codepoint: u32) -> MsKeyAction {
    catch_unwind(|| {
        let Some(h) = (unsafe { handle.as_ref() }) else {
            return MsKeyAction::pass_through();
        };
        let Some(ch) = char::from_u32(codepoint) else {
            return MsKeyAction::pass_through();
        };
        let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
        map_action(guard.process_key(ch))
    })
    .unwrap_or_else(|_| MsKeyAction::pass_through())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_process_backspace(handle: *mut MsKeyHandle) -> MsKeyAction {
    catch_unwind(|| {
        let Some(h) = (unsafe { handle.as_ref() }) else {
            return MsKeyAction::pass_through();
        };
        let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
        map_action(guard.process_backspace())
    })
    .unwrap_or_else(|_| MsKeyAction::pass_through())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_process_escape(handle: *mut MsKeyHandle) -> MsKeyAction {
    catch_unwind(|| {
        let Some(h) = (unsafe { handle.as_ref() }) else {
            return MsKeyAction::pass_through();
        };
        let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
        map_action(guard.process_escape())
    })
    .unwrap_or_else(|_| MsKeyAction::pass_through())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_set_temporary_english(handle: *mut MsKeyHandle, enabled: bool) {
    let _ = catch_unwind(|| {
        if let Some(h) = unsafe { handle.as_ref() } {
            let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
            guard.set_temporary_english(enabled);
        }
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_take_pending_cursor_left(handle: *mut MsKeyHandle) -> u32 {
    catch_unwind(|| {
        let Some(h) = (unsafe { handle.as_ref() }) else {
            return 0;
        };
        let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
        guard.take_pending_cursor_left().min(u32::MAX as usize) as u32
    })
    .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_set_clipboard_text(
    handle: *mut MsKeyHandle,
    text: *const c_char,
) {
    let _ = catch_unwind(|| {
        if let Some(h) = unsafe { handle.as_ref() } {
            let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
            guard.set_clipboard_text(from_c_str_lossy(text));
        }
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_toggle_last_committed_word(
    handle: *mut MsKeyHandle,
) -> MsKeyAction {
    catch_unwind(|| {
        let Some(h) = (unsafe { handle.as_ref() }) else {
            return MsKeyAction::pass_through();
        };
        let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
        map_action(guard.toggle_last_committed_word())
    })
    .unwrap_or_else(|_| MsKeyAction::pass_through())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_hydrate_word(handle: *mut MsKeyHandle, word: *const c_char) {
    let _ = catch_unwind(|| {
        if let Some(h) = unsafe { handle.as_ref() }
            && let Some(text) = from_c_str(word)
        {
            let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
            guard.hydrate_word(&text);
        }
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_current_word(handle: *mut MsKeyHandle) -> *mut c_char {
    catch_unwind(|| {
        let Some(h) = (unsafe { handle.as_ref() }) else {
            return ptr::null_mut();
        };
        let guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
        to_c_string(&guard.current_word())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_last_word_for_dict(handle: *mut MsKeyHandle) -> *mut c_char {
    catch_unwind(|| {
        let Some(h) = (unsafe { handle.as_ref() }) else {
            return ptr::null_mut();
        };
        let guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .last_word_for_dict()
            .map(|w| to_c_string(&w))
            .unwrap_or(ptr::null_mut())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_apply_profile(
    handle: *mut MsKeyHandle,
    name: *const c_char,
) -> bool {
    catch_unwind(|| {
        let Some(h) = (unsafe { handle.as_ref() }) else {
            return false;
        };
        let Some(profile_name) = from_c_str(name) else {
            return false;
        };
        let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
        let mut cfg = guard.config().clone();
        if cfg.apply_profile(&profile_name) {
            guard.update_config(cfg);
            true
        } else {
            false
        }
    })
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_normalize_tone_style(
    input: *const c_char,
    modern_tone: bool,
) -> *mut c_char {
    catch_unwind(|| {
        let Some(text) = from_c_str(input) else {
            return ptr::null_mut();
        };
        to_c_string(&normalize_tone_style(&text, modern_tone))
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_is_newer_version(
    current: *const c_char,
    candidate: *const c_char,
) -> bool {
    catch_unwind(|| {
        let Some(cur) = from_c_str(current) else {
            return false;
        };
        let Some(cand) = from_c_str(candidate) else {
            return false;
        };
        update::is_newer_version(&cur, &cand)
    })
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_convert_text(
    input: *const c_char,
    from_charset: u8,
    to_charset: u8,
    case_mode: u8,
) -> *mut c_char {
    catch_unwind(|| {
        let Some(text) = from_c_str(input) else {
            return ptr::null_mut();
        };
        let out = convert_text(
            &text,
            parse_charset(from_charset),
            parse_charset(to_charset),
            parse_case(case_mode),
        );
        to_c_string(&out)
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_convert_with_encoding(
    input: *const c_char,
    from_enc: u8,
    to_enc: u8,
    case_mode: u8,
) -> *mut c_char {
    catch_unwind(|| {
        let Some(text) = from_c_str(input) else {
            return ptr::null_mut();
        };
        let out = convert_with_encoding(
            &text,
            parse_convert_encoding(from_enc),
            parse_convert_encoding(to_enc),
            parse_case(case_mode),
        );
        to_c_string(&out)
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_detect_charset(input: *const c_char) -> u8 {
    catch_unwind(|| {
        let Some(text) = from_c_str(input) else {
            return 0;
        };
        encode_convert_encoding(detect_convert_encoding(&text))
    })
    .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_format_macro_text(config_json: *const c_char) -> *mut c_char {
    catch_unwind(|| {
        let Some(raw) = from_c_str(config_json) else {
            return ptr::null_mut();
        };
        let Ok(cfg) = Config::from_json_str(&raw) else {
            return ptr::null_mut();
        };
        to_c_string(&cfg.format_macro_text())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_parse_macro_text(raw_text: *const c_char) -> *mut c_char {
    catch_unwind(|| {
        let Some(raw) = from_c_str(raw_text) else {
            return ptr::null_mut();
        };
        let entries = Config::parse_macro_text(&raw);
        serde_json::to_string(&entries)
            .map(|s| to_c_string(&s))
            .unwrap_or(ptr::null_mut())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_is_active_delimiter(handle: *mut MsKeyHandle, codepoint: u32) -> bool {
    catch_unwind(|| {
        let Some(h) = (unsafe { handle.as_ref() }) else {
            return false;
        };
        let Some(ch) = char::from_u32(codepoint) else {
            return false;
        };
        let guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
        guard.is_active_delimiter(ch)
    })
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub extern "C" fn mskey_is_word_delimiter(codepoint: u32) -> bool {
    char::from_u32(codepoint).is_some_and(Engine::is_word_delimiter)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_needs_clipboard(handle: *mut MsKeyHandle, codepoint: u32) -> bool {
    catch_unwind(|| {
        let Some(h) = (unsafe { handle.as_ref() }) else {
            return false;
        };
        let Some(ch) = char::from_u32(codepoint) else {
            return false;
        };
        let guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
        guard.macro_needs_clipboard(ch)
    })
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_save_vietnamese_enabled(
    config_path: *const c_char,
    sync_path: *const c_char,
    enabled: bool,
) -> bool {
    catch_unwind(|| {
        let Some(path) = from_c_str(config_path).filter(|path| !path.is_empty()) else {
            return false;
        };
        let sync = from_c_str(sync_path).filter(|sync| !sync.is_empty()).map(PathBuf::from);
        store_vietnamese_enabled(Path::new(&path), sync.as_deref(), enabled).is_ok()
    })
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_set_clock_offset(handle: *mut MsKeyHandle, offset_secs: i64) {
    let _ = catch_unwind(|| {
        if let Some(h) = unsafe { handle.as_ref() } {
            let mut guard = h.engine.lock().unwrap_or_else(|e| e.into_inner());
            guard.set_clock_offset_secs(offset_secs);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn mskey_trace_set_enabled(enabled: bool) {
    let _ = catch_unwind(|| trace::set_enabled(enabled));
}

#[unsafe(no_mangle)]
pub extern "C" fn mskey_trace_enabled() -> bool {
    trace::enabled()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_trace_record(kind: *const c_char, detail: *const c_char) {
    let _ = catch_unwind(|| {
        if !trace::enabled() {
            return;
        }
        let kind = if kind.is_null() {
            None
        } else {
            unsafe { CStr::from_ptr(kind) }.to_str().ok()
        };
        let detail = if detail.is_null() {
            None
        } else {
            Some(unsafe { CStr::from_ptr(detail) }.to_string_lossy())
        };
        trace::record(trace_kind(kind), format_args!("{}", detail.as_deref().unwrap_or("")));
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_trace_render(
    version: *const c_char,
    platform: *const c_char,
    saved_at: *const c_char,
) -> *mut c_char {
    catch_unwind(|| {
        let version = from_c_str(version).unwrap_or_else(|| "unknown".to_string());
        let platform = from_c_str(platform).unwrap_or_else(|| "unknown".to_string());
        let saved_at = from_c_str(saved_at).unwrap_or_else(|| "unknown".to_string());
        trace::render(&version, &platform, &saved_at)
            .map(|text| to_c_string(&text))
            .unwrap_or(ptr::null_mut())
    })
    .unwrap_or(ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_free_string(ptr: *mut c_char) {
    let _ = catch_unwind(|| {
        if !ptr.is_null() {
            unsafe {
                drop(CString::from_raw(ptr));
            }
        }
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mskey_free_action(action: MsKeyAction) {
    unsafe { mskey_free_string(action.text) };
}
