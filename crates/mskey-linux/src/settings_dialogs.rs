use std::fs;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;

use mskey_core::{Config, HotkeyAction};

use crate::config_store::{adopt_sync_file, config_dir, export_config_json};
use crate::gtk_dialogs::{
    capture_hotkey_dialog, pick_and_import_evkey_tree, pick_file_path, pick_sync_file_path,
    show_converter_dialog,
};
use crate::gtk_dialogs_edit::{show_custom_keymap_dialog, show_macro_dialog};
use crate::gtk_dict::show_user_dict_dialog;
use crate::gtk_ffi::GtkWindow;
use crate::gtk_helpers::{is_hosting_dialogs, show_confirm_modal};
use crate::gtk_modal::{PromptField, accept_any, prompt_fields};
use crate::linux_extra::{expansion_from_entry_text, import_json_over, import_macro_text, read_text_file, store_macro};
use crate::settings_actions::{after_change, mutate, notice};
use crate::settings_model::hotkey_of;
use crate::settings_pages::{Action, one_line};
use crate::settings_state::{MacroAdd, macro_add_plan, profile_to_update};
use crate::settings_ui::with_app;

fn context() -> Option<(*mut GtkWindow, Config)> {
    with_app(|app| (app.is_live || is_hosting_dialogs()).then(|| (app.chrome.win, app.state.cfg.clone()))).flatten()
}

fn commit(base: &Config, edited: &Config) {
    with_app(|app| {
        let before = app.state.commit(base, edited);
        after_change(app, &before);
    });
}

fn edit_in_dialog(show: impl FnOnce(*mut GtkWindow, &mut Config) -> bool) {
    if let Some((win, base)) = context() {
        let mut edited = base.clone();
        if show(win, &mut edited) {
            commit(&base, &edited);
        }
    }
}

pub fn capture_hotkey(action: HotkeyAction) {
    let Some((win, cfg)) = context() else {
        return;
    };
    let Some(combo) = capture_hotkey_dialog(win, hotkey_of(&cfg, action)) else {
        return;
    };
    let refusal = with_app(|app| match app.state.set_hotkey(action, combo) {
        Ok(before) => {
            after_change(app, &before);
            None
        }
        Err(reason) => Some(reason),
    });
    if let Some(Some(reason)) = refusal {
        notice("Phím tắt", &reason);
    }
}

fn save_profile(win: *mut GtkWindow, cfg: &Config) {
    let current = profile_to_update(cfg);
    let field = PromptField { label: "Tên hồ sơ", placeholder: "Công việc", initial: &current, is_required: true };
    let asked = prompt_fields(win, "Lưu hồ sơ", &[field], "Lưu", accept_any());
    let name = asked.and_then(|mut fields| fields.pop()).map(|name| name.trim().to_string());
    if let Some(name) = name.filter(|name| !name.is_empty()) {
        mutate(|state| {
            state.save_profile(&name);
        });
    }
}

fn delete_profile(win: *mut GtkWindow, cfg: &Config) {
    let question = format!("Xoá hồ sơ “{}”? Cài đặt đang dùng được giữ nguyên.", cfg.active_profile.trim());
    if show_confirm_modal(win, "Xoá hồ sơ", &question, "Xoá") {
        mutate(|state| {
            state.delete_profile();
        });
    }
}

fn add_macro(win: *mut GtkWindow, base: &Config) {
    const TITLE: &str = "Thêm mục gõ tắt";
    let fields = [
        PromptField { label: "Từ viết tắt", placeholder: "vn", initial: "", is_required: true },
        PromptField { label: "Nội dung thay thế", placeholder: "Việt Nam", initial: "", is_required: true },
    ];
    let macros = base.macros.clone();
    let check = move |dialog: *mut GtkWindow, typed: &[String]| match macro_add_plan(&macros, &typed[0], &typed[1]) {
        MacroAdd::Adds => Ok(()),
        MacroAdd::Refused { field, reason } => Err((field, reason)),
        MacroAdd::Replaces { shortcut, current } => {
            let question =
                format!("“{shortcut}” đang được thay bằng “{}”. Thay bằng nội dung mới?", one_line(&current));
            if show_confirm_modal(dialog, TITLE, &question, "Thay thế") { Ok(()) } else { Err((0, String::new())) }
        }
    };
    let Some(typed) = prompt_fields(win, TITLE, &fields, "Thêm", Rc::new(check)) else {
        return;
    };
    let mut edited = base.clone();
    if store_macro(&mut edited.macros, typed[0].trim(), expansion_from_entry_text(&typed[1])).is_ok() {
        commit(base, &edited);
    }
}

