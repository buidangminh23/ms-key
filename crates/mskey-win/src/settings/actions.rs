use mskey_core::{Config, HotkeyAction, ThemeMode};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyWindow, IsWindowVisible, PostMessageW};

use super::model::{Choice, Cmd, Kind, ROWS, Toggle, delete_active_profile, hotkey_of, set_hotkey};
use super::{Role, open_page, with_view, with_view_mut};
use crate::dialog_helpers::{combo_index, format_hotkey};
use crate::platform::{is_elevated, relaunch_as_admin, save_config, sync_startup_setting_in_background};
use crate::state::{WM_APP_TOGGLE_VE, with_state};
use crate::ui_actions::{edit_config, startup_differs};

const CBN_SELCHANGE: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Toggle(Toggle),
    Pick(Choice, usize),
    Theme(ThemeMode),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Effect {
    pub caret: bool,
    pub startup: bool,
}

pub fn apply_change(change: Change, cfg: &mut Config) -> Option<Effect> {
    let before = cfg.clone();
    let changed = match change {
        Change::Toggle(toggle) => {
            toggle.set(cfg, !toggle.get(&before));
            true
        }
        Change::Pick(choice, at) => choice.select(cfg, at),
        Change::Theme(mode) => {
            cfg.theme = mode;
            before.theme != mode
        }
    };
    changed.then(|| Effect {
        caret: matches!(change, Change::Toggle(Toggle::CaretOsd) | Change::Pick(Choice::Profile, _)),
        startup: startup_differs(&before, cfg),
    })
}

fn refusal(change: Change, cfg: &Config) -> Option<String> {
    let Change::Pick(Choice::SwitchKey, at) = change else {
        return None;
    };
    let preset = Choice::switch_preset_at(at)?;
    let shown = cfg.switch_preset_combo(preset).map(format_hotkey).unwrap_or_default();
    cfg.switch_preset_refusal(preset, &shown)
}

pub fn commit(
    change: Change,
    edit: impl FnOnce(&mut dyn FnMut(&mut Config) -> bool) -> Option<Config>,
    sync_startup: impl FnOnce(bool, bool),
) -> Result<Option<Effect>, String> {
    let mut refused = None;
    let mut effect = None;
    let edited = edit(&mut |cfg| {
        refused = refusal(change, cfg);
        if refused.is_none() {
            effect = apply_change(change, cfg);
        }
        effect.is_some()
    });
    if let Some(reason) = refused {
        return Err(reason);
    }
    if let (Some(cfg), Some(Effect { startup: true, .. })) = (&edited, &effect) {
        sync_startup(cfg.auto_start, cfg.run_as_admin);
    }
    Ok(effect)
}

fn refresh(host: HWND) {
    crate::ui::refresh_ui_and_tray(host);
}

fn change(host: HWND, change: Change) {
    match commit(change, |edit| edit_config(edit), sync_startup_setting_in_background) {
        Ok(Some(Effect { caret: true, .. })) => {
            crate::ui_osd::update_caret_osd(with_state(|st| st.effective_vietnamese()));
        }
        Ok(_) => {}
        Err(reason) => crate::trace_win::warn(host, &reason),
    }
    refresh(host);
}

fn capture(host: HWND, action: HotkeyAction) {
    let current = with_state(|st| hotkey_of(st.engine.config(), action));
    let title = ROWS.iter().find(|row| row.kind == Kind::Keys(action)).map_or("Phím tắt", |row| row.label);
    let Some(combo) = crate::dialog_convert::capture_hotkey_dialog(host, title, current) else {
        return;
    };
    let refused = with_state(|st| st.engine.config().hotkey_refusal(action, combo, &format_hotkey(combo)));
    if let Some(reason) = refused {
        crate::trace_win::warn(host, &reason);
        return;
    }
    edit_config(|cfg| {
        set_hotkey(cfg, action, combo);
        true
    });
    refresh(host);
}

fn focus(role: Role) {
    if let Some(ctl) = with_view(|view| view.ctl_of(role)).flatten()
        && unsafe { IsWindowVisible(ctl.hwnd) } != 0
    {
        unsafe { SetFocus(ctl.hwnd) };
    }
}

