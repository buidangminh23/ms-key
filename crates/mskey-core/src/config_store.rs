use serde_json::{Map, Value};

use crate::config::Config;

const KEYED_LISTS: [(&str, Option<&str>); 3] = [
    ("macros", Some("shortcut")),
    ("user_dict_words", None),
    ("profiles", Some("name")),
];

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
        let known: Vec<String> = self.macros.iter().map(|m| m.shortcut.to_lowercase()).collect();
        self.macros.extend(
            previous
                .macros
                .iter()
                .filter(|m| !known.contains(&m.shortcut.to_lowercase()))
                .cloned(),
        );
        for word in &previous.user_dict_words {
            if !crate::dict::is_user_word(word, &self.user_dict_words) {
                self.user_dict_words.push(word.clone());
            }
        }
        let known: Vec<String> = self.profiles.iter().map(|p| p.name.to_lowercase()).collect();
        self.profiles.extend(
            previous
                .profiles
                .iter()
                .filter(|p| !known.contains(&p.name.to_lowercase()))
                .cloned(),
        );
    }

    pub fn sync_file_update(
        &self,
        previous_local: Option<&str>,
        sync_file: Option<&str>,
    ) -> Option<String> {
        let ours = serde_json::to_value(self).ok()?;
        let Some(raw) = sync_file.filter(|raw| !raw.trim().is_empty()) else {
            return serde_json::to_string_pretty(&ours).ok();
        };
        Self::load_json(raw)?;
        let mut merged: Value =
            serde_json::from_str(raw.strip_prefix('\u{FEFF}').unwrap_or(raw)).ok()?;
        let base = previous_local
            .and_then(Self::load_json)
            .map(|(config, _)| config)
            .filter(|config| config.sync_config_path.trim() == self.sync_config_path.trim())
            .and_then(|config| serde_json::to_value(config).ok());
        let target = merged.as_object_mut()?;
        for (name, value) in ours.as_object()? {
            let before = base.as_ref().map(|base| &base[name]);
            if let Some((_, key)) = KEYED_LISTS.iter().find(|(list, _)| list == name) {
                let theirs = target.entry(name.clone()).or_insert_with(|| Value::Array(Vec::new()));
                merge_list(theirs, before, value, *key);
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
}

fn is_readable(name: &str, value: &Value) -> bool {
    let field = Map::from_iter([(name.to_string(), value.clone())]);
    serde_json::from_value::<Config>(Value::Object(field)).is_ok()
}

fn item_key(item: &Value, key: Option<&str>) -> String {
    key.map_or(item, |key| &item[key])
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_lowercase()
}

fn merge_list(theirs: &mut Value, before: Option<&Value>, ours: &Value, key: Option<&str>) {
    let (Some(theirs), Some(ours)) = (theirs.as_array_mut(), ours.as_array()) else {
        return;
    };
    let before = before.and_then(Value::as_array);
    let find = |list: &[Value], wanted: &str| {
        list.iter().position(|item| item_key(item, key) == wanted)
    };
    for old in before.into_iter().flatten() {
        let wanted = item_key(old, key);
        if find(ours, &wanted).is_none() {
            theirs.retain(|item| item != old);
        }
    }
    for item in ours {
        let wanted = item_key(item, key);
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
    use crate::config::MacroEntry;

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
