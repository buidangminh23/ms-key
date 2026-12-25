use mskey_core::{
    Charset, Config, HoldEnglishKey, HotkeyAction, HotkeyCombo, InputMethod, Mechanism, SwitchPreset, ThemeMode,
};

use crate::dialog_helpers::format_hotkey;

pub const QUICK_MACROS: usize = 5;
pub const SEARCH_HINT: &str = "Tìm cài đặt";
pub const TRY_HINT: &str = "Gõ thử tại đây";
pub const NO_MATCH: &str = "Không có cài đặt nào khớp";
const DELAY_PRESETS: [u8; 3] = [0, 5, 10];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Typing,
    Tones,
    Macros,
    Hotkeys,
    Compat,
    System,
}

impl Page {
    pub const ALL: [Page; 6] = [Page::Typing, Page::Tones, Page::Macros, Page::Hotkeys, Page::Compat, Page::System];

    pub fn title(self) -> &'static str {
        match self {
            Page::Typing => "Gõ phím",
            Page::Tones => "Dấu và chính tả",
            Page::Macros => "Gõ tắt",
            Page::Hotkeys => "Phím tắt",
            Page::Compat => "Tương thích",
            Page::System => "Hệ thống",
        }
    }

    pub fn index(self) -> usize {
        Page::ALL.iter().position(|page| *page == self).unwrap_or(0)
    }
}

