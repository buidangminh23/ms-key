use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::config::{Config, ConfigProfile, HotkeyCombo, MacroEntry};
use crate::config_lock::ConfigLock;

struct KeyedList {
    name: &'static str,
    key: fn(&Value) -> String,
    normalize: fn(&Value) -> Option<Value>,
}

const KEYED_LISTS: [KeyedList; 3] = [
    KeyedList {
        name: "macros",
        key: |item| MacroEntry::key(item_text(&item["shortcut"])),
        normalize: with_defaults::<MacroEntry>,
    },
    KeyedList {
        name: "user_dict_words",
        key: |item| item_text(item).to_lowercase(),
        normalize: with_defaults::<String>,
    },
    KeyedList {
        name: "profiles",
        key: |item| item_text(&item["name"]).to_ascii_lowercase(),
        normalize: with_defaults::<ConfigProfile>,
    },
];

const UNCONFIRMED_BASE: &str = "unconfirmed_base";

const MACHINE_ONLY: [&str; 3] = ["vietnamese_enabled", "run_as_admin", "auto_start"];

pub fn sync_base_path(local_path: &Path) -> PathBuf {
    local_path.with_extension("synced.json")
}

impl Config {
    pub fn load_json(raw: &str) -> Option<(Self, bool)> {
        let raw = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
        if !raw.trim_start().starts_with('{') {
            return None;
        }
        if let Ok(config) = Self::from_json_str(raw) {
            return Some((config, false));
        }
        let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(raw) else {
            return None;
        };
        let mut kept = Map::new();
        for (name, value) in fields {
            if is_readable(&name, &value) {
                kept.insert(name, value);
            } else if let Value::Array(items) = value {
                let items = items
                    .into_iter()
                    .filter(|item| is_readable(&name, &Value::Array(vec![item.clone()])))
                    .collect();
                kept.insert(name, Value::Array(items));
            }
        }
        let mut config: Self = serde_json::from_value(Value::Object(kept)).ok()?;
        config.migrate();
        Some((config, true))
    }

    pub fn keep_user_data_from(&mut self, previous: &Self) {
        let known: Vec<String> = self.macros.iter().map(|m| MacroEntry::key(&m.shortcut)).collect();
        self.macros.extend(
            previous
                .macros
                .iter()
                .filter(|m| !known.contains(&MacroEntry::key(&m.shortcut)))
                .cloned(),
        );
        for word in &previous.user_dict_words {
            if !crate::dict::is_user_word(word, &self.user_dict_words) {
                self.user_dict_words.push(word.clone());
            }
        }
        let known: Vec<String> = self.profiles.iter().map(|p| p.name.to_ascii_lowercase()).collect();
        self.profiles.extend(
            previous
                .profiles
                .iter()
                .filter(|p| !known.contains(&p.name.to_ascii_lowercase()))
                .cloned(),
        );
    }

    pub fn keep_machine_settings_from(&mut self, local: &Self) {
        self.vietnamese_enabled = local.vietnamese_enabled;
        self.run_as_admin = local.run_as_admin;
        self.auto_start = local.auto_start;
    }

    pub fn sync_file_update(
        &self,
        previous_local: Option<&str>,
        sync_file: Option<&str>,
    ) -> Option<String> {
        self.merged_file(previous_local, sync_file, &[])
    }

    pub fn shared_file_update(
        &self,
        previous_local: Option<&str>,
        sync_file: Option<&str>,
    ) -> Option<String> {
        self.merged_file(previous_local, sync_file, &MACHINE_ONLY)
    }