fn import_macros(win: *mut GtkWindow, base: &Config) {
    const TITLE: &str = "Nhập bảng gõ tắt (.txt)";
    let Some(path) = pick_file_path(win, TITLE, false, "") else {
        return;
    };
    let message = match read_text_file(Path::new(&path)) {
        Ok(raw) => {
            let mut edited = base.clone();
            let (has_entries, message) = import_macro_text(&mut edited.macros, &raw);
            if has_entries {
                commit(base, &edited);
            }
            message
        }
        Err(err) => format!("Không nhập được bảng gõ tắt. {err}"),
    };
    notice(TITLE, &message);
}

fn export_macros(win: *mut GtkWindow, cfg: &Config) {
    const TITLE: &str = "Xuất bảng gõ tắt (.txt)";
    let Some(path) = pick_file_path(win, TITLE, true, "macros.txt") else {
        return;
    };
    let message = match fs::write(&path, cfg.format_macro_text()) {
        Ok(()) => format!("Đã xuất {} mục gõ tắt ra {path}.", cfg.macros.len()),
        Err(err) => format!("Không xuất được bảng gõ tắt. {err}"),
    };
    notice(TITLE, &message);
}

fn pick_sync(win: *mut GtkWindow, base: &Config) {
    let Some(path) = pick_sync_file_path(win, &base.sync_config_path) else {
        return;
    };
    match adopt_sync_file(base, &path) {
        Ok(edited) => commit(base, &edited),
        Err(reason) => {
            notice("MS Key", &format!("Không dùng được tệp đồng bộ, tệp được giữ nguyên. {reason}"));
        }
    }
}

fn import_backup(win: *mut GtkWindow, base: &Config) {
    const TITLE: &str = "Nhập cấu hình JSON";
    let Some(path) = pick_file_path(win, TITLE, false, "") else {
        return;
    };
    let message = match read_text_file(Path::new(&path)).and_then(|raw| import_json_over(base, &raw)) {
        Ok((imported, lossy)) => {
            let mut message = format!(
                "Đã nhập cấu hình, tổng cộng {} mục gõ tắt và {} từ trong từ điển.",
                imported.macros.len(),
                imported.user_dict_words.len()
            );
            if lossy {
                message.push_str(" Vài mục không đọc được đã bị bỏ qua.");
            }
            commit(base, &imported);
            message
        }
        Err(err) => format!("Không nhập được cấu hình. {err}"),
    };
    notice(TITLE, &message);
}

fn export_backup(win: *mut GtkWindow, cfg: &Config) {
    const TITLE: &str = "Xuất cấu hình JSON";
    let Some(path) = pick_file_path(win, TITLE, true, "mskey-config.json") else {
        return;
    };
    let message = match export_config_json(Path::new(&path), cfg) {
        Ok(()) => format!("Đã xuất cấu hình ra {path}."),
        Err(err) => format!("Không xuất được cấu hình. {err}"),
    };
    notice(TITLE, &message);
}

fn import_evkey(win: *mut GtkWindow, base: &Config) {
    const TITLE: &str = "Nhập cấu hình EVKey";
    match pick_and_import_evkey_tree(win, base) {
        Some(Ok(edited)) => {
            let added = edited.macros.len().saturating_sub(base.macros.len());
            commit(base, &edited);
            notice(TITLE, &format!("Đã nhập cấu hình EVKey, thêm {added} mục gõ tắt."));
        }
        Some(Err(err)) => notice(TITLE, &format!("Không nhập được cấu hình. {err}")),
        None => {}
    }
}

fn restore_defaults(win: *mut GtkWindow) {
    const QUESTION: &str = "Đưa mọi cài đặt về mặc định? Bảng gõ tắt, từ điển cá nhân, hồ sơ và tệp đồng bộ được giữ nguyên.";
    if show_confirm_modal(win, "Đưa về mặc định", QUESTION, "Khôi phục") {
        mutate(|state| {
            state.restore_defaults();
        });
    }
}

pub fn run(action: Action) {
    let Some((win, cfg)) = context() else {
        return;
    };
    match action {
        Action::SaveProfile => save_profile(win, &cfg),
        Action::DeleteProfile => delete_profile(win, &cfg),
        Action::EditKeys => edit_in_dialog(show_custom_keymap_dialog),
        Action::OpenDict => edit_in_dialog(show_user_dict_dialog),
        Action::MacroOpen => edit_in_dialog(show_macro_dialog),
        Action::MacroAdd => add_macro(win, &cfg),
        Action::MacroImport => import_macros(win, &cfg),
        Action::MacroExport => export_macros(win, &cfg),
        Action::OpenConverter => show_converter_dialog(win),
        Action::SyncPick => pick_sync(win, &cfg),
        Action::BackupImport => import_backup(win, &cfg),
        Action::BackupExport => export_backup(win, &cfg),
        Action::EvkeyImport => import_evkey(win, &cfg),
        Action::OpenConfigDir => {
            let dir = config_dir();
            let _ = fs::create_dir_all(&dir);
            let _ = Command::new("xdg-open").arg(dir).spawn();
        }
        Action::RestoreDefaults => restore_defaults(win),
        _ => {}
    }
}