fn delete_macro(host: HWND, slot: usize) {
    let shown = with_view(|view| view.cfg.macros.get(slot).map(|entry| (slot, entry.shortcut.clone()))).flatten();
    let Some(shown) = shown else {
        return;
    };
    let mut removed = None;
    edit_config(|cfg| {
        if let Some(at) = crate::dialogs::locate_macro(&cfg.macros, &shown) {
            removed = Some((at, cfg.macros.remove(at)));
        }
        removed.is_some()
    });
    let deleted = removed.is_some();
    with_view_mut(|view| view.deleted.extend(removed));
    refresh(host);
    if deleted {
        focus(Role::Button(Cmd::UndoMacroDelete));
    }
}

fn undo_macro_delete(host: HWND) {
    let Some((slot, entry)) = with_view(|view| view.deleted.last().cloned()).flatten() else {
        return;
    };
    let mut taken = false;
    edit_config(|cfg| {
        let key = mskey_core::MacroEntry::key(&entry.shortcut);
        taken = cfg.macros.iter().any(|other| mskey_core::MacroEntry::key(&other.shortcut) == key);
        if !taken {
            cfg.macros.insert(slot.min(cfg.macros.len()), entry.clone());
        }
        !taken
    });
    if taken {
        refresh(host);
        let shortcut = &entry.shortcut;
        crate::trace_win::warn(
            host,
            &format!(
                "Chưa hoàn tác được vì bảng gõ tắt đã có mục “{shortcut}” khác. \
                 Hãy xoá hoặc đổi tên mục đó rồi bấm Hoàn tác lại."
            ),
        );
        return;
    }
    let left = with_view_mut(|view| {
        view.deleted.pop();
        view.deleted.len()
    });
    refresh(host);
    focus(if left == Some(0) { Role::MacroDelete(slot) } else { Role::Button(Cmd::UndoMacroDelete) });
}

fn save_profile(host: HWND) {
    let current = with_state(|st| st.engine.config().active_profile.clone());
    if let Some(name) = crate::dialogs::prompt_profile_name_dialog(host, &current) {
        edit_config(|cfg| {
            cfg.save_current_as_profile(&name);
            true
        });
    }
}

fn delete_profile(host: HWND) {
    let name = with_state(|st| st.engine.config().active_profile.clone());
    if crate::ui::confirm(host, &format!("Xoá hồ sơ “{name}”?\n\nCác tùy chọn đang dùng được giữ nguyên.")) {
        edit_config(delete_active_profile);
    }
}

fn run(host: HWND, cmd: Cmd) {
    match cmd {
        Cmd::RetrySave => save_config(),
        Cmd::SaveProfile => save_profile(host),
        Cmd::DeleteProfile => delete_profile(host),
        Cmd::EditCustomKeys => crate::dialog_custom::show_custom_keymap_dialog(host),
        Cmd::OpenDictionary => crate::ui_extras::show_user_dict_dialog(host),
        Cmd::UndoMacroDelete => return undo_macro_delete(host),
        Cmd::OpenMacros | Cmd::AddMacro => crate::dialogs::show_macro_dialog(host),
        Cmd::ImportMacros => crate::dialogs::import_macros_txt(host),
        Cmd::ExportMacros => crate::dialogs::export_macros_txt(host),
        Cmd::OpenConverter => crate::dialog_convert::show_converter_dialog(host),
        Cmd::RelaunchAdmin => {
            if !is_elevated() && relaunch_as_admin(true) {
                unsafe { DestroyWindow(host) };
            }
            return;
        }
        Cmd::GrantAccess => return,
        Cmd::PickSyncFile => return crate::ui::pick_sync_file(host),
        Cmd::StopSync => return crate::ui::use_sync_file(host, ""),
        Cmd::ImportBackup => {
            crate::ui_actions::import_json_backup_dialog(host);
        }
        Cmd::ExportBackup => crate::ui_actions::export_json_backup_dialog(host),
        Cmd::ImportEvkey => crate::ui_actions::import_evkey_tree_via_dialog(host),
        Cmd::OpenConfigDir => crate::ui_actions::open_config_directory(host),
        Cmd::RestoreDefaults => crate::ui::restore_defaults(host),
        Cmd::CheckUpdate => return crate::update_win::check_for_updates_async(host, false),
        Cmd::Quit => {
            unsafe { DestroyWindow(host) };
            return;
        }
    }
    refresh(host);
}