macro_rules! toggles {
    ($($name:ident => $field:ident),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Toggle {
            $($name),*
        }

        impl Toggle {
            pub fn get(self, cfg: &Config) -> bool {
                match self {
                    $(Toggle::$name => cfg.$field),*
                }
            }

            pub fn set(self, cfg: &mut Config, on: bool) {
                match self {
                    $(Toggle::$name => cfg.$field = on),*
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
    ReeditWord => reedit_surrounding_word,
    QuickW => quick_w_to_u_horn,
    QuickBrackets => quick_brackets,
    QuickTelex => quick_telex,
    QuickStart => quick_start_consonant,
    QuickEnd => quick_end_consonant,
    MacroEnabled => macro_enabled,
    MacroEnglish => macro_when_english,
    MacroTabOnly => macro_trigger_tab_only,
    QuickCapsLock => quick_capslock_switch,
    ClipboardSend => use_clipboard_send,
    ShiftInsert => paste_via_shift_insert,
    StandardSend => standard_key_send,
    Suggest1 => fix_browser_suggest_1,
    Suggest2 => fix_browser_suggest_2,
    NonUsLayout => disable_on_non_us_layout,
    SwitchOsd => show_switch_osd,
    CaretOsd => show_caret_osd,
    Beep => beep_on_switch,
    AutoStart => auto_start,
    ShowOnStartup => show_on_startup,
    RunAsAdmin => run_as_admin,
    CheckUpdates => check_updates_on_start,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Method,
    Charset,
    Profile,
    SwitchKey,
    HoldEnglish,
    Mechanism,
    Delay,
    Theme,
}

const METHODS: [(InputMethod, &str); 5] = [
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
const SWITCH_KEYS: [(SwitchPreset, &str); 5] = [
    (SwitchPreset::CtrlShift, "Ctrl + Shift"),
    (SwitchPreset::AltZ, "Alt + Z"),
    (SwitchPreset::CtrlSpace, "Ctrl + Space"),
    (SwitchPreset::ShiftShift, "Shift + Shift"),
    (SwitchPreset::Custom, "Phím tự chọn"),
];
const HOLD_KEYS: [(HoldEnglishKey, &str); 6] = [
    (HoldEnglishKey::None, "Không dùng"),
    (HoldEnglishKey::RightShift, "Shift phải"),
    (HoldEnglishKey::LeftShift, "Shift trái"),
    (HoldEnglishKey::RightAlt, "Alt phải"),
    (HoldEnglishKey::RightCtrl, "Ctrl phải"),
    (HoldEnglishKey::CapsLock, "Caps Lock"),
];
const MECHANISMS: [(Mechanism, &str); 2] =
    [(Mechanism::KeyboardHook, "Hook bàn phím"), (Mechanism::CompatibleHook, "Tương thích cao")];
const THEMES: [(ThemeMode, &str); 3] =
    [(ThemeMode::System, "Theo hệ thống"), (ThemeMode::Light, "Sáng"), (ThemeMode::Dark, "Tối")];

fn labels<T>(options: &[(T, &str)]) -> Vec<String> {
    options.iter().map(|(_, label)| label.to_string()).collect()
}

fn position<T: PartialEq>(options: &[(T, &str)], current: T) -> usize {
    options.iter().position(|(value, _)| *value == current).unwrap_or(0)
}

fn pick<T: Copy + PartialEq>(options: &[(T, &str)], idx: usize, slot: &mut T) -> bool {
    let picked = options.get(idx).map(|(value, _)| *value).filter(|value| value != slot);
    if let Some(value) = picked {
        *slot = value;
    }
    picked.is_some()
}

pub fn delay_choices(current: u8) -> (Vec<u8>, usize) {
    let mut choices = DELAY_PRESETS.to_vec();
    let selected = match choices.binary_search(&current) {
        Ok(idx) => idx,
        Err(idx) => {
            choices.insert(idx, current);
            idx
        }
    };
    (choices, selected)
}

impl Choice {
    pub fn options(self, cfg: &Config) -> Vec<String> {
        match self {
            Choice::Method => labels(&METHODS),
            Choice::Charset => labels(&CHARSETS),
            Choice::Profile => cfg.all_profile_names(),
            Choice::SwitchKey => labels(&SWITCH_KEYS),
            Choice::HoldEnglish => labels(&HOLD_KEYS),
            Choice::Mechanism => labels(&MECHANISMS),
            Choice::Delay => delay_choices(cfg.send_delay_ms).0.iter().map(|ms| format!("{ms} ms")).collect(),
            Choice::Theme => labels(&THEMES),
        }
    }

    pub fn selected(self, cfg: &Config) -> usize {
        match self {
            Choice::Method => position(&METHODS, cfg.input_method),
            Choice::Charset => position(&CHARSETS, cfg.charset),
            Choice::Profile => cfg
                .all_profile_names()
                .iter()
                .position(|name| name.eq_ignore_ascii_case(&cfg.active_profile))
                .unwrap_or(0),
            Choice::SwitchKey => position(&SWITCH_KEYS, cfg.switch_preset),
            Choice::HoldEnglish => position(&HOLD_KEYS, cfg.hold_english_key),
            Choice::Mechanism => position(&MECHANISMS, cfg.mechanism),
            Choice::Delay => delay_choices(cfg.send_delay_ms).1,
            Choice::Theme => position(&THEMES, cfg.theme),
        }
    }

    pub fn select(self, cfg: &mut Config, idx: usize) -> bool {
        match self {
            Choice::Method => pick(&METHODS, idx, &mut cfg.input_method),
            Choice::Charset => pick(&CHARSETS, idx, &mut cfg.charset),
            Choice::Profile => cfg.all_profile_names().get(idx).is_some_and(|name| cfg.apply_profile(name)),
            Choice::SwitchKey => pick(&SWITCH_KEYS, idx, &mut cfg.switch_preset),
            Choice::HoldEnglish => pick(&HOLD_KEYS, idx, &mut cfg.hold_english_key),
            Choice::Mechanism => pick(&MECHANISMS, idx, &mut cfg.mechanism),
            Choice::Delay => {
                let picked = delay_choices(cfg.send_delay_ms).0.get(idx).copied().filter(|ms| *ms != cfg.send_delay_ms);
                if let Some(ms) = picked {
                    cfg.send_delay_ms = ms;
                }
                picked.is_some()
            }
            Choice::Theme => pick(&THEMES, idx, &mut cfg.theme),
        }
    }

    pub fn switch_preset_at(idx: usize) -> Option<SwitchPreset> {
        SWITCH_KEYS.get(idx).map(|(preset, _)| *preset)
    }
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

pub fn switch_shortcut(cfg: &Config) -> String {
    match cfg.switch_preset {
        SwitchPreset::Custom => format_hotkey(cfg.custom_switch_hotkey),
        preset => SWITCH_KEYS[position(&SWITCH_KEYS, preset)].1.to_string(),
    }
}

pub fn has_custom_profile(cfg: &Config) -> bool {
    cfg.profiles.iter().any(|profile| profile.name.trim().eq_ignore_ascii_case(cfg.active_profile.trim()))
        && !Config::builtin_profile_names().iter().any(|name| name.eq_ignore_ascii_case(cfg.active_profile.trim()))
}

pub fn delete_active_profile(cfg: &mut Config) -> bool {
    if !has_custom_profile(cfg) {
        return false;
    }
    let active = cfg.active_profile.trim().to_string();
    cfg.profiles.retain(|profile| !profile.name.trim().eq_ignore_ascii_case(&active));
    cfg.active_profile = Config::builtin_profile_names()[0].to_string();
    true
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Info {
    SaveError,
    CustomKeys,
    Dictionary,
    MacroUndo,
    MacroFooter,
    Converter,
    Relaunch,
    Accessibility,
    Sync,
    Backup,
    Evkey,
    ConfigDir,
    Defaults,
    Version,
    Quit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Toggle(Toggle),
    Choice(Choice),
    Segments,
    Keys(HotkeyAction),
    Try,
    Macro(usize),
    Plain(Info),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    RetrySave,
    SaveProfile,
    DeleteProfile,
    EditCustomKeys,
    OpenDictionary,
    UndoMacroDelete,
    OpenMacros,
    AddMacro,
    ImportMacros,
    ExportMacros,
    OpenConverter,
    RelaunchAdmin,
    GrantAccess,
    PickSyncFile,
    StopSync,
    ImportBackup,
    ExportBackup,
    ImportEvkey,
    OpenConfigDir,
    RestoreDefaults,
    CheckUpdate,
    Quit,
}

pub const CHECK_UPDATE_LABEL: &str = "Kiểm tra bản mới";

impl Cmd {
    pub fn label(self) -> &'static str {
        match self {
            Cmd::RetrySave => "Thử lại",
            Cmd::SaveProfile => "Lưu hồ sơ",
            Cmd::DeleteProfile => "Xoá",
            Cmd::EditCustomKeys => "Sửa phím",
            Cmd::OpenDictionary | Cmd::OpenConverter | Cmd::OpenConfigDir => "Mở",
            Cmd::UndoMacroDelete => "Hoàn tác",
            Cmd::OpenMacros => "Mở bảng",
            Cmd::AddMacro => "Thêm",
            Cmd::ImportMacros | Cmd::ImportBackup | Cmd::ImportEvkey => "Nhập",
            Cmd::ExportMacros | Cmd::ExportBackup => "Xuất",
            Cmd::RelaunchAdmin => "Mở lại ngay",
            Cmd::GrantAccess => "Cấp quyền",
            Cmd::PickSyncFile => "Chọn tệp",
            Cmd::StopSync => "Tắt",
            Cmd::RestoreDefaults => "Khôi phục",
            Cmd::CheckUpdate => CHECK_UPDATE_LABEL,
            Cmd::Quit => "Thoát",
        }
    }
}

pub use super::rows::*;
