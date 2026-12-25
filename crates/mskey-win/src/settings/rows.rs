use mskey_core::{Config, HotkeyAction};

use super::model::*;
use super::model::Page::{Compat, Hotkeys, Macros, System, Tones, Typing};

pub const WINDOWS: u8 = 1;
pub const MACOS: u8 = 2;
pub const LINUX: u8 = 4;
const EVERYWHERE: u8 = WINDOWS | MACOS | LINUX;
pub const THIS_SYSTEM: u8 = WINDOWS;

pub struct Row {
    pub page: Page,
    pub group: &'static str,
    pub label: &'static str,
    pub sub: &'static str,
    pub kind: Kind,
    pub buttons: &'static [Cmd],
    pub systems: u8,
}

const fn row(page: Page, group: &'static str, label: &'static str, sub: &'static str, kind: Kind) -> Row {
    Row { page, group, label, sub, kind, buttons: &[], systems: EVERYWHERE }
}

const fn switch(page: Page, group: &'static str, label: &'static str, sub: &'static str, toggle: Toggle) -> Row {
    row(page, group, label, sub, Kind::Toggle(toggle))
}

const fn choice(page: Page, group: &'static str, label: &'static str, choice: Choice) -> Row {
    row(page, group, label, "", Kind::Choice(choice))
}

const fn keys(page: Page, group: &'static str, label: &'static str, action: HotkeyAction) -> Row {
    row(page, group, label, "", Kind::Keys(action))
}

const fn plain(page: Page, group: &'static str, label: &'static str, info: Info, buttons: &'static [Cmd]) -> Row {
    Row { page, group, label, sub: "", kind: Kind::Plain(info), buttons, systems: EVERYWHERE }
}

const fn only(systems: u8, row: Row) -> Row {
    Row { systems, ..row }
}

const fn with_buttons(buttons: &'static [Cmd], row: Row) -> Row {
    Row { buttons, ..row }
}

const NO_HEADING: &str = "";
const G_TRY: &str = "Gõ thử";
const G_METHOD: &str = "Kiểu gõ";
const G_ACTIVE: &str = "Đang dùng";
const G_TONE: &str = "Bỏ dấu";
const G_SPELL: &str = "Chính tả";
const G_QUICK: &str = "Gõ nhanh";
const G_MACROS: &str = "Bảng gõ tắt";
const G_MACRO_USE: &str = "Cách dùng";
const G_SWITCH: &str = "Chuyển Việt / Anh";
const G_TOOLS: &str = "Công cụ";
const G_SEND: &str = "Cách gửi chữ";
const G_APPS: &str = "Trình duyệt và ứng dụng";
const G_ACCESS: &str = "Quyền";
const G_LOOK: &str = "Giao diện";
const G_START: &str = "Khởi động";
const G_DATA: &str = "Dữ liệu";
const G_VERSION: &str = "Phiên bản";

