use mskey_core::{
    Charset, Config, HoldEnglishKey, HotkeyAction, HotkeyCombo, InputMethod, Mechanism, SwitchPreset,
    ThemeMode,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    Typing,
    Tone,
    Macros,
    Hotkeys,
    Compat,
    System,
}

impl Page {
    pub const ALL: [Self; 6] =
        [Self::Typing, Self::Tone, Self::Macros, Self::Hotkeys, Self::Compat, Self::System];

    pub fn label(self) -> &'static str {
        match self {
            Self::Typing => "Gõ phím",
            Self::Tone => "Dấu và chính tả",
            Self::Macros => "Gõ tắt",
            Self::Hotkeys => "Phím tắt",
            Self::Compat => "Tương thích",
            Self::System => "Hệ thống",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Typing => "keyboard",
            Self::Tone => "spelling",
            Self::Macros => "bolt",
            Self::Hotkeys => "command",
            Self::Compat => "apps",
            Self::System => "gear",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Typing => "typing",
            Self::Tone => "tone",
            Self::Macros => "macros",
            Self::Hotkeys => "hotkeys",
            Self::Compat => "compat",
            Self::System => "system",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows,
    MacOs,
    Linux,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct System {
    pub os: Os,
    pub wayland: bool,
}

impl System {
    pub const LINUX_X11: Self = Self { os: Os::Linux, wayland: false };
}

macro_rules! toggles {
    ($($name:ident => $field:ident),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Toggle {
            $($name),*
        }

        impl Toggle {
            pub const ALL: &'static [Self] = &[$(Self::$name),*];

            pub fn get(self, cfg: &Config) -> bool {
                match self {
                    $(Self::$name => cfg.$field),*
                }
            }

            pub fn set(self, cfg: &mut Config, on: bool) {
                match self {
                    $(Self::$name => cfg.$field = on),*
                }
            }

            pub fn field(self) -> &'static str {
                match self {
                    $(Self::$name => stringify!($field)),*
                }
            }
        }
    };
}

toggles! {
    ModernTone => modern_tone,
    FreeTone => free_tone,
    AutoCapitalize => auto_capitalize_sentence,
    SpellingCheck => spelling_check,
    AutoRestore => auto_restore_wrong_word,
    EscRestore => esc_restore,
    SmartCode => smart_code_bypass,
    AllowFjwz => allow_fjwz,
    Reedit => reedit_surrounding_word,
    QuickW => quick_w_to_u_horn,
    QuickBrackets => quick_brackets,
    QuickTelex => quick_telex,
    QuickStart => quick_start_consonant,
    QuickEnd => quick_end_consonant,
    MacroEnabled => macro_enabled,
    MacroEnglish => macro_when_english,
    MacroTab => macro_trigger_tab_only,
    CapsSwitch => quick_capslock_switch,
    ClipboardSend => use_clipboard_send,
    ShiftInsert => paste_via_shift_insert,
    StandardSend => standard_key_send,
    Suggest1 => fix_browser_suggest_1,
    Suggest2 => fix_browser_suggest_2,
    NonUs => disable_on_non_us_layout,
    SwitchOsd => show_switch_osd,
    CaretOsd => show_caret_osd,
    Beep => beep_on_switch,
    AutoStart => auto_start,
    ShowOnStartup => show_on_startup,
    RunAsAdmin => run_as_admin,
    CheckUpdates => check_updates_on_start,
}

impl Toggle {
    pub fn is_shown(self, system: System) -> bool {
        match self {
            Self::RunAsAdmin => system.os == Os::Windows,
            Self::Reedit => system.os != Os::Windows,
            _ => true,
        }
    }

