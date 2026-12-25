use mskey_core::{Config, HotkeyAction};

use crate::keyval::format_hotkey_linux;
use crate::settings_model::{
    Choice, Os, Page, System, Toggle, choice_options, fold, has_custom_profile, hotkey_field, hotkey_of,
};

pub const MACROS_SHOWN: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    SaveProfile,
    DeleteProfile,
    EditKeys,
    OpenDict,
    MacroOpen,
    MacroAdd,
    MacroImport,
    MacroExport,
    MacroDelete(usize),
    MacroUndo,
    OpenConverter,
    SyncPick,
    SyncClear,
    BackupImport,
    BackupExport,
    EvkeyImport,
    OpenConfigDir,
    RestoreDefaults,
    Update,
    RetrySave,
    Quit,
    GrantAccess,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowId {
    Try,
    Toggle(Toggle),
    Choice(Choice),
    Keys(HotkeyAction),
    CustomKeys,
    Dict,
    Macro(usize),
    MacroUndo,
    MacroSummary,
    Converter,
    Sync,
    Backup,
    Evkey,
    ConfigDir,
    Restore,
    Version,
    Quit,
    Access,
    SaveError,
    NoMatch,
}

impl RowId {
    pub fn name(self) -> String {
        match self {
            Self::Try => "try".to_string(),
            Self::Toggle(toggle) => toggle.field().to_string(),
            Self::Choice(choice) => choice.field().to_string(),
            Self::Keys(action) => hotkey_field(action).to_string(),
            Self::CustomKeys => "custom_keymap".to_string(),
            Self::Dict => "user_dict_words".to_string(),
            Self::Macro(index) => format!("macro_{index}"),
            Self::MacroUndo => "macro_undo".to_string(),
            Self::MacroSummary => "macros".to_string(),
            Self::Converter => "converter".to_string(),
            Self::Sync => "sync_config_path".to_string(),
            Self::Backup => "backup".to_string(),
            Self::Evkey => "evkey".to_string(),
            Self::ConfigDir => "config_dir".to_string(),
            Self::Restore => "restore".to_string(),
            Self::Version => "version".to_string(),
            Self::Quit => "quit".to_string(),
            Self::Access => "access".to_string(),
            Self::SaveError => "save_error".to_string(),
            Self::NoMatch => "no_match".to_string(),
        }
    }

