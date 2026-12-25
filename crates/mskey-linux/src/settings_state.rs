use std::path::PathBuf;

use mskey_core::update::{ReleaseInfo, is_newer_version};
use mskey_core::{Config, HotkeyAction, HotkeyCombo, MacroEntry, ThemeMode};

use crate::config_store::{effective_mtime_at, load_config_and_mtime_at, load_readable_config_at, save_change_at};
use crate::keyval::format_hotkey_linux;
use crate::linux_extra::{merge_config_changes, refused_shortcut_message, store_macro};
use crate::settings_model::{Choice, Page, System, Toggle, apply_choice, set_hotkey};
use crate::settings_pages::{GroupView, UpdateView, ViewInput, shown_groups};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct SettingsState {
    pub path: PathBuf,
    pub cfg: Config,
    pub seen_mtime: u128,
    pub unsaved_base: Option<Config>,
    pub save_error: Option<String>,
    pub page: Page,
    pub query: String,
    pub removed_macros: Vec<(usize, MacroEntry)>,
    pub update: UpdateView,
    pub system: System,
}

pub fn keep_preset_if_taken(base: &Config, edited: &mut Config) -> Option<String> {
    if edited.switch_preset == base.switch_preset {
        return None;
    }
    let shown = edited.switch_preset_combo(edited.switch_preset).map(format_hotkey_linux).unwrap_or_default();
    let reason = edited.switch_preset_refusal(edited.switch_preset, &shown)?;
    edited.switch_preset = base.switch_preset;
    Some(reason)
}

pub fn restored_defaults(base: &Config) -> Config {
    let mut edited = Config { sync_config_path: base.sync_config_path.clone(), ..Config::default() };
    edited.keep_user_data_from(base);
    edited
}

const CHECK_UPDATE: &str = "Kiểm tra bản mới";

pub fn checking_view() -> UpdateView {
    UpdateView { status: "Đang kiểm tra…".to_string(), button: CHECK_UPDATE.to_string(), enabled: false }
}

pub fn checked_view(current: &str, result: &Result<ReleaseInfo, String>) -> UpdateView {
    let (status, button) = match result {
        Ok(info) if is_newer_version(current, &info.version) => {
            (format!("Có bản {}", info.version), format!("Cài bản {}", info.version))
        }
        Ok(_) => ("Đang dùng bản mới nhất".to_string(), CHECK_UPDATE.to_string()),
        Err(err) => (format!("Không kiểm tra được: {err}"), CHECK_UPDATE.to_string()),
    };
    UpdateView { status, button, enabled: true }
}

pub fn window_size(scale: f64, work_area: Option<(i32, i32)>) -> ((i32, i32), (i32, i32)) {
    let at = |length: f64| (length * scale).round() as i32;
    let (area_width, area_height) = work_area.unwrap_or((i32::MAX, i32::MAX));
    let minimum = (at(640.0).min(area_width), at(480.0).min(area_height));
    let size = (at(720.0).min(area_width).max(minimum.0), at(640.0).min(area_height).max(minimum.1));
    (size, minimum)
}