pub static ROWS: &[Row] = &[
    plain(Typing, NO_HEADING, "Chưa lưu được thay đổi", Info::SaveError, &[Cmd::RetrySave]),
    row(Typing, G_TRY, "Gõ thử", "", Kind::Try),
    row(Typing, G_METHOD, "Kiểu gõ", "", Kind::Segments),
    choice(Typing, G_ACTIVE, "Bảng mã", Choice::Charset),
    with_buttons(&[Cmd::SaveProfile, Cmd::DeleteProfile], choice(Typing, G_ACTIVE, "Hồ sơ", Choice::Profile)),
    plain(Typing, G_ACTIVE, "Phím của kiểu tự đặt", Info::CustomKeys, &[Cmd::EditCustomKeys]),
    switch(Tones, G_TONE, "Đặt dấu kiểu mới", "oà, uý", Toggle::ModernTone),
    switch(Tones, G_TONE, "Đặt dấu tự do", "gõ dấu ở cuối từ", Toggle::FreeTone),
    switch(Tones, G_TONE, "Viết hoa đầu câu", "", Toggle::AutoCapitalize),
    switch(Tones, G_SPELL, "Kiểm tra chính tả", "", Toggle::SpellingCheck),
    switch(Tones, G_SPELL, "Trả lại phím gốc khi từ sai", "", Toggle::AutoRestore),
    switch(Tones, G_SPELL, "Esc trả lại từ gốc", "", Toggle::EscRestore),
    switch(Tones, G_SPELL, "Bỏ qua từ kỹ thuật và code", "", Toggle::SmartCode),
    switch(Tones, G_SPELL, "Cho phép f, j, w, z", "", Toggle::AllowFjwz),
    only(MACOS | LINUX, switch(Tones, G_SPELL, "Sửa tiếp từ trước con trỏ", "", Toggle::ReeditWord)),
    plain(Tones, G_SPELL, "Từ điển cá nhân", Info::Dictionary, &[Cmd::OpenDictionary]),
    switch(Tones, G_QUICK, "w thành ư", "", Toggle::QuickW),
    switch(Tones, G_QUICK, "[ thành ơ, ] thành ư", "", Toggle::QuickBrackets),
    switch(Tones, G_QUICK, "Phụ âm kép", "cc → ch, tt → th", Toggle::QuickTelex),
    switch(Tones, G_QUICK, "Phụ âm đầu", "f → ph, j → gi, w → qu", Toggle::QuickStart),
    switch(Tones, G_QUICK, "Phụ âm cuối", "g → ng, h → nh, k → ch", Toggle::QuickEnd),
    row(Macros, G_MACROS, "", "", Kind::Macro(0)),
    row(Macros, G_MACROS, "", "", Kind::Macro(1)),
    row(Macros, G_MACROS, "", "", Kind::Macro(2)),
    row(Macros, G_MACROS, "", "", Kind::Macro(3)),
    row(Macros, G_MACROS, "", "", Kind::Macro(4)),
    plain(Macros, G_MACROS, "Đã xoá", Info::MacroUndo, &[Cmd::UndoMacroDelete]),
    plain(
        Macros,
        G_MACROS,
        "Chưa có mục nào",
        Info::MacroFooter,
        &[Cmd::OpenMacros, Cmd::AddMacro, Cmd::ImportMacros, Cmd::ExportMacros],
    ),
    switch(Macros, G_MACRO_USE, "Bật gõ tắt", "", Toggle::MacroEnabled),
    switch(Macros, G_MACRO_USE, "Dùng cả khi gõ Tiếng Anh", "", Toggle::MacroEnglish),
    switch(Macros, G_MACRO_USE, "Chỉ bung khi bấm Tab", "", Toggle::MacroTabOnly),
    choice(Hotkeys, G_SWITCH, "Phím chuyển", Choice::SwitchKey),
    keys(Hotkeys, G_SWITCH, "Phím tự chọn", HotkeyAction::SwitchLanguage),
    choice(Hotkeys, G_SWITCH, "Giữ để gõ Tiếng Anh", Choice::HoldEnglish),
    switch(Hotkeys, G_SWITCH, "Bấm nhanh Caps Lock để chuyển", "", Toggle::QuickCapsLock),
    keys(Hotkeys, G_TOOLS, "Chuyển mã clipboard", HotkeyAction::ClipboardConvert),
    keys(Hotkeys, G_TOOLS, "Chuyển đổi vùng chọn", HotkeyAction::ConvertSelection),
    keys(Hotkeys, G_TOOLS, "Hoàn tác từ vừa gõ", HotkeyAction::UndoLastWord),
    plain(Hotkeys, G_TOOLS, "Bảng chuyển mã", Info::Converter, &[Cmd::OpenConverter]),
    choice(Compat, G_SEND, "Cơ chế", Choice::Mechanism),
    choice(Compat, G_SEND, "Độ trễ", Choice::Delay),
    switch(Compat, G_SEND, "Gửi qua clipboard", "", Toggle::ClipboardSend),
    switch(Compat, G_SEND, "Dán bằng Shift + Insert", "", Toggle::ShiftInsert),
    switch(Compat, G_SEND, "Gửi phím chuẩn", "", Toggle::StandardSend),
    switch(Compat, G_APPS, "Sửa lỗi gợi ý, cách 1", "Chrome, Edge, Terminal", Toggle::Suggest1),
    switch(Compat, G_APPS, "Sửa lỗi gợi ý, cách 2", "", Toggle::Suggest2),
    switch(Compat, G_APPS, "Tắt khi bàn phím không phải US", "", Toggle::NonUsLayout),
    only(
        MACOS,
        Row {
            sub: "Cần để gõ Tiếng Việt trong ứng dụng khác",
            ..plain(System, G_ACCESS, "Quyền Trợ năng", Info::Accessibility, &[Cmd::GrantAccess])
        },
    ),
    choice(System, G_LOOK, "Màu", Choice::Theme),
    switch(System, G_LOOK, "Hiện khung V/E khi chuyển", "", Toggle::SwitchOsd),
    switch(System, G_LOOK, "Hiện V/E cạnh con trỏ", "", Toggle::CaretOsd),
    switch(System, G_LOOK, "Âm báo khi chuyển", "", Toggle::Beep),
    switch(System, G_START, "Khởi động cùng máy", "", Toggle::AutoStart),
    switch(System, G_START, "Mở cửa sổ này khi khởi động", "", Toggle::ShowOnStartup),
    only(WINDOWS, switch(System, G_START, "Chạy với quyền Admin", "", Toggle::RunAsAdmin)),
    only(WINDOWS, plain(System, G_START, "Mở lại với quyền Admin", Info::Relaunch, &[Cmd::RelaunchAdmin])),
    plain(System, G_DATA, "Đồng bộ giữa các máy", Info::Sync, &[Cmd::PickSyncFile, Cmd::StopSync]),
    plain(System, G_DATA, "Sao lưu", Info::Backup, &[Cmd::ImportBackup, Cmd::ExportBackup]),
    plain(System, G_DATA, "Lấy cài đặt từ EVKey", Info::Evkey, &[Cmd::ImportEvkey]),
    plain(System, G_DATA, "Thư mục cấu hình", Info::ConfigDir, &[Cmd::OpenConfigDir]),
    plain(System, G_DATA, "Đưa về mặc định", Info::Defaults, &[Cmd::RestoreDefaults]),
    plain(System, G_VERSION, "MS Key", Info::Version, &[Cmd::CheckUpdate]),
    switch(System, G_VERSION, "Tự kiểm tra bản mới", "", Toggle::CheckUpdates),
    only(WINDOWS | MACOS, plain(System, G_VERSION, "Thoát MS Key", Info::Quit, &[Cmd::Quit])),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateUi {
    pub busy: bool,
    pub button: String,
    pub status: String,
}

impl Default for UpdateUi {
    fn default() -> Self {
        Self { busy: false, button: CHECK_UPDATE_LABEL.to_string(), status: String::new() }
    }
}

pub struct Facts<'a> {
    pub cfg: &'a Config,
    pub elevated: bool,
    pub save_error: Option<&'a str>,
    pub deleted_macro: Option<&'a str>,
    pub update: &'a UpdateUi,
}