pub fn perform(host: HWND, id: u16, code: u16) {
    let Some(Some((ctl, dark))) = with_view(|view| view.ctl(id).map(|ctl| (ctl, view.pal.dark))) else {
        return;
    };
    match ctl.role {
        Role::Nav(page) => open_page(host, page),
        Role::Mode => unsafe {
            PostMessageW(host, WM_APP_TOGGLE_VE, 0, 0);
        },
        Role::Theme => change(host, Change::Theme(if dark { ThemeMode::Light } else { ThemeMode::Dark })),
        Role::Switch(toggle) => change(host, Change::Toggle(toggle)),
        Role::Combo(choice) if code == CBN_SELCHANGE => change(host, Change::Pick(choice, combo_index(ctl.hwnd))),
        Role::Segment(at) => change(host, Change::Pick(Choice::Method, at)),
        Role::Keys(action) => capture(host, action),
        Role::MacroDelete(slot) => delete_macro(host, slot),
        Role::Button(cmd) => run(host, cmd),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mskey_core::{HotkeyCombo, SwitchPreset};

    fn press(change: Change, cfg: &mut Config) -> Result<Option<Effect>, String> {
        let edit = |apply: &mut dyn FnMut(&mut Config) -> bool| apply(cfg).then(|| cfg.clone());
        commit(change, edit, |_, _| {})
    }

    #[test]
    fn startup_switches_reach_windows_at_once() {
        for toggle in [Toggle::AutoStart, Toggle::RunAsAdmin] {
            let effect = apply_change(Change::Toggle(toggle), &mut Config::default());
            assert_eq!(effect, Some(Effect { startup: true, ..Effect::default() }));
        }
        assert_eq!(apply_change(Change::Toggle(Toggle::Beep), &mut Config::default()), Some(Effect::default()));
        let caret = apply_change(Change::Toggle(Toggle::CaretOsd), &mut Config::default());
        assert_eq!(caret, Some(Effect { caret: true, startup: false }));
        let same = Config::default().theme;
        assert_eq!(apply_change(Change::Theme(same), &mut Config::default()), None);
        assert_eq!(apply_change(Change::Pick(Choice::Charset, 0), &mut Config::default()), None);
    }

    #[test]
    fn a_startup_switch_updates_windows_with_the_new_values() {
        let press = |toggle| {
            let mut cfg = Config { auto_start: false, run_as_admin: false, ..Config::default() };
            let mut synced = None;
            let edit = |apply: &mut dyn FnMut(&mut Config) -> bool| apply(&mut cfg).then(|| cfg.clone());
            let effect = commit(Change::Toggle(toggle), edit, |auto_start, as_admin| synced = Some((auto_start, as_admin)));
            assert!(effect.unwrap().is_some());
            synced
        };
        assert_eq!(press(Toggle::AutoStart), Some((true, false)));
        assert_eq!(press(Toggle::RunAsAdmin).map(|(_, as_admin)| as_admin), Some(true));
        assert_eq!(press(Toggle::Beep), None);
    }

    #[test]
    fn a_switch_preset_used_by_another_hotkey_is_refused() {
        let custom = HotkeyCombo { key_code: 0x4B, ..HotkeyCombo::ALT_Z };
        for (at, preset, combo) in [
            (1, SwitchPreset::AltZ, HotkeyCombo::ALT_Z),
            (2, SwitchPreset::CtrlSpace, HotkeyCombo::CTRL_SPACE),
            (4, SwitchPreset::Custom, custom),
        ] {
            let free = Config { switch_preset: SwitchPreset::CtrlShift, custom_switch_hotkey: custom, ..Config::default() };
            let mut taken = Config { convert_selection_hotkey: combo, ..free.clone() };
            let before = taken.clone();
            let expected = taken.hotkey_refusal(HotkeyAction::SwitchLanguage, combo, &format_hotkey(combo));
            assert!(expected.is_some());
            assert_eq!(press(Change::Pick(Choice::SwitchKey, at), &mut taken).err(), expected);
            assert_eq!(taken, before);

            let mut free = free;
            assert!(press(Change::Pick(Choice::SwitchKey, at), &mut free).unwrap().is_some());
            assert_eq!(free.switch_preset, preset);
        }
        let mut taken = Config { convert_selection_hotkey: HotkeyCombo::ALT_Z, ..Config::default() };
        assert!(press(Change::Pick(Choice::SwitchKey, 3), &mut taken).is_ok());
        assert_eq!(taken.switch_preset, SwitchPreset::ShiftShift);
    }
}