    pub fn fields(self) -> Vec<&'static str> {
        match self {
            Self::Toggle(toggle) => vec![toggle.field()],
            Self::Choice(Choice::Profile) => vec!["active_profile", "profiles"],
            Self::Choice(choice) => vec![choice.field()],
            Self::Keys(action) => vec![hotkey_field(action)],
            Self::CustomKeys => vec!["custom_keymap"],
            Self::Dict => vec!["user_dict_words"],
            Self::MacroSummary => vec!["macros"],
            Self::Sync => vec!["sync_config_path"],
            _ => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    None,
    Switch(bool),
    Choice { options: Vec<String>, active: usize },
    Segmented { options: Vec<String>, active: usize },
    Keys(Vec<String>),
    Chip(String),
    Try,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ButtonView {
    pub action: Action,
    pub label: String,
    pub icon: Option<&'static str>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowView {
    pub id: RowId,
    pub label: String,
    pub sub: String,
    pub control: Control,
    pub buttons: Vec<ButtonView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupView {
    pub title: String,
    pub rows: Vec<RowView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateView {
    pub status: String,
    pub button: String,
    pub enabled: bool,
}

impl Default for UpdateView {
    fn default() -> Self {
        Self { status: String::new(), button: "Kiểm tra bản mới".to_string(), enabled: true }
    }
}

pub struct ViewInput<'a> {
    pub cfg: &'a Config,
    pub system: System,
    pub version: &'a str,
    pub update: &'a UpdateView,
    pub removed_macro: Option<&'a str>,
    pub save_error: Option<&'a str>,
}

fn button(action: Action, label: &str) -> ButtonView {
    ButtonView { action, label: label.to_string(), icon: None, enabled: true }
}

fn row(id: RowId, label: &str, sub: &str, control: Control, buttons: Vec<ButtonView>) -> RowView {
    RowView { id, label: label.to_string(), sub: sub.to_string(), control, buttons }
}

fn group(title: &str, rows: Vec<Option<RowView>>) -> GroupView {
    GroupView { title: title.to_string(), rows: rows.into_iter().flatten().collect() }
}

const IBUS_ONLY: &str = "Chỉ dùng với IBus";

fn toggle(input: &ViewInput, toggle: Toggle, label: &str, sub: &str) -> Option<RowView> {
    if !toggle.is_shown(input.system) {
        return None;
    }
    let note = match (input.system.os == Os::Linux && toggle.is_ibus_only(), sub.is_empty()) {
        (false, _) => sub.to_string(),
        (true, true) => IBUS_ONLY.to_string(),
        (true, false) => format!("{sub} · chỉ dùng với IBus"),
    };
    Some(row(RowId::Toggle(toggle), label, &note, Control::Switch(toggle.get(input.cfg)), Vec::new()))
}

fn choice(input: &ViewInput, choice: Choice, label: &str, sub: &str, buttons: Vec<ButtonView>) -> Option<RowView> {
    let (options, active) = choice_options(choice, input.cfg, input.system);
    Some(row(RowId::Choice(choice), label, sub, Control::Choice { options, active }, buttons))
}

pub fn key_chips(text: &str) -> Vec<String> {
    text.split(" + ").map(str::trim).filter(|part| !part.is_empty()).map(str::to_string).collect()
}

fn keys(input: &ViewInput, action: HotkeyAction, label: &str) -> Option<RowView> {
    let chips = key_chips(&format_hotkey_linux(hotkey_of(input.cfg, action)));
    Some(row(RowId::Keys(action), label, "", Control::Keys(chips), Vec::new()))
}

fn plain(id: RowId, label: &str, sub: &str, buttons: Vec<ButtonView>) -> Option<RowView> {
    Some(row(id, label, sub, Control::None, buttons))
}

fn typing_page(input: &ViewInput) -> Vec<GroupView> {
    let (options, active) = choice_options(Choice::Method, input.cfg, input.system);
    let mut profile_buttons = vec![button(Action::SaveProfile, "Lưu hồ sơ")];
    if has_custom_profile(input.cfg) {
        profile_buttons.push(button(Action::DeleteProfile, "Xoá"));
    }
    vec![
        group("Gõ thử", vec![Some(row(RowId::Try, "Gõ thử", "", Control::Try, Vec::new()))]),
        group(
            "Kiểu gõ",
            vec![Some(row(
                RowId::Choice(Choice::Method),
                "Kiểu gõ",
                "",
                Control::Segmented { options, active },
                Vec::new(),
            ))],
        ),
        group(
            "Đang dùng",
            vec![
                choice(input, Choice::Charset, "Bảng mã", "", Vec::new()),
                choice(input, Choice::Profile, "Hồ sơ", "", profile_buttons),
                plain(
                    RowId::CustomKeys,
                    "Phím của kiểu tự đặt",
                    "",
                    vec![button(Action::EditKeys, "Sửa phím")],
                ),
            ],
        ),
    ]
}

fn tone_page(input: &ViewInput) -> Vec<GroupView> {
    let words = input.cfg.user_dict_words.len();
    vec![
        group(
            "Bỏ dấu",
            vec![
                toggle(input, Toggle::ModernTone, "Đặt dấu kiểu mới", "oà, uý"),
                toggle(input, Toggle::FreeTone, "Đặt dấu tự do", "gõ dấu ở cuối từ"),
                toggle(input, Toggle::AutoCapitalize, "Viết hoa đầu câu", ""),
            ],
        ),
        group(
            "Chính tả",
            vec![
                toggle(input, Toggle::SpellingCheck, "Kiểm tra chính tả", ""),
                toggle(input, Toggle::AutoRestore, "Trả lại phím gốc khi từ sai", ""),
                toggle(input, Toggle::EscRestore, "Esc trả lại từ gốc", ""),
                toggle(input, Toggle::SmartCode, "Bỏ qua từ kỹ thuật và code", ""),
                toggle(input, Toggle::AllowFjwz, "Cho phép f, j, w, z", ""),
                toggle(input, Toggle::Reedit, "Sửa tiếp từ trước con trỏ", ""),
                plain(RowId::Dict, "Từ điển cá nhân", &format!("{words} từ"), vec![button(Action::OpenDict, "Mở")]),
            ],
        ),
        group(
            "Gõ nhanh",
            vec![
                toggle(input, Toggle::QuickW, "w thành ư", ""),
                toggle(input, Toggle::QuickBrackets, "[ thành ơ, ] thành ư", ""),
                toggle(input, Toggle::QuickTelex, "Phụ âm kép", "cc → ch, tt → th"),
                toggle(input, Toggle::QuickStart, "Phụ âm đầu", "f → ph, j → gi, w → qu"),
                toggle(input, Toggle::QuickEnd, "Phụ âm cuối", "g → ng, h → nh, k → ch"),
            ],
        ),
    ]
}

pub const ONE_LINE_CHARS: usize = 200;

pub fn one_line(text: &str) -> String {
    let mut out = String::new();
    let mut shown = 0;
    let mut is_gap = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            is_gap = shown > 0;
            continue;
        }
        if shown + usize::from(is_gap) >= ONE_LINE_CHARS {
            out.push('…');
            return out;
        }
        if is_gap {
            out.push(' ');
            shown += 1;
            is_gap = false;
        }
        out.push(ch);
        shown += 1;
    }
    out
}

pub const MACRO_OFF: &str = "Đang tắt";

pub fn chip_name(shortcut: &str, state: &str) -> String {
    if state.is_empty() { format!("Từ viết tắt {shortcut}") } else { format!("Từ viết tắt {shortcut}, {}", state.to_lowercase()) }
}

fn macros_page(input: &ViewInput) -> Vec<GroupView> {
    let macros = &input.cfg.macros;
    let mut rows: Vec<Option<RowView>> = macros
        .iter()
        .enumerate()
        .take(MACROS_SHOWN)
        .map(|(index, entry)| {
            let delete = ButtonView {
                action: Action::MacroDelete(index),
                label: format!("Xoá {}", entry.shortcut),
                icon: Some("trash"),
                enabled: true,
            };
            Some(row(
                RowId::Macro(index),
                &one_line(&entry.expansion),
                if entry.enabled { "" } else { MACRO_OFF },
                Control::Chip(entry.shortcut.clone()),
                vec![delete],
            ))
        })
        .collect();
    if let Some(shortcut) = input.removed_macro {
        rows.push(plain(
            RowId::MacroUndo,
            &format!("Đã xoá {shortcut}"),
            "",
            vec![button(Action::MacroUndo, "Hoàn tác")],
        ));
    }
    let summary = if macros.is_empty() { "Chưa có mục nào".to_string() } else { format!("{} mục", macros.len()) };
    rows.push(plain(
        RowId::MacroSummary,
        &summary,
        "",
        vec![
            button(Action::MacroOpen, "Mở bảng"),
            button(Action::MacroAdd, "Thêm"),
            button(Action::MacroImport, "Nhập"),
            button(Action::MacroExport, "Xuất"),
        ],
    ));
    vec![
        group("Bảng gõ tắt", rows),
        group(
            "Cách dùng",
            vec![
                toggle(input, Toggle::MacroEnabled, "Bật gõ tắt", ""),
                toggle(input, Toggle::MacroEnglish, "Dùng cả khi gõ Tiếng Anh", ""),
                toggle(input, Toggle::MacroTab, "Chỉ bung khi bấm Tab", ""),
            ],
        ),
    ]
}

fn hotkeys_page(input: &ViewInput) -> Vec<GroupView> {
    vec![
        group(
            "Chuyển Việt / Anh",
            vec![
                choice(input, Choice::SwitchPreset, "Phím chuyển", "", Vec::new()),
                keys(input, HotkeyAction::SwitchLanguage, "Phím tự chọn"),
                choice(input, Choice::HoldKey, "Giữ để gõ Tiếng Anh", "", Vec::new()),
                toggle(input, Toggle::CapsSwitch, "Bấm nhanh Caps Lock để chuyển", ""),
            ],
        ),
        group(
            "Công cụ",
            vec![
                keys(input, HotkeyAction::ClipboardConvert, "Chuyển mã clipboard"),
                keys(input, HotkeyAction::ConvertSelection, "Chuyển đổi vùng chọn"),
                keys(input, HotkeyAction::UndoLastWord, "Hoàn tác từ vừa gõ"),
                plain(RowId::Converter, "Bảng chuyển mã", "", vec![button(Action::OpenConverter, "Mở")]),
            ],
        ),
    ]
}

fn compat_page(input: &ViewInput) -> Vec<GroupView> {
    let delay_note = if input.system.os == Os::Linux { IBUS_ONLY } else { "" };
    vec![
        group(
            "Cách gửi chữ",
            vec![
                choice(input, Choice::Mechanism, "Cơ chế", "", Vec::new()),
                choice(input, Choice::Delay, "Độ trễ", delay_note, Vec::new()),
                toggle(input, Toggle::ClipboardSend, "Gửi qua clipboard", ""),
                toggle(input, Toggle::ShiftInsert, "Dán bằng Shift + Insert", ""),
                toggle(input, Toggle::StandardSend, "Gửi phím chuẩn", ""),
            ],
        ),
        group(
            "Trình duyệt và ứng dụng",
            vec![
                toggle(input, Toggle::Suggest1, "Sửa lỗi gợi ý, cách 1", "Chrome, Edge, Terminal"),
                toggle(input, Toggle::Suggest2, "Sửa lỗi gợi ý, cách 2", ""),
                toggle(input, Toggle::NonUs, "Tắt khi bàn phím không phải US", ""),
            ],
        ),
    ]
}

fn system_page(input: &ViewInput) -> Vec<GroupView> {
    let sync_path = input.cfg.sync_config_path.trim();
    let mut sync_buttons = vec![button(Action::SyncPick, "Chọn tệp")];
    if !sync_path.is_empty() {
        sync_buttons.push(button(Action::SyncClear, "Tắt"));
    }
    let update = ButtonView {
        action: Action::Update,
        label: input.update.button.clone(),
        icon: None,
        enabled: input.update.enabled,
    };
    let mut groups = Vec::new();
    if input.system.os == Os::MacOs {
        groups.push(group(
            "",
            vec![plain(
                RowId::Access,
                "Quyền Trợ năng",
                "Cần để gõ Tiếng Việt trong ứng dụng khác",
                vec![button(Action::GrantAccess, "Cấp quyền")],
            )],
        ));
    }
    groups.extend([
        group(
            "Giao diện",
            vec![
                choice(input, Choice::Theme, "Màu", "", Vec::new()),
                toggle(input, Toggle::SwitchOsd, "Hiện khung V/E khi chuyển", ""),
                toggle(input, Toggle::CaretOsd, "Hiện V/E cạnh con trỏ", ""),
                toggle(input, Toggle::Beep, "Âm báo khi chuyển", ""),
            ],
        ),
        group(
            "Khởi động",
            vec![
                toggle(input, Toggle::AutoStart, "Khởi động cùng máy", ""),
                toggle(input, Toggle::ShowOnStartup, "Mở cửa sổ này khi khởi động", ""),
                toggle(input, Toggle::RunAsAdmin, "Chạy với quyền Admin", ""),
            ],
        ),
        group(
            "Dữ liệu",
            vec![
                plain(
                    RowId::Sync,
                    "Đồng bộ giữa các máy",
                    if sync_path.is_empty() { "Chưa chọn" } else { sync_path },
                    sync_buttons,
                ),
                plain(
                    RowId::Backup,
                    "Sao lưu",
                    "",
                    vec![button(Action::BackupImport, "Nhập"), button(Action::BackupExport, "Xuất")],
                ),
                plain(RowId::Evkey, "Lấy cài đặt từ EVKey", "", vec![button(Action::EvkeyImport, "Nhập")]),
                plain(RowId::ConfigDir, "Thư mục cấu hình", "", vec![button(Action::OpenConfigDir, "Mở")]),
                plain(RowId::Restore, "Đưa về mặc định", "", vec![button(Action::RestoreDefaults, "Khôi phục")]),
            ],
        ),
        group(
            "Phiên bản",
            vec![
                plain(RowId::Version, &format!("MS Key {}", input.version), &input.update.status, vec![update]),
                toggle(input, Toggle::CheckUpdates, "Tự kiểm tra bản mới", ""),
                (input.system.os != Os::Linux)
                    .then(|| plain(RowId::Quit, "Thoát MS Key", "", vec![button(Action::Quit, "Thoát")]))
                    .flatten(),
            ],
        ),
    ]);
    groups
}

pub fn page_groups(page: Page, input: &ViewInput) -> Vec<GroupView> {
    match page {
        Page::Typing => typing_page(input),
        Page::Tone => tone_page(input),
        Page::Macros => macros_page(input),
        Page::Hotkeys => hotkeys_page(input),
        Page::Compat => compat_page(input),
        Page::System => system_page(input),
    }
}

fn save_error_group(reason: &str) -> GroupView {
    group(
        "",
        vec![plain(RowId::SaveError, "Chưa lưu được thay đổi", reason, vec![button(Action::RetrySave, "Thử lại")])],
    )
}

pub fn search_groups(query: &str, input: &ViewInput) -> Vec<GroupView> {
    let wanted = fold(query.trim());
    let mut found = Vec::new();
    for page in Page::ALL {
        for group in page_groups(page, input) {
            let rows: Vec<RowView> = group
                .rows
                .into_iter()
                .filter(|row| {
                    fold(&format!("{} {} {} {}", row.label, row.sub, group.title, page.label())).contains(&wanted)
                })
                .collect();
            if !rows.is_empty() {
                found.push(GroupView { title: format!("{} · {}", page.label(), group.title), rows });
            }
        }
    }
    if found.is_empty() {
        found.push(group("", vec![plain(RowId::NoMatch, "Không có cài đặt nào khớp", "", Vec::new())]));
    }
    found
}

pub fn shown_groups(page: Page, query: &str, input: &ViewInput) -> Vec<GroupView> {
    let mut groups = if query.trim().is_empty() { page_groups(page, input) } else { search_groups(query, input) };
    if let Some(reason) = input.save_error {
        groups.insert(0, save_error_group(reason));
    }
    groups
}

pub fn same_shape(shown: &[GroupView], next: &[GroupView]) -> bool {
    fn control_shape(a: &Control, b: &Control) -> bool {
        match (a, b) {
            (Control::Switch(_), Control::Switch(_)) => true,
            (Control::Choice { options: a, .. }, Control::Choice { options: b, .. }) => a == b,
            (Control::Segmented { options: a, .. }, Control::Segmented { options: b, .. }) => a == b,
            _ => a == b,
        }
    }
    shown.len() == next.len()
        && shown.iter().zip(next).all(|(a, b)| {
            a.title == b.title
                && a.rows.len() == b.rows.len()
                && a.rows.iter().zip(&b.rows).all(|(a, b)| {
                    a.id == b.id
                        && control_shape(&a.control, &b.control)
                        && a.sub.is_empty() == b.sub.is_empty()
                        && a.buttons.len() == b.buttons.len()
                        && a.buttons.iter().zip(&b.buttons).all(|(a, b)| a.action == b.action && a.icon == b.icon)
                })
        })
}