impl Facts<'_> {
    pub fn shows(&self, row: &Row) -> bool {
        if row.systems & THIS_SYSTEM == 0 {
            return false;
        }
        match row.kind {
            Kind::Plain(Info::SaveError) => self.save_error.is_some(),
            Kind::Plain(Info::MacroUndo) => self.deleted_macro.is_some(),
            Kind::Plain(Info::Relaunch) => self.cfg.run_as_admin && !self.elevated,
            Kind::Macro(slot) => slot < self.cfg.macros.len().min(QUICK_MACROS),
            _ => true,
        }
    }

    pub fn shows_button(&self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::DeleteProfile => has_custom_profile(self.cfg),
            Cmd::StopSync => !self.cfg.sync_config_path.trim().is_empty(),
            _ => true,
        }
    }

    pub fn label(&self, row: &Row) -> String {
        match row.kind {
            Kind::Plain(Info::Version) => concat!("MS Key ", env!("CARGO_PKG_VERSION")).to_string(),
            Kind::Plain(Info::MacroFooter) if !self.cfg.macros.is_empty() => format!("{} mục", self.cfg.macros.len()),
            Kind::Plain(Info::MacroUndo) => format!("Đã xoá {}", self.deleted_macro.unwrap_or_default()),
            Kind::Macro(slot) => self.cfg.macros.get(slot).map(|entry| one_line(&entry.expansion)).unwrap_or_default(),
            _ => row.label.to_string(),
        }
    }

    pub fn sub(&self, row: &Row) -> String {
        match row.kind {
            Kind::Plain(Info::SaveError) => self.save_error.unwrap_or_default().to_string(),
            Kind::Plain(Info::Dictionary) => format!("{} từ", self.cfg.user_dict_words.len()),
            Kind::Plain(Info::Sync) => match self.cfg.sync_config_path.trim() {
                "" => "Chưa chọn".to_string(),
                path => path.to_string(),
            },
            Kind::Plain(Info::Version) => self.update.status.clone(),
            _ => row.sub.to_string(),
        }
    }

    pub fn button_label(&self, cmd: Cmd) -> String {
        match cmd {
            Cmd::CheckUpdate => self.update.button.clone(),
            _ => cmd.label().to_string(),
        }
    }

    pub fn button_name(&self, cmd: Cmd, row: &Row) -> String {
        let about = match row.kind {
            Kind::Plain(Info::MacroFooter) => row.group.to_string(),
            Kind::Plain(Info::MacroUndo) => self.label(row),
            Kind::Plain(Info::SaveError) => "lưu thay đổi".to_string(),
            _ => row.label.to_string(),
        };
        let label = self.button_label(cmd);
        let (said, rest) = (label.to_lowercase(), about.to_lowercase());
        if said.contains(&rest) {
            return unprefixed(&label);
        }
        let repeated = rest.split(' ').next().filter(|first| said.ends_with(first)).map_or(0, str::len);
        let about: String = about.chars().skip(rest[..repeated].chars().count()).collect();
        unprefixed(&format!("{label} {}", about.trim_start()))
    }
}