pub fn dialog_size(width: i32, height: i32, scale: f64, work_area: Option<(i32, i32)>) -> (i32, i32) {
    let (area_width, area_height) = work_area.unwrap_or((i32::MAX, i32::MAX));
    let at = |length: i32, limit: i32| match length {
        length if length <= 0 => -1,
        length => ((f64::from(length) * scale).round() as i32).min(limit),
    };
    (at(width, area_width), at(height, area_height))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MacroAdd {
    Refused { field: usize, reason: String },
    Replaces { shortcut: String, current: String },
    Adds,
}

pub fn macro_add_plan(macros: &[MacroEntry], shortcut: &str, expansion: &str) -> MacroAdd {
    let shortcut = shortcut.trim();
    if shortcut.is_empty() {
        return MacroAdd::Refused { field: 0, reason: "Hãy nhập từ viết tắt.".to_string() };
    }
    if expansion.is_empty() {
        return MacroAdd::Refused { field: 1, reason: "Hãy nhập nội dung thay thế.".to_string() };
    }
    if let Some(index) = MacroEntry::find_typed(macros, shortcut, |_| true) {
        let found = &macros[index];
        return MacroAdd::Replaces { shortcut: found.shortcut.clone(), current: found.expansion.clone() };
    }
    match store_macro(&mut Vec::new(), shortcut, String::new()) {
        Ok(()) => MacroAdd::Adds,
        Err(ch) => MacroAdd::Refused { field: 0, reason: refused_shortcut_message(ch) },
    }
}

pub fn profile_to_update(cfg: &Config) -> String {
    let active = cfg.active_profile.trim();
    let is_custom = cfg.profiles.iter().any(|profile| profile.name.trim().eq_ignore_ascii_case(active));
    if is_custom { active.to_string() } else { String::new() }
}

impl SettingsState {
    pub fn new(path: PathBuf, cfg: Config, seen_mtime: u128, system: System) -> Self {
        Self {
            path,
            cfg,
            seen_mtime,
            unsaved_base: None,
            save_error: None,
            page: Page::Typing,
            query: String::new(),
            removed_macros: Vec::new(),
            update: UpdateView::default(),
            system,
        }
    }

    pub fn load(path: PathBuf, system: System) -> Self {
        let (cfg, seen_mtime) = load_config_and_mtime_at(&path);
        Self::new(path, cfg, seen_mtime, system)
    }

    pub fn commit(&mut self, base: &Config, edited: &Config) -> Config {
        if edited == base && self.unsaved_base.is_none() {
            return self.cfg.clone();
        }
        self.store(base, edited)
    }

    fn store(&mut self, base: &Config, edited: &Config) -> Config {
        let merge_base = self.unsaved_base.clone().unwrap_or_else(|| base.clone());
        let shown = self.cfg.clone();
        let saved = save_change_at(&self.path, self.seen_mtime, &shown, |latest| {
            *latest = merge_config_changes(&merge_base, edited, latest);
        });
        self.cfg = saved.config;
        self.seen_mtime = saved.seen_mtime;
        if saved.is_stored {
            self.unsaved_base = None;
            self.save_error = None;
        } else {
            self.unsaved_base.get_or_insert(merge_base);
            self.save_error = Some(format!(
                "Không đọc hoặc ghi được {}. Kiểm tra quyền truy cập và dung lượng ổ đĩa.",
                self.path.display()
            ));
        }
        shown
    }

    pub fn edit(&mut self, change: impl FnOnce(&mut Config)) -> Config {
        let base = self.cfg.clone();
        let mut edited = base.clone();
        change(&mut edited);
        self.commit(&base, &edited)
    }

    pub fn retry_save(&mut self) -> bool {
        let shown = self.cfg.clone();
        self.store(&shown, &shown);
        self.save_error.is_none()
    }

    pub fn has_unsaved_changes(&self) -> bool {
        self.unsaved_base.is_some()
    }

    pub fn close_blocker(&mut self) -> Option<String> {
        if !self.has_unsaved_changes() || self.retry_save() {
            return None;
        }
        self.save_error.clone()
    }

    pub fn reload(&mut self) -> Option<Config> {
        let now = effective_mtime_at(&self.path, &self.cfg);
        if now == self.seen_mtime {
            return None;
        }
        let latest = load_readable_config_at(&self.path)?;
        self.seen_mtime = now;
        let next = match self.unsaved_base.replace(latest.clone()) {
            Some(base) => merge_config_changes(&base, &self.cfg, &latest),
            None => {
                self.unsaved_base = None;
                latest
            }
        };
        if next == self.cfg {
            return None;
        }
        Some(std::mem::replace(&mut self.cfg, next))
    }

    pub fn set_toggle(&mut self, toggle: Toggle, on: bool) -> Config {
        self.edit(|cfg| toggle.set(cfg, on))
    }

    pub fn choose(&mut self, choice: Choice, index: usize) -> Result<Config, String> {
        let base = self.cfg.clone();
        let mut edited = base.clone();
        if !apply_choice(choice, index, &mut edited, self.system) {
            return Ok(base);
        }
        if let Some(reason) = keep_preset_if_taken(&base, &mut edited) {
            return Err(reason);
        }
        Ok(self.commit(&base, &edited))
    }

    pub fn set_hotkey(&mut self, action: HotkeyAction, combo: HotkeyCombo) -> Result<Config, String> {
        if let Some(reason) = self.cfg.hotkey_refusal(action, combo, &format_hotkey_linux(combo)) {
            return Err(reason);
        }
        Ok(self.edit(|cfg| set_hotkey(cfg, action, combo)))
    }

    pub fn toggle_mode(&mut self) -> Config {
        self.edit(|cfg| cfg.vietnamese_enabled = !cfg.vietnamese_enabled)
    }

    pub fn set_dark(&mut self, dark: bool) -> Config {
        self.edit(|cfg| cfg.theme = if dark { ThemeMode::Dark } else { ThemeMode::Light })
    }

    pub fn delete_macro(&mut self, index: usize) -> bool {
        if index >= self.cfg.macros.len() {
            return false;
        }
        let removed = self.cfg.macros[index].clone();
        self.edit(|cfg| {
            cfg.macros.remove(index);
        });
        self.removed_macros.push((index, removed));
        true
    }

    pub fn undo_macro(&mut self) -> bool {
        let Some((index, entry)) = self.removed_macros.pop() else {
            return false;
        };
        self.edit(|cfg| {
            let known = MacroEntry::key(&entry.shortcut);
            if !cfg.macros.iter().any(|item| MacroEntry::key(&item.shortcut) == known) {
                cfg.macros.insert(index.min(cfg.macros.len()), entry);
            }
        });
        true
    }

    pub fn delete_profile(&mut self) -> Config {
        self.edit(|cfg| {
            let active = cfg.active_profile.trim().to_string();
            cfg.profiles.retain(|profile| !profile.name.trim().eq_ignore_ascii_case(&active));
            cfg.active_profile = Config::builtin_profile_names()[0].to_string();
        })
    }

    pub fn save_profile(&mut self, name: &str) -> Config {
        self.edit(|cfg| cfg.save_current_as_profile(name))
    }

    pub fn restore_defaults(&mut self) -> Config {
        let base = self.cfg.clone();
        let edited = restored_defaults(&base);
        self.commit(&base, &edited)
    }

    pub fn clear_sync(&mut self) -> Config {
        self.edit(|cfg| cfg.sync_config_path.clear())
    }

    pub fn go(&mut self, page: Page) {
        self.page = page;
        self.query.clear();
        self.removed_macros.clear();
    }

    pub fn set_query(&mut self, query: &str) {
        if query.trim().is_empty() != self.query.trim().is_empty() {
            self.removed_macros.clear();
        }
        self.query = query.to_string();
    }

    pub fn is_searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    pub fn selected_page(&self) -> Option<Page> {
        (!self.is_searching()).then_some(self.page)
    }

    pub fn view(&self) -> Vec<GroupView> {
        let input = ViewInput {
            cfg: &self.cfg,
            system: self.system,
            version: VERSION,
            update: &self.update,
            removed_macro: self.removed_macros.last().map(|(_, entry)| entry.shortcut.as_str()),
            save_error: self.save_error.as_deref(),
        };
        shown_groups(self.page, &self.query, &input)
    }
}
