pub mod config;
mod config_lock;
mod config_store;
pub mod converter;
pub mod converter_extra;
pub mod dict;
pub mod engine;
mod engine_helpers;
mod engine_quick;
mod engine_roles;
pub mod syllable;
mod syllable_rimes;
pub mod tables;
pub mod trace;
pub mod transform;
pub mod update;

pub use config::{
    Charset, Config, ConfigProfile, CustomKeyMap, HoldEnglishKey,
    HotkeyAction, HotkeyCombo, InputMethod, MacroEntry, Mechanism, SwitchPreset, ThemeMode,
};
pub use config_lock::{ConfigLock, config_lock_path};
pub use config_store::sync_base_path;
pub use converter::{CaseTransform, apply_case_transform, convert_text};
pub use converter_extra::{
    ConvertEncoding, convert_with_encoding, detect_charset, detect_convert_encoding,
    normalize_tone_style, strip_vietnamese_diacritics,
};
pub use engine::{Engine, EngineAction};
