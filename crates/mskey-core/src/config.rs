use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum InputMethod {
    #[default]
    Telex,
    Vni,
    Viqr,
    SimpleTelex,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Charset {
    #[default]
    Unicode,
    Tcvn3,
    VniWindows,
    UnicodeComposite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Mechanism {
    #[default]
    KeyboardHook,
    CompatibleHook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SwitchPreset {
    #[default]
    CtrlShift,
    AltZ,
    CtrlSpace,
    ShiftShift,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyCombo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win_cmd: bool,
    pub key_code: u32,
}

impl Default for HotkeyCombo {
    fn default() -> Self {
        Self::DEFAULT_CLIPBOARD_CONVERT
    }
}

impl HotkeyCombo {
    pub const DEFAULT_CUSTOM_SWITCH: Self = Self {
        ctrl: true,
        alt: true,
        shift: false,
        win_cmd: false,
        key_code: 0x56,
    };

    pub const DEFAULT_CLIPBOARD_CONVERT: Self = Self {
        ctrl: true,
        alt: false,
        shift: true,
        win_cmd: false,
        key_code: 0x75,
    };

    pub const DEFAULT_CONVERT_SELECTION: Self = Self {
        key_code: 0x76,
        ..Self::DEFAULT_CLIPBOARD_CONVERT
    };

    pub const DEFAULT_UNDO_LAST_WORD: Self = Self {
        key_code: 0x5A,
        ..Self::DEFAULT_CLIPBOARD_CONVERT
    };

    pub const ALT_Z: Self = Self {
        ctrl: false,
        alt: true,
        shift: false,
        win_cmd: false,
        key_code: 0x5A,
    };

    pub const CTRL_SPACE: Self = Self {
        ctrl: true,
        alt: false,
        shift: false,
        win_cmd: false,
        key_code: 0x20,
    };

    const UNSET: Self = Self {
        ctrl: false,
        alt: false,
        shift: false,
        win_cmd: false,
        key_code: 0,
    };

    fn blocks_a_typing_key(self) -> bool {
        let is_function_key = (0x70..=0x87).contains(&self.key_code);
        self.key_code != 0 && !(self.ctrl || self.alt || self.win_cmd || is_function_key)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    SwitchLanguage,
    ClipboardConvert,
    ConvertSelection,
    UndoLastWord,
}

impl HotkeyAction {
    pub const ALL: [Self; 4] = [
        Self::SwitchLanguage,
        Self::ClipboardConvert,
        Self::ConvertSelection,
        Self::UndoLastWord,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SwitchLanguage => "Chuyển Việt/Anh",
            Self::ClipboardConvert => "Chuyển mã",
            Self::ConvertSelection => "Chuyển đổi vùng chọn",
            Self::UndoLastWord => "Hoàn tác từ vừa gõ",
        }
    }

    fn default_combo(self) -> HotkeyCombo {
        match self {
            Self::SwitchLanguage => HotkeyCombo::DEFAULT_CUSTOM_SWITCH,
            Self::ClipboardConvert => HotkeyCombo::DEFAULT_CLIPBOARD_CONVERT,
            Self::ConvertSelection => HotkeyCombo::DEFAULT_CONVERT_SELECTION,
            Self::UndoLastWord => HotkeyCombo::DEFAULT_UNDO_LAST_WORD,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum HoldEnglishKey {
    #[default]
    None,
    RightShift,
    LeftShift,
    RightAlt,
    RightCtrl,
    CapsLock,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigProfile {
    pub name: String,
    pub modern_tone: bool,
    pub free_tone: bool,
    pub allow_fjwz: bool,
    pub auto_capitalize_sentence: bool,
    pub spelling_check: bool,
    pub auto_restore_wrong_word: bool,
    pub smart_code_bypass: bool,
    pub macro_enabled: bool,
    pub macro_when_english: bool,
    pub macro_trigger_tab_only: bool,
    pub quick_w_to_u_horn: bool,
    pub quick_brackets: bool,
    pub quick_telex: bool,
    pub quick_start_consonant: bool,
    pub quick_end_consonant: bool,
}

impl Default for ConfigProfile {
    fn default() -> Self {
        Self {
            name: "Mặc định".to_string(),
            modern_tone: true,
            free_tone: true,
            allow_fjwz: true,
            auto_capitalize_sentence: false,
            spelling_check: true,
            auto_restore_wrong_word: true,
            smart_code_bypass: true,
            macro_enabled: true,
            macro_when_english: false,
            macro_trigger_tab_only: false,
            quick_w_to_u_horn: true,
            quick_brackets: true,
            quick_telex: false,
            quick_start_consonant: false,
            quick_end_consonant: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroEntry {
    pub shortcut: String,
    pub expansion: String,
    #[serde(default = "crate::config_store::macro_enabled_by_default")]
    pub enabled: bool,
}

impl MacroEntry {
    pub fn key(shortcut: &str) -> String {
        shortcut.trim().to_ascii_lowercase()
    }

    pub fn find_typed(
        macros: &[Self],
        typed: &str,
        accept: impl Fn(&Self) -> bool,
    ) -> Option<usize> {
        let exact = macros.iter().position(|m| m.shortcut == typed && accept(m));
        exact.or_else(|| {
            let folded = typed.to_lowercase();
            macros.iter().position(|m| m.shortcut.to_lowercase() == folded && accept(m))
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomKeyMap {
    pub acute: char,
    pub grave: char,
    pub hook: char,
    pub tilde: char,
    pub dot: char,
    pub remove_tone: char,
    pub circumflex_a: char,
    pub circumflex_e: char,
    pub circumflex_o: char,
    pub horn_o: char,
    pub horn_u: char,
    pub breve_a: char,
    pub d_stroke: char,
    pub quick_u_horn: char,
    pub quick_o_horn_key: char,
    pub quick_u_horn_key: char,
}

impl Default for CustomKeyMap {
    fn default() -> Self {
        Self {
            acute: 's',
            grave: 'f',
            hook: 'r',
            tilde: 'x',
            dot: 'j',
            remove_tone: 'z',
            circumflex_a: 'a',
            circumflex_e: 'e',
            circumflex_o: 'o',
            horn_o: 'w',
            horn_u: 'w',
            breve_a: 'w',
            d_stroke: 'd',
            quick_u_horn: 'w',
            quick_o_horn_key: '[',
            quick_u_horn_key: ']',
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub vietnamese_enabled: bool,
    pub charset: Charset,
    pub input_method: InputMethod,
    pub mechanism: Mechanism,
    pub modern_tone: bool,
    pub free_tone: bool,
    pub allow_fjwz: bool,
    pub auto_capitalize_sentence: bool,
    pub use_clipboard_send: bool,
    pub standard_key_send: bool,
    pub spelling_check: bool,
    pub auto_restore_wrong_word: bool,
    pub disable_on_non_us_layout: bool,
    pub fix_browser_suggest_1: bool,
    pub fix_browser_suggest_2: bool,
    pub macro_enabled: bool,
    pub macro_when_english: bool,
    pub quick_w_to_u_horn: bool,
    pub quick_brackets: bool,
    pub quick_telex: bool,
    pub quick_start_consonant: bool,
    pub quick_end_consonant: bool,
    pub esc_restore: bool,
    pub switch_preset: SwitchPreset,
    pub custom_switch_hotkey: HotkeyCombo,
    pub clipboard_convert_hotkey: HotkeyCombo,
    pub beep_on_switch: bool,
    pub show_switch_osd: bool,
    pub paste_via_shift_insert: bool,
    pub send_delay_ms: u8,
    pub auto_start: bool,
    pub run_as_admin: bool,
    pub show_on_startup: bool,
    pub theme: ThemeMode,
    pub macros: Vec<MacroEntry>,
    pub user_dict_words: Vec<String>,
    pub custom_keymap: CustomKeyMap,
    pub smart_code_bypass: bool,
    pub macro_trigger_tab_only: bool,
    pub hold_english_key: HoldEnglishKey,
    pub quick_capslock_switch: bool,
    pub undo_last_word_hotkey: HotkeyCombo,
    pub convert_selection_hotkey: HotkeyCombo,
    pub show_caret_osd: bool,
    pub reedit_surrounding_word: bool,
    pub check_updates_on_start: bool,
    pub active_profile: String,
    pub profiles: Vec<ConfigProfile>,
    pub sync_config_path: String,
    #[serde(default)]
    pub config_version: u32,
}

pub const CONFIG_VERSION: u32 = 1;

impl Default for Config {
    fn default() -> Self {
        Self {
            vietnamese_enabled: true,
            charset: Charset::Unicode,
            input_method: InputMethod::Telex,
            mechanism: Mechanism::KeyboardHook,
            modern_tone: true,
            free_tone: true,
            allow_fjwz: true,
            auto_capitalize_sentence: false,
            use_clipboard_send: false,
            standard_key_send: false,
            spelling_check: true,
            auto_restore_wrong_word: true,
            disable_on_non_us_layout: true,
            fix_browser_suggest_1: true,
            fix_browser_suggest_2: false,
            macro_enabled: true,
            macro_when_english: false,
            quick_w_to_u_horn: true,
            quick_brackets: true,
            quick_telex: false,
            quick_start_consonant: false,
            quick_end_consonant: false,
            esc_restore: true,
            switch_preset: SwitchPreset::CtrlShift,
            custom_switch_hotkey: HotkeyCombo::DEFAULT_CUSTOM_SWITCH,
            clipboard_convert_hotkey: HotkeyCombo::DEFAULT_CLIPBOARD_CONVERT,
            beep_on_switch: false,
            show_switch_osd: false,
            paste_via_shift_insert: false,
            send_delay_ms: 2,
            auto_start: true,
            run_as_admin: false,
            show_on_startup: false,
            theme: ThemeMode::System,
            macros: Vec::new(),
            user_dict_words: Vec::new(),
            custom_keymap: CustomKeyMap::default(),
            smart_code_bypass: true,
            macro_trigger_tab_only: false,
            hold_english_key: HoldEnglishKey::None,
            quick_capslock_switch: false,
            undo_last_word_hotkey: HotkeyCombo::DEFAULT_UNDO_LAST_WORD,
            convert_selection_hotkey: HotkeyCombo::DEFAULT_CONVERT_SELECTION,
            show_caret_osd: false,
            reedit_surrounding_word: true,
            check_updates_on_start: false,
            active_profile: "Mặc định".to_string(),
            profiles: Vec::new(),
            sync_config_path: String::new(),
            config_version: CONFIG_VERSION,
        }
    }
}

impl Config {
    pub fn from_json_str(raw: &str) -> Result<Self, serde_json::Error> {
        let mut cfg: Self = serde_json::from_str(raw)?;
        cfg.migrate();
        Ok(cfg)
    }

    pub fn migrate(&mut self) {
        if self.config_version < 1 {
            self.show_switch_osd = false;
            self.show_caret_osd = false;
        }
        for action in HotkeyAction::ALL {
            if !self.stored_hotkey(action).blocks_a_typing_key() {
                continue;
            }
            let mut repaired = action.default_combo();
            if self.hotkey_conflict(action, repaired).is_some() {
                repaired = HotkeyCombo::UNSET;
            }
            *self.stored_hotkey_mut(action) = repaired;
        }
        if self.switch_preset != SwitchPreset::Custom
            && self.custom_switch_hotkey == HotkeyCombo::DEFAULT_CLIPBOARD_CONVERT
            && self.clipboard_convert_hotkey == HotkeyCombo::DEFAULT_CLIPBOARD_CONVERT
        {
            self.custom_switch_hotkey = HotkeyCombo::DEFAULT_CUSTOM_SWITCH;
        }
        self.config_version = self.config_version.max(CONFIG_VERSION);
    }

    fn stored_hotkey(&self, action: HotkeyAction) -> HotkeyCombo {
        match action {
            HotkeyAction::SwitchLanguage => self.custom_switch_hotkey,
            HotkeyAction::ClipboardConvert => self.clipboard_convert_hotkey,
            HotkeyAction::ConvertSelection => self.convert_selection_hotkey,
            HotkeyAction::UndoLastWord => self.undo_last_word_hotkey,
        }
    }

    fn stored_hotkey_mut(&mut self, action: HotkeyAction) -> &mut HotkeyCombo {
        match action {
            HotkeyAction::SwitchLanguage => &mut self.custom_switch_hotkey,
            HotkeyAction::ClipboardConvert => &mut self.clipboard_convert_hotkey,
            HotkeyAction::ConvertSelection => &mut self.convert_selection_hotkey,
            HotkeyAction::UndoLastWord => &mut self.undo_last_word_hotkey,
        }
    }

    pub fn hotkey_for(&self, action: HotkeyAction) -> Option<HotkeyCombo> {
        let combo = match action {
            HotkeyAction::SwitchLanguage => return self.switch_preset_combo(self.switch_preset),
            _ => self.stored_hotkey(action),
        };
        (combo.key_code != 0).then_some(combo)
    }

    pub fn switch_preset_combo(&self, preset: SwitchPreset) -> Option<HotkeyCombo> {
        let combo = match preset {
            SwitchPreset::Custom => self.custom_switch_hotkey,
            SwitchPreset::AltZ => HotkeyCombo::ALT_Z,
            SwitchPreset::CtrlSpace => HotkeyCombo::CTRL_SPACE,
            SwitchPreset::CtrlShift | SwitchPreset::ShiftShift => return None,
        };
        (combo.key_code != 0).then_some(combo)
    }

    pub fn switch_preset_conflict(&self, preset: SwitchPreset) -> Option<HotkeyAction> {
        let combo = self.switch_preset_combo(preset)?;
        self.hotkey_conflict(HotkeyAction::SwitchLanguage, combo)
    }

    pub fn switch_preset_refusal(&self, preset: SwitchPreset, shown: &str) -> Option<String> {
        let combo = self.switch_preset_combo(preset)?;
        self.hotkey_refusal(HotkeyAction::SwitchLanguage, combo, shown)
    }

    pub fn hotkey_conflict(&self, action: HotkeyAction, combo: HotkeyCombo) -> Option<HotkeyAction> {
        HotkeyAction::ALL
            .into_iter()
            .find(|other| *other != action && self.hotkey_for(*other) == Some(combo))
    }

    pub fn hotkey_refusal(
        &self,
        action: HotkeyAction,
        combo: HotkeyCombo,
        shown: &str,
    ) -> Option<String> {
        self.hotkey_conflict(action, combo).map(|owner| {
            let shown = match shown.trim() {
                "" => "này",
                shown => shown,
            };
            format!(
                "Tổ hợp {shown} đang được dùng cho “{}”. Hãy chọn tổ hợp khác.",
                owner.label()
            )
        })
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn builtin_profile_names() -> [&'static str; 3] {
        ["Mặc định", "Lập trình", "Soạn thảo"]
    }

    pub fn all_profile_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Self::builtin_profile_names()
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        for p in &self.profiles {
            if !p.name.trim().is_empty()
                && !names.iter().any(|n| n.eq_ignore_ascii_case(p.name.trim()))
            {
                names.push(p.name.trim().to_string());
            }
        }
        names
    }

    pub fn snapshot_profile(&self, name: &str) -> ConfigProfile {
        ConfigProfile {
            name: name.trim().to_string(),
            modern_tone: self.modern_tone,
            free_tone: self.free_tone,
            allow_fjwz: self.allow_fjwz,
            auto_capitalize_sentence: self.auto_capitalize_sentence,
            spelling_check: self.spelling_check,
            auto_restore_wrong_word: self.auto_restore_wrong_word,
            smart_code_bypass: self.smart_code_bypass,
            macro_enabled: self.macro_enabled,
            macro_when_english: self.macro_when_english,
            macro_trigger_tab_only: self.macro_trigger_tab_only,
            quick_w_to_u_horn: self.quick_w_to_u_horn,
            quick_brackets: self.quick_brackets,
            quick_telex: self.quick_telex,
            quick_start_consonant: self.quick_start_consonant,
            quick_end_consonant: self.quick_end_consonant,
        }
    }

    pub fn save_current_as_profile(&mut self, name: &str) {
        let clean = name.trim();
        if clean.is_empty() {
            return;
        }
        let snap = self.snapshot_profile(clean);
        if let Some(ex) = self
            .profiles
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(clean))
        {
            *ex = snap;
        } else {
            self.profiles.push(snap);
        }
        self.active_profile = clean.to_string();
    }

    pub fn apply_profile(&mut self, name: &str) -> bool {
        let clean = name.trim();
        let profile = if let Some(custom) = self
            .profiles
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(clean))
            .cloned()
        {
            custom
        } else if clean.eq_ignore_ascii_case("Lập trình") || clean.eq_ignore_ascii_case("coding") {
            ConfigProfile {
                name: "Lập trình".to_string(),
                auto_capitalize_sentence: false,
                smart_code_bypass: true,
                auto_restore_wrong_word: true,
                macro_when_english: true,
                macro_trigger_tab_only: true,
                quick_brackets: false,
                ..ConfigProfile::default()
            }
        } else if clean.eq_ignore_ascii_case("Soạn thảo") || clean.eq_ignore_ascii_case("writing") {
            ConfigProfile {
                name: "Soạn thảo".to_string(),
                auto_capitalize_sentence: true,
                smart_code_bypass: true,
                spelling_check: true,
                auto_restore_wrong_word: true,
                macro_trigger_tab_only: false,
                quick_brackets: true,
                ..ConfigProfile::default()
            }
        } else if clean.eq_ignore_ascii_case("Mặc định") || clean.eq_ignore_ascii_case("default") {
            ConfigProfile::default()
        } else {
            return false;
        };
        self.modern_tone = profile.modern_tone;
        self.free_tone = profile.free_tone;
        self.allow_fjwz = profile.allow_fjwz;
        self.auto_capitalize_sentence = profile.auto_capitalize_sentence;
        self.spelling_check = profile.spelling_check;
        self.auto_restore_wrong_word = profile.auto_restore_wrong_word;
        self.smart_code_bypass = profile.smart_code_bypass;
        self.macro_enabled = profile.macro_enabled;
        self.macro_when_english = profile.macro_when_english;
        self.macro_trigger_tab_only = profile.macro_trigger_tab_only;
        self.quick_w_to_u_horn = profile.quick_w_to_u_horn;
        self.quick_brackets = profile.quick_brackets;
        self.quick_telex = profile.quick_telex;
        self.quick_start_consonant = profile.quick_start_consonant;
        self.quick_end_consonant = profile.quick_end_consonant;
        self.active_profile = profile.name;
        true
    }

    pub fn format_user_dict_text(&self) -> String {
        let mut out = String::from("# MS Key User Dictionary\n");
        for w in &self.user_dict_words {
            let t = w.trim();
            if !t.is_empty() {
                out.push_str(t);
                out.push('\n');
            }
        }
        out
    }

    pub fn parse_user_dict_text(content: &str) -> Vec<String> {
        let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
        let mut words = Vec::new();
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if !words.iter().any(|w: &String| w.eq_ignore_ascii_case(line)) {
                words.push(line.to_string());
            }
        }
        words
    }

    pub fn import_evkey_tree(content: &str) -> Self {
        let mut config = Self::default();
        let mut section = "";
        let mut macro_lines = Vec::new();
        let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(name) = line.strip_suffix('{')
                && !name.contains([':', '='])
            {
                section = name.trim();
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim();
                continue;
            }
            if line == "}" {
                section = "";
                continue;
            }
            match section {
                "setting" => {
                    if let Some((k, v)) = line.split_once('=') {
                        apply_evkey_setting(&mut config, k.trim(), v.trim());
                    }
                }
                "macro" => macro_lines.push(line),
                _ => {}
            }
        }
        let uses_colons = macro_lines.iter().any(|line| proves_colon_format(line));
        config.macros = macro_lines
            .into_iter()
            .filter_map(|line| split_evkey_macro(line, uses_colons))
            .map(|(shortcut, expansion)| MacroEntry {
                shortcut: shortcut.trim().to_string(),
                expansion: expansion.replace("\\n", "\n"),
                enabled: true,
            })
            .collect();
        config
    }

    pub fn format_macro_text(&self) -> String {
        let mut out = format!("{MACRO_TEXT_ESCAPED_HEADER}\n");
        let escape_shortcuts = self.macros.iter().any(|m| shortcut_needs_escape(&m.shortcut));
        if escape_shortcuts {
            out.push_str(MACRO_TEXT_SHORTCUT_HEADER);
            out.push('\n');
        }
        for m in &self.macros {
            if !m.shortcut.is_empty() {
                if !m.enabled {
                    out.push_str(MACRO_TEXT_DISABLED_PREFIX);
                }
                if escape_shortcuts {
                    out.push_str(&escape_macro_shortcut(&m.shortcut));
                } else {
                    out.push_str(&m.shortcut);
                }
                out.push(':');
                out.push_str(&escape_macro_expansion(&m.expansion));
                out.push('\n');
            }
        }
        out
    }

    pub fn parse_macro_text(content: &str) -> Vec<MacroEntry> {
        let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
        let escaped = content
            .lines()
            .any(|line| line.trim() == MACRO_TEXT_ESCAPED_HEADER);
        let escaped_shortcuts = escaped
            && content
                .lines()
                .any(|line| line.trim() == MACRO_TEXT_SHORTCUT_HEADER);
        let mut entries = Vec::new();
        for raw_line in content.lines() {
            let line = raw_line.trim();
            let disabled = line
                .strip_prefix(MACRO_TEXT_DISABLED_PREFIX)
                .filter(|_| escaped);
            let enabled = disabled.is_none();
            let line = disabled.map_or(line, str::trim_start);
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let pair = if escaped_shortcuts {
                split_escaped_shortcut(line)
            } else {
                line.split_once(':')
            };
            if let Some((left, right)) = pair {
                let shortcut = if escaped_shortcuts {
                    unescape_macro_text(left.trim(), &[':', '#', ';'])
                } else {
                    left.trim().to_string()
                };
                let expansion = if escaped {
                    unescape_macro_text(right, &[])
                } else {
                    right.replace("\\n", "\n")
                };
                if !shortcut.is_empty() {
                    entries.push(MacroEntry {
                        shortcut,
                        expansion,
                        enabled,
                    });
                }
            }
        }
        entries
    }
}

const MACRO_TEXT_ESCAPED_HEADER: &str = "# MS Key Macros v2";
const MACRO_TEXT_SHORTCUT_HEADER: &str = "# MS Key escaped shortcuts";
const MACRO_TEXT_DISABLED_PREFIX: &str = "#off ";

fn proves_colon_format(line: &str) -> bool {
    line.split_once(':').is_some_and(|(shortcut, _)| {
        let before_equals = shortcut.split_once('=').map(|(left, _)| left);
        !shortcut.trim().is_empty()
            && before_equals.is_none_or(|left| !left.contains(char::is_alphanumeric))
    })
}

fn split_evkey_macro(line: &str, uses_colons: bool) -> Option<(&str, &str)> {
    let has_shortcut = |pair: &(&str, &str)| !pair.0.trim().is_empty();
    let by_colon = line.split_once(':').filter(has_shortcut);
    let by_equals = line.split_once('=').filter(has_shortcut);
    let colon_is_in_a_url = by_colon.is_some_and(|(shortcut, expansion)| {
        shortcut.contains('=') && expansion.starts_with("//")
    });
    if uses_colons && !colon_is_in_a_url {
        by_colon.or(by_equals)
    } else {
        by_equals.or(by_colon)
    }
}

fn shortcut_needs_escape(shortcut: &str) -> bool {
    shortcut.contains([':', '\n', '\r'])
        || shortcut.starts_with(['#', ';', '\u{FEFF}'])
        || shortcut.trim() != shortcut
}

fn escape_macro_shortcut(shortcut: &str) -> String {
    let escaped = escape_macro_expansion(shortcut).replace(':', "\\:");
    if escaped.starts_with(['#', ';']) {
        format!("\\{escaped}")
    } else if escaped.starts_with(|c: char| c.is_whitespace() || c == '\u{FEFF}') {
        format!("\\e{escaped}")
    } else {
        escaped
    }
}

fn split_escaped_shortcut(line: &str) -> Option<(&str, &str)> {
    let mut after_backslash = false;
    for (index, ch) in line.char_indices() {
        match ch {
            _ if after_backslash => after_backslash = false,
            '\\' => after_backslash = true,
            ':' => return Some((&line[..index], &line[index + 1..])),
            _ => {}
        }
    }
    None
}

fn escape_macro_expansion(expansion: &str) -> String {
    let mut out = String::with_capacity(expansion.len() + 2);
    for ch in expansion.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    if out.ends_with(char::is_whitespace) {
        out.push_str("\\e");
    }
    out
}

fn unescape_macro_text(text: &str, literals: &[char]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.peek() {
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('e') => {}
            Some(next) if literals.contains(next) => out.push(*next),
            _ => {
                out.push('\\');
                continue;
            }
        }
        chars.next();
    }
    out
}

fn apply_evkey_setting(config: &mut Config, key: &str, val: &str) {
    let flag = val == "1";
    match key {
        "Lang" => config.vietnamese_enabled = flag,
        "Type" => {
            config.input_method = match val {
                "1" => InputMethod::Telex,
                "2" => InputMethod::Vni,
                "3" => InputMethod::Viqr,
                "4" => InputMethod::SimpleTelex,
                "5" => InputMethod::Custom,
                _ => InputMethod::Telex,
            };
        }
        "Codec" => {
            config.charset = match val {
                "4" => Charset::Unicode,
                "2" => Charset::Tcvn3,
                "3" => Charset::VniWindows,
                "5" => Charset::UnicodeComposite,
                _ => Charset::Unicode,
            };
        }
        "SModern" => config.modern_tone = flag,
        "FMark" => config.free_tone = flag,
        "SConso" => config.allow_fjwz = flag,
        "AUpper" => config.auto_capitalize_sentence = flag,
        "UseSpCase" => config.use_clipboard_send = flag,
        "SInput" => config.standard_key_send = flag,
        "SCheck" => config.spelling_check = flag,
        "AResKey" => config.auto_restore_wrong_word = flag,
        "SBrowser" => config.fix_browser_suggest_1 = flag,
        "CSuggestion" => config.fix_browser_suggest_2 = flag,
        "EMacro" => config.macro_enabled = flag,
        "AMarcro" => config.macro_when_english = flag,
        "AutoStart" => config.auto_start = flag,
        "RAdmin" => config.run_as_admin = flag,
        "SGui" => config.show_on_startup = flag,
        "ThemeColor" => {
            config.theme = match val {
                "0" => ThemeMode::Light,
                "1" => ThemeMode::Dark,
                _ => ThemeMode::System,
            };
        }
        "QTelex" | "FastTelex" => config.quick_telex = flag,
        "SStartConsonant" => config.quick_start_consonant = flag,
        "SEndConsonant" => config.quick_end_consonant = flag,
        "Beep" => config.beep_on_switch = flag,
        "SwitchLangEN" => config.disable_on_non_us_layout = flag,
        "EscRestore" => config.esc_restore = flag,
        "QW" => config.quick_w_to_u_horn = flag,
        "QBracket" => config.quick_brackets = flag,
        "ShowOSD" => config.show_switch_osd = flag,
        "SKey" => {
            config.switch_preset = match val {
                "1" => SwitchPreset::AltZ,
                "4" => SwitchPreset::ShiftShift,
                "5" => SwitchPreset::CtrlSpace,
                _ => SwitchPreset::CtrlShift,
            };
        }
        _ => {}
    }
}