    pub fn is_ibus_only(self) -> bool {
        matches!(self, Self::ClipboardSend | Self::ShiftInsert | Self::Suggest1 | Self::Suggest2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Choice {
    Method,
    Charset,
    Profile,
    SwitchPreset,
    HoldKey,
    Mechanism,
    Delay,
    Theme,
}

impl Choice {
    pub const ALL: [Self; 8] = [
        Self::Method,
        Self::Charset,
        Self::Profile,
        Self::SwitchPreset,
        Self::HoldKey,
        Self::Mechanism,
        Self::Delay,
        Self::Theme,
    ];

    pub fn field(self) -> &'static str {
        match self {
            Self::Method => "input_method",
            Self::Charset => "charset",
            Self::Profile => "active_profile",
            Self::SwitchPreset => "switch_preset",
            Self::HoldKey => "hold_english_key",
            Self::Mechanism => "mechanism",
            Self::Delay => "send_delay_ms",
            Self::Theme => "theme",
        }
    }
}

pub const METHODS: [(InputMethod, &str); 5] = [
    (InputMethod::Telex, "Telex"),
    (InputMethod::Vni, "VNI"),
    (InputMethod::Viqr, "VIQR"),
    (InputMethod::SimpleTelex, "Telex giản lược"),
    (InputMethod::Custom, "Tự đặt"),
];

const CHARSETS: [(Charset, &str); 4] = [
    (Charset::Unicode, "Unicode"),
    (Charset::UnicodeComposite, "Unicode tổ hợp"),
    (Charset::Tcvn3, "TCVN3 (ABC)"),
    (Charset::VniWindows, "VNI Windows"),
];

const PRESETS: [(SwitchPreset, &str); 5] = [
    (SwitchPreset::CtrlShift, "Ctrl + Shift"),
    (SwitchPreset::AltZ, "Alt + Z"),
    (SwitchPreset::CtrlSpace, "Ctrl + Space"),
    (SwitchPreset::ShiftShift, "Shift + Shift"),
    (SwitchPreset::Custom, "Phím tự chọn"),
];

pub const HOLD_KEYS: [(HoldEnglishKey, &str); 6] = [
    (HoldEnglishKey::None, "Không dùng"),
    (HoldEnglishKey::RightShift, "Right Shift"),
    (HoldEnglishKey::LeftShift, "Left Shift"),
    (HoldEnglishKey::RightAlt, "Right Alt"),
    (HoldEnglishKey::RightCtrl, "Right Ctrl"),
    (HoldEnglishKey::CapsLock, "Caps Lock"),
];

const MECHANISMS: [(Mechanism, &str); 2] = [
    (Mechanism::KeyboardHook, "Preedit (Wayland)"),
    (Mechanism::CompatibleHook, "Tương thích trực tiếp"),
];

const THEMES: [(ThemeMode, &str); 3] =
    [(ThemeMode::System, "Theo hệ thống"), (ThemeMode::Light, "Sáng"), (ThemeMode::Dark, "Tối")];

const DELAYS: [u8; 3] = [0, 5, 10];

pub fn hold_key_choices(wayland: bool, current: HoldEnglishKey) -> Vec<(HoldEnglishKey, &'static str)> {
    let is_offered = |key| !wayland || key != HoldEnglishKey::CapsLock || key == current;
    HOLD_KEYS.into_iter().filter(|(key, _)| is_offered(*key)).collect()
}

pub fn delay_choices(current: u8) -> Vec<u8> {
    let mut values = DELAYS.to_vec();
    if !values.contains(&current) {
        values.push(current);
        values.sort_unstable();
    }
    values
}

fn labels<T>(table: &[(T, &'static str)]) -> Vec<String> {
    table.iter().map(|(_, label)| label.to_string()).collect()
}

fn position<T: PartialEq + Copy>(table: &[(T, &'static str)], value: T) -> usize {
    table.iter().position(|(item, _)| *item == value).unwrap_or(0)
}

pub fn choice_options(choice: Choice, cfg: &Config, system: System) -> (Vec<String>, usize) {
    match choice {
        Choice::Method => (labels(&METHODS), position(&METHODS, cfg.input_method)),
        Choice::Charset => (labels(&CHARSETS), position(&CHARSETS, cfg.charset)),
        Choice::SwitchPreset => (labels(&PRESETS), position(&PRESETS, cfg.switch_preset)),
        Choice::Mechanism => (labels(&MECHANISMS), position(&MECHANISMS, cfg.mechanism)),
        Choice::Theme => (labels(&THEMES), position(&THEMES, cfg.theme)),
        Choice::HoldKey => {
            let table = hold_key_choices(system.wayland, cfg.hold_english_key);
            (labels(&table), position(&table, cfg.hold_english_key))
        }
        Choice::Delay => {
            let values = delay_choices(cfg.send_delay_ms);
            let active = values.iter().position(|value| *value == cfg.send_delay_ms).unwrap_or(0);
            (values.iter().map(|value| format!("{value} ms")).collect(), active)
        }
        Choice::Profile => {
            let names = cfg.all_profile_names();
            let wanted = cfg.active_profile.trim();
            let active = names.iter().position(|name| name.eq_ignore_ascii_case(wanted)).unwrap_or(0);
            (names, active)
        }
    }
}

pub fn apply_choice(choice: Choice, index: usize, cfg: &mut Config, system: System) -> bool {
    fn pick<T: Copy>(table: &[(T, &'static str)], index: usize) -> Option<T> {
        table.get(index).map(|(value, _)| *value)
    }
    match choice {
        Choice::Method => pick(&METHODS, index).map(|value| cfg.input_method = value).is_some(),
        Choice::Charset => pick(&CHARSETS, index).map(|value| cfg.charset = value).is_some(),
        Choice::SwitchPreset => pick(&PRESETS, index).map(|value| cfg.switch_preset = value).is_some(),
        Choice::Mechanism => pick(&MECHANISMS, index).map(|value| cfg.mechanism = value).is_some(),
        Choice::Theme => pick(&THEMES, index).map(|value| cfg.theme = value).is_some(),
        Choice::HoldKey => {
            let table = hold_key_choices(system.wayland, cfg.hold_english_key);
            pick(&table, index).map(|value| cfg.hold_english_key = value).is_some()
        }
        Choice::Delay => {
            let values = delay_choices(cfg.send_delay_ms);
            values.get(index).map(|value| cfg.send_delay_ms = *value).is_some()
        }
        Choice::Profile => {
            let names = cfg.all_profile_names();
            names.get(index).is_some_and(|name| cfg.apply_profile(name))
        }
    }
}

pub fn has_custom_profile(cfg: &Config) -> bool {
    let active = cfg.active_profile.trim();
    !active.is_empty() && cfg.profiles.iter().any(|profile| profile.name.trim().eq_ignore_ascii_case(active))
}

pub fn hotkey_of(cfg: &Config, action: HotkeyAction) -> HotkeyCombo {
    match action {
        HotkeyAction::SwitchLanguage => cfg.custom_switch_hotkey,
        HotkeyAction::ClipboardConvert => cfg.clipboard_convert_hotkey,
        HotkeyAction::ConvertSelection => cfg.convert_selection_hotkey,
        HotkeyAction::UndoLastWord => cfg.undo_last_word_hotkey,
    }
}

pub fn set_hotkey(cfg: &mut Config, action: HotkeyAction, combo: HotkeyCombo) {
    match action {
        HotkeyAction::SwitchLanguage => {
            cfg.custom_switch_hotkey = combo;
            cfg.switch_preset = SwitchPreset::Custom;
        }
        HotkeyAction::ClipboardConvert => cfg.clipboard_convert_hotkey = combo,
        HotkeyAction::ConvertSelection => cfg.convert_selection_hotkey = combo,
        HotkeyAction::UndoLastWord => cfg.undo_last_word_hotkey = combo,
    }
}

pub fn hotkey_field(action: HotkeyAction) -> &'static str {
    match action {
        HotkeyAction::SwitchLanguage => "custom_switch_hotkey",
        HotkeyAction::ClipboardConvert => "clipboard_convert_hotkey",
        HotkeyAction::ConvertSelection => "convert_selection_hotkey",
        HotkeyAction::UndoLastWord => "undo_last_word_hotkey",
    }
}

pub fn switch_shortcut_text(cfg: &Config) -> String {
    match cfg.switch_preset {
        SwitchPreset::Custom => crate::keyval::format_hotkey_linux(cfg.custom_switch_hotkey),
        preset => PRESETS[position(&PRESETS, preset)].1.to_string(),
    }
}

pub fn fold(text: &str) -> String {
    const GROUPS: [(&str, char); 7] = [
        ("àáảãạăằắẳẵặâầấẩẫậ", 'a'),
        ("èéẻẽẹêềếểễệ", 'e'),
        ("ìíỉĩị", 'i'),
        ("òóỏõọôồốổỗộơờớởỡợ", 'o'),
        ("ùúủũụưừứửữự", 'u'),
        ("ỳýỷỹỵ", 'y'),
        ("đ", 'd'),
    ];
    text.to_lowercase()
        .chars()
        .filter(|ch| !('\u{0300}'..='\u{036f}').contains(ch))
        .map(|ch| GROUPS.iter().find(|(set, _)| set.contains(ch)).map_or(ch, |(_, plain)| *plain))
        .collect()
}