    fn merged_file(
        &self,
        previous_local: Option<&str>,
        sync_file: Option<&str>,
        withheld: &[&str],
    ) -> Option<String> {
        let mut ours = serde_json::to_value(self).ok()?;
        for name in withheld {
            ours.as_object_mut()?.remove(*name);
        }
        let Some(raw) = sync_file.filter(|raw| !raw.trim().is_empty()) else {
            return serde_json::to_string_pretty(&ours).ok();
        };
        let (theirs, _) = Self::load_json(raw)?;
        let mut merged: Value =
            serde_json::from_str(raw.strip_prefix('\u{FEFF}').unwrap_or(raw)).ok()?;
        let base = previous_local
            .and_then(Self::load_json)
            .map(|(config, _)| config)
            .filter(|config| config.sync_config_path.trim() == self.sync_config_path.trim())
            .and_then(|config| serde_json::to_value(config).ok());
        let target = merged.as_object_mut()?;
        let version = target.get("config_version").and_then(Value::as_u64);
        if version.unwrap_or(0) < u64::from(theirs.config_version) {
            target.insert("show_switch_osd".to_string(), theirs.show_switch_osd.into());
            target.insert("show_caret_osd".to_string(), theirs.show_caret_osd.into());
            target.insert("config_version".to_string(), theirs.config_version.into());
        }
        let stored_switch = target
            .get("custom_switch_hotkey")
            .and_then(|value| serde_json::from_value::<HotkeyCombo>(value.clone()).ok());
        if stored_switch.is_some_and(|stored| stored != theirs.custom_switch_hotkey) {
            target.insert(
                "custom_switch_hotkey".to_string(),
                serde_json::to_value(theirs.custom_switch_hotkey).ok()?,
            );
        }
        for (name, value) in ours.as_object()? {
            let before = base.as_ref().map(|base| &base[name]);
            if let Some(list) = KEYED_LISTS.iter().find(|list| list.name == name) {
                let theirs = target.entry(name.clone()).or_insert_with(|| Value::Array(Vec::new()));
                merge_list(theirs, before, value, list);
            } else if before.is_some_and(|before| before != value) || !target.contains_key(name) {
                target.insert(name.clone(), value.clone());
            }
        }
        target.insert(
            "sync_config_path".to_string(),
            Value::String(self.sync_config_path.clone()),
        );
        serde_json::to_string_pretty(&merged).ok()
    }

    pub fn push_to_sync_file(
        &self,
        local_path: &Path,
        previous_local: Option<&str>,
        sync_path: &Path,
    ) -> io::Result<()> {
        if sync_path == local_path {
            return Ok(());
        }
        let _lock = ConfigLock::acquire(local_path);
        let base_path = sync_base_path(local_path);
        let base = match read_optional(&base_path)? {
            Some(base) => base,
            None => {
                let seed = unconfirmed_base(previous_local.unwrap_or("{}"))?;
                write_atomically(&base_path, &seed)?;
                seed
            }
        };
        let shared = read_optional(sync_path)?;
        let base = confirmed_base(base, shared.as_deref());
        let update = self
            .shared_file_update(Some(&base), shared.as_deref())
            .ok_or_else(|| invalid_config(sync_path))?;
        if shared.as_deref() != Some(update.as_str()) {
            write_atomically(sync_path, &update)?;
        }
        write_atomically(&base_path, &self.to_json_pretty()?)
    }

    pub fn pull_from_sync_file(
        &self,
        local_path: &Path,
        sync_path: &Path,
    ) -> io::Result<Option<Self>> {
        if sync_path == local_path {
            return Ok(None);
        }
        let _lock = ConfigLock::acquire(local_path);
        let Some(raw) = read_optional(sync_path)?.filter(|raw| !raw.trim().is_empty()) else {
            return Ok(None);
        };
        let (mut shared, _) = Self::load_json(&raw).ok_or_else(|| invalid_config(sync_path))?;
        shared.sync_config_path.clone_from(&self.sync_config_path);

        let base_path = sync_base_path(local_path);
        let stored_base = read_optional(&base_path)?;
        let base = stored_base.clone().map(|base| confirmed_base(base, Some(&raw))).filter(|base| {
            Self::load_json(base).is_some_and(|(config, _)| {
                config.sync_config_path.trim() == self.sync_config_path.trim()
            })
        });
        let mut merged = if base.is_some() {
            self.shared_file_update(base.as_deref(), Some(&raw))
                .and_then(|merged| Self::load_json(&merged))
                .map(|(config, _)| config)
                .ok_or_else(|| invalid_config(sync_path))?
        } else {
            let local_time = match fs::metadata(local_path) {
                Ok(metadata) => Some(metadata.modified()?),
                Err(err) if err.kind() == io::ErrorKind::NotFound => None,
                Err(err) => return Err(err),
            };
            if Some(fs::metadata(sync_path)?.modified()?) <= local_time {
                return Ok(None);
            }
            let mut merged = shared.clone();
            merged.keep_user_data_from(self);
            merged
        };
        merged.keep_machine_settings_from(self);

        let changed = merged != *self;
        if changed {
            write_atomically(local_path, &merged.to_json_pretty()?)?;
        }
        let next_base = shared.to_json_pretty()?;
        if stored_base.as_deref() != Some(next_base.as_str()) {
            write_atomically(&base_path, &next_base)?;
        }
        Ok(changed.then_some(merged))
    }
}