pub fn one_line(text: &str) -> String {
    const SHOWN: usize = 200;
    let (mut line, mut count, mut gap) = (String::new(), 0, false);
    for ch in text.chars() {
        if ch.is_whitespace() {
            gap = count > 0;
            continue;
        }
        if count >= SHOWN {
            line.push('…');
            break;
        }
        if gap {
            line.push(' ');
            count += 1;
            gap = false;
        }
        line.push(ch);
        count += 1;
    }
    line
}

pub fn unprefixed(text: &str) -> String {
    text.replace('&', "&&")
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
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|ch| !('\u{0300}'..='\u{036F}').contains(ch))
        .map(|ch| GROUPS.iter().find(|(marked, _)| marked.contains(ch)).map_or(ch, |(_, plain)| *plain))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    Page(Page),
    Search(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub rows: Vec<usize>,
}

fn searchable(row: &Row) -> bool {
    !matches!(row.kind, Kind::Try | Kind::Macro(_) | Kind::Plain(Info::SaveError | Info::MacroUndo))
}

fn matches(row: &Row, facts: &Facts, query: &str) -> bool {
    let (label, sub) = (facts.label(row), facts.sub(row));
    searchable(row) && fold(&format!("{label} {sub} {} {}", row.group, row.page.title())).contains(query)
}

pub fn sections(scope: &Scope, facts: &Facts) -> Vec<Section> {
    let mut found: Vec<(Page, &str, Section)> = Vec::new();
    for (idx, row) in ROWS.iter().enumerate() {
        if !facts.shows(row) {
            continue;
        }
        let banner = row.kind == Kind::Plain(Info::SaveError);
        let wanted = banner
            || match scope {
                Scope::Page(page) => row.page == *page,
                Scope::Search(query) => matches(row, facts, query),
            };
        if !wanted {
            continue;
        }
        let known = found.iter_mut().find(|(page, group, _)| (*page == row.page || banner) && *group == row.group);
        match known {
            Some((_, _, section)) => section.rows.push(idx),
            None => {
                let title = match scope {
                    Scope::Search(_) if !banner => format!("{} · {}", row.page.title(), row.group),
                    _ => row.group.to_string(),
                };
                found.push((row.page, row.group, Section { title, rows: vec![idx] }));
            }
        }
    }
    found.into_iter().map(|(_, _, section)| section).collect()
}

pub fn scope_of(page: Page, typed: &str) -> Scope {
    match fold(typed.trim()) {
        query if query.is_empty() => Scope::Page(page),
        query => Scope::Search(query),
    }
}