fn invalid_config(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{} is not an MS Key configuration", path.display()),
    )
}

fn unconfirmed_base(previous_local: &str) -> io::Result<String> {
    let base = Config::load_json(previous_local).map(|(config, _)| config).unwrap_or_default();
    let mut base = serde_json::to_value(base)?;
    base[UNCONFIRMED_BASE] = true.into();
    Ok(serde_json::to_string_pretty(&base)?)
}

fn confirmed_base(base: String, shared: Option<&str>) -> String {
    let Ok(mut value) = serde_json::from_str::<Value>(&base) else {
        return base;
    };
    if value[UNCONFIRMED_BASE] != true {
        return base;
    }
    let shared = shared
        .and_then(Config::load_json)
        .and_then(|(config, _)| serde_json::to_value(config).ok())
        .unwrap_or_default();
    for list in &KEYED_LISTS {
        let known: Vec<String> =
            shared[list.name].as_array().into_iter().flatten().map(list.key).collect();
        if let Some(items) = value[list.name].as_array_mut() {
            items.retain(|item| known.contains(&(list.key)(item)));
        }
    }
    value.to_string()
}

fn read_optional(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(raw) => Ok(Some(raw)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn write_atomically(path: &Path, body: &str) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let mut staged = path.as_os_str().to_owned();
    staged.push(format!(".{}.tmp", std::process::id()));
    let staged = PathBuf::from(staged);
    let Ok(mut file) = File::create(&staged) else {
        return fs::write(path, body);
    };
    let written = file.write_all(body.as_bytes()).and_then(|()| file.sync_all());
    drop(file);
    let replaced = written.and_then(|()| {
        fs::rename(&staged, path).or_else(|_| fs::write(path, body))
    });
    if staged.exists() {
        let _ = fs::remove_file(&staged);
    }
    replaced
}

fn is_readable(name: &str, value: &Value) -> bool {
    let field = Map::from_iter([(name.to_string(), value.clone())]);
    serde_json::from_value::<Config>(Value::Object(field)).is_ok()
}

fn item_text(item: &Value) -> &str {
    item.as_str().unwrap_or_default().trim()
}

fn with_defaults<T: DeserializeOwned + Serialize>(item: &Value) -> Option<Value> {
    let item: T = serde_json::from_value(item.clone()).ok()?;
    serde_json::to_value(item).ok()
}

fn merge_list(theirs: &mut Value, before: Option<&Value>, ours: &Value, list: &KeyedList) {
    let (Some(theirs), Some(ours)) = (theirs.as_array_mut(), ours.as_array()) else {
        return;
    };
    let before = before.and_then(Value::as_array);
    let find = |items: &[Value], wanted: &str| {
        items.iter().position(|item| (list.key)(item) == wanted)
    };
    for old in before.into_iter().flatten() {
        let wanted = (list.key)(old);
        if find(ours, &wanted).is_none() {
            theirs.retain(|item| item != old && (list.normalize)(item).as_ref() != Some(old));
        }
    }
    for item in ours {
        let wanted = (list.key)(item);
        let unchanged = before.is_some_and(|before| before.contains(item));
        match find(theirs, &wanted) {
            _ if unchanged => {}
            Some(index) if before.is_some() => theirs[index] = item.clone(),
            Some(_) => {}
            None => theirs.push(item.clone()),
        }
    }
}

pub(crate) fn macro_enabled_by_default() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(shortcut: &str, expansion: &str) -> MacroEntry {
        MacroEntry { shortcut: shortcut.into(), expansion: expansion.into(), enabled: true }
    }

    fn with_macros(items: &[(&str, &str)]) -> Config {
        Config {
            macros: items.iter().map(|(s, e)| entry(s, e)).collect(),
            sync_config_path: "shared.json".into(),
            ..Config::default()
        }
    }

    fn json(config: &Config) -> String {
        config.to_json_pretty().unwrap()
    }

    fn shortcuts(raw: &str) -> Vec<String> {
        Config::from_json_str(raw).unwrap().macros.into_iter().map(|m| m.shortcut).collect()
    }

    #[test]
    fn an_unknown_value_loses_only_its_own_field() {
        let raw = r#"{"input_method":"FutureMethod","modern_tone":false,
            "macros":[{"shortcut":"vn","expansion":"Việt Nam"},{"shortcut":5}],
            "user_dict_words":["deskflow"]}"#;
        let (config, lossy) = Config::load_json(raw).unwrap();
        assert!(lossy);
        assert_eq!(config.input_method, crate::config::InputMethod::Telex);
        assert!(!config.modern_tone);
        assert_eq!(config.macros, vec![entry("vn", "Việt Nam")]);
        assert_eq!(config.user_dict_words, vec!["deskflow"]);
    }

    #[test]
    fn a_byte_order_mark_is_accepted_and_broken_json_is_reported() {
        let raw = format!("\u{FEFF}{}", json(&with_macros(&[("vn", "Việt Nam")])));
        let (config, lossy) = Config::load_json(&raw).unwrap();
        assert!(!lossy);
        assert_eq!(config.macros.len(), 1);
        assert!(Config::load_json("{\"macros\":[").is_none());
        assert!(Config::load_json("[]").is_none());
    }

    #[test]
    fn user_data_survives_a_reset_without_duplicates() {
        let mut previous = with_macros(&[("vn", "Việt Nam"), ("hn", "Hà Nội")]);
        previous.user_dict_words = vec!["deskflow".into()];
        previous.save_current_as_profile("Riêng");
        let mut fresh = with_macros(&[("VN", "mới")]);
        fresh.keep_user_data_from(&previous);
        assert_eq!(fresh.macros, vec![entry("VN", "mới"), entry("hn", "Hà Nội")]);
        assert_eq!(fresh.user_dict_words, previous.user_dict_words);
        assert_eq!(fresh.profiles, previous.profiles);
    }

    #[test]
    fn pointing_at_an_existing_sync_file_keeps_both_sides() {
        let mut local = with_macros(&[("hn", "Hà Nội"), ("vn", "local")]);
        let previous = json(&Config { sync_config_path: String::new(), ..local.clone() });
        local.modern_tone = false;
        let shared = json(&with_macros(&[("vn", "shared")]));
        let out = local.sync_file_update(Some(&previous), Some(&shared)).unwrap();
        let merged = Config::from_json_str(&out).unwrap();
        assert_eq!(merged.macros, vec![entry("vn", "shared"), entry("hn", "Hà Nội")]);
        assert!(merged.modern_tone);
    }

    #[test]
    fn a_stale_machine_only_writes_what_it_changed() {
        let base = with_macros(&[("vn", "Việt Nam"), ("old", "x")]);
        let mut shared = with_macros(&[("vn", "Việt Nam"), ("old", "x"), ("hn", "Hà Nội")]);
        shared.modern_tone = false;
        let mut stale = base.clone();
        stale.vietnamese_enabled = false;
        let out = stale.sync_file_update(Some(&json(&base)), Some(&json(&shared))).unwrap();
        let merged = Config::from_json_str(&out).unwrap();
        assert_eq!(shortcuts(&out), ["vn", "old", "hn"]);
        assert!(!merged.modern_tone);
        assert!(!merged.vietnamese_enabled);

        stale.macros.remove(1);
        stale.macros[0].expansion = "VN".into();
        let out = stale.sync_file_update(Some(&json(&base)), Some(&json(&shared))).unwrap();
        assert_eq!(shortcuts(&out), ["vn", "hn"]);
        assert_eq!(Config::from_json_str(&out).unwrap().macros[0].expansion, "VN");

        let again = stale.sync_file_update(Some(&json(&stale)), Some(&out)).unwrap();
        assert_eq!(shortcuts(&again), ["vn", "hn"]);
    }

    #[test]
    fn unreadable_sync_files_are_left_alone_and_newer_fields_survive() {
        let ours = with_macros(&[]);
        assert!(ours.sync_file_update(None, Some("not json")).is_none());
        assert_eq!(ours.sync_file_update(None, None), ours.sync_file_update(None, Some(" \n")));
        let out = ours
            .sync_file_update(None, Some(r#"{"future_option":7,"theme":"Sepia"}"#))
            .unwrap();
        let value: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["future_option"], 7);
        assert_eq!(value["theme"], "Sepia");
    }
}
