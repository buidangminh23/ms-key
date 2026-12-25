use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::os::raw::c_int;
use std::ptr;

use mskey_core::{Config, ThemeMode};

use crate::config_store::{save_last_esc_word, sync_linux_autostart};
use crate::gio_ffi::{cstr, g_idle_add, gdk_beep};
use crate::gtk_ffi::{
    GdkEventKey, GtkWidget, gtk_combo_box_get_active, gtk_editable_delete_selection,
    gtk_editable_get_position, gtk_editable_get_selection_bounds, gtk_editable_set_position, gtk_entry_set_text,
    gtk_main_level, gtk_switch_get_active, gtk_toggle_button_get_active, gtk_widget_grab_focus, gtk_window_close,
};
use crate::gtk_helpers::{
    is_hosting_dialogs, read_clipboard_gtk, read_entry, show_confirm_modal, show_info_modal,
};
use crate::keyval::{
    IBUS_CONTROL_MASK, IBUS_MOD1_MASK, IBUS_MOD4_MASK, KEY_ESCAPE, is_modifier_keyval,
};
use crate::system_theme::SystemTheme;
use crate::linux_extra::show_linux_switch_osd;
use crate::settings_model::{Choice, Page};
use crate::settings_page::untag;
use crate::settings_pages::{Action, RowId};
use crate::settings_state::SettingsState;
use crate::gtk_theme::apply_settings_theme;
use crate::settings_ui::{App, is_syncing, ui_scale, with_app};
use crate::settings_window::{apply_theme, refresh};
use crate::try_typing::{TryEdit, is_tab_keyval, try_engine, type_key, wants_clipboard};

const SYSTEM_THEME_TICKS: u32 = 4;

thread_local! {
    static NOTICES: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
    static LAST_NOTICE: RefCell<Option<String>> = const { RefCell::new(None) };
    static POLL_TICK: Cell<u32> = const { Cell::new(0) };
}

pub fn last_notice() -> Option<String> {
    LAST_NOTICE.with_borrow_mut(Option::take)
}

pub fn notice(title: &str, message: &str) {
    LAST_NOTICE.set(Some(message.to_string()));
    if let Some((win, true)) = with_app(|app| (app.chrome.win, app.is_live || is_hosting_dialogs())) {
        show_info_modal(win, title, message);
    }
}

pub const UNSAVED_TITLE: &str = "Chưa lưu được thay đổi";
pub const UNSAVED_CLOSE: &str = "Vẫn đóng";

pub fn may_close() -> bool {
    let blocked = with_app(|app| {
        if !app.state.has_unsaved_changes() {
            return None;
        }
        let reason = app.state.close_blocker();
        refresh(app);
        reason.map(|reason| (app.chrome.win, reason))
    });
    match blocked.flatten() {
        Some((win, reason)) => {
            let question = format!("{reason} Nếu đóng cửa sổ bây giờ, các thay đổi chưa lưu sẽ mất.");
            show_confirm_modal(win, UNSAVED_TITLE, &question, UNSAVED_CLOSE)
        }
        None => true,
    }
}

pub unsafe extern "C" fn on_window_delete(_: *mut GtkWidget, _: *mut c_void, _: *mut c_void) -> c_int {
    c_int::from(!may_close())
}

pub unsafe extern "C" fn on_close_click(_: *mut GtkWidget, _: *mut c_void) {
    if let Some(win) = with_app(|app| app.chrome.win) {
        unsafe { gtk_window_close(win) };
    }
}

unsafe extern "C" fn on_notices(_: *mut c_void) -> c_int {
    if unsafe { gtk_main_level() } > 1 {
        return 1;
    }
    for (title, message) in NOTICES.take() {
        notice(&title, &message);
    }
    0
}

pub fn notice_later(title: &str, message: &str) {
    LAST_NOTICE.set(Some(message.to_string()));
    let is_first = NOTICES.with_borrow_mut(|list| {
        list.push((title.to_string(), message.to_string()));
        list.len() == 1
    });
    if is_first {
        unsafe { g_idle_add(Some(on_notices), ptr::null_mut()) };
    }
}

pub fn after_change(app: &mut App, before: &Config) {
    let cfg = &app.state.cfg;
    if cfg != before {
        app.try_engine = None;
    }
    let is_new_auto_start = cfg.auto_start != before.auto_start;
    if app.is_live && is_new_auto_start {
        sync_linux_autostart(cfg.auto_start);
    }
    if cfg.theme != before.theme {
        apply_theme(app);
    }
    refresh(app);
}

pub fn mutate(change: impl FnOnce(&mut SettingsState)) {
    with_app(|app| {
        let before = app.state.cfg.clone();
        change(&mut app.state);
        after_change(app, &before);
    });
}

fn row_of(data: *mut c_void) -> Option<(RowId, usize)> {
    let (row, part) = untag(data as usize);
    with_app(|app| app.bound.get(row).map(|item| (item.id, part))).flatten()
}

fn choose(choice: Choice, index: usize) {
    let refusal = with_app(|app| match app.state.choose(choice, index) {
        Ok(before) => {
            after_change(app, &before);
            None
        }
        Err(reason) => {
            refresh(app);
            Some(reason)
        }
    });
    if let Some(Some(reason)) = refusal {
        notice_later("MS Key", &reason);
    }
}

pub unsafe extern "C" fn on_switch(widget: *mut GtkWidget, _: *mut c_void, data: *mut c_void) {
    if is_syncing() {
        return;
    }
    let on = unsafe { gtk_switch_get_active(widget) } != 0;
    if let Some((RowId::Toggle(toggle), _)) = row_of(data) {
        mutate(|state| {
            state.set_toggle(toggle, on);
        });
    }
}

pub unsafe extern "C" fn on_combo(widget: *mut GtkWidget, data: *mut c_void) {
    if is_syncing() {
        return;
    }
    let index = unsafe { gtk_combo_box_get_active(widget) };
    if let (Ok(index), Some((RowId::Choice(choice), _))) = (usize::try_from(index), row_of(data)) {
        choose(choice, index);
    }
}

pub unsafe extern "C" fn on_radio(widget: *mut GtkWidget, data: *mut c_void) {
    if is_syncing() || unsafe { gtk_toggle_button_get_active(widget) } == 0 {
        return;
    }
    if let Some((RowId::Choice(choice), index)) = row_of(data) {
        choose(choice, index);
    }
}

pub unsafe extern "C" fn on_keys(_: *mut GtkWidget, data: *mut c_void) {
    if let Some((RowId::Keys(action), _)) = row_of(data) {
        crate::settings_dialogs::capture_hotkey(action);
    }
}

pub fn perform(action: Action) {
    match action {
        Action::MacroDelete(index) => mutate(|state| {
            state.delete_macro(index);
        }),
        Action::MacroUndo => mutate(|state| {
            state.undo_macro();
        }),
        Action::RetrySave => mutate(|state| {
            state.retry_save();
        }),
        Action::SyncClear => mutate(|state| {
            state.clear_sync();
        }),
        Action::Update => crate::settings_update::on_update_button(),
        other => crate::settings_dialogs::run(other),
    }
}

pub unsafe extern "C" fn on_button(_: *mut GtkWidget, data: *mut c_void) {
    let (row, part) = untag(data as usize);
    let action = with_app(|app| {
        let view = app.shown.iter().flat_map(|group| &group.rows).nth(row)?;
        view.buttons.get(part).map(|button| button.action)
    });
    if let Some(Some(action)) = action {
        perform(action);
    }
}

pub unsafe extern "C" fn on_mode(_: *mut GtkWidget, _: *mut c_void) {
    let switched = with_app(|app| {
        let before = app.state.toggle_mode();
        after_change(app, &before);
        (app.is_live, app.state.cfg.clone())
    });
    if let Some((true, cfg)) = switched {
        if cfg.beep_on_switch {
            unsafe { gdk_beep() };
        }
        if cfg.show_switch_osd {
            show_linux_switch_osd(cfg.vietnamese_enabled, None);
        }
    }
}

pub unsafe extern "C" fn on_theme(_: *mut GtkWidget, _: *mut c_void) {
    with_app(|app| {
        let before = app.state.set_dark(!app.dark);
        after_change(app, &before);
    });
}

pub unsafe extern "C" fn on_nav(widget: *mut GtkWidget, data: *mut c_void) {
    if is_syncing() || unsafe { gtk_toggle_button_get_active(widget) } == 0 {
        return;
    }
    if let Some(page) = Page::ALL.get(data as usize).copied() {
        with_app(|app| {
            app.state.go(page);
            refresh(app);
        });
    }
}

pub unsafe extern "C" fn on_search(entry: *mut GtkWidget, _: *mut c_void) {
    if is_syncing() {
        return;
    }
    let query = read_entry(entry);
    with_app(|app| {
        app.state.set_query(&query);
        refresh(app);
    });
}

pub unsafe extern "C" fn on_window_key(_: *mut GtkWidget, event: *mut GdkEventKey, _: *mut c_void) -> c_int {
    let event = unsafe { &*event };
    let is_find = (event.state & IBUS_CONTROL_MASK) != 0 && matches!(event.keyval, 0x66 | 0x46);
    if is_find {
        if let Some(search) = with_app(|app| app.chrome.search) {
            unsafe { gtk_widget_grab_focus(search) };
        }
        return 1;
    }
    if event.keyval != KEY_ESCAPE {
        return 0;
    }
    let cleared = with_app(|app| {
        if !app.state.is_searching() {
            return false;
        }
        app.state.set_query("");
        refresh(app);
        true
    });
    c_int::from(cleared == Some(true))
}

pub unsafe extern "C" fn on_config_poll(_: *mut c_void) -> c_int {
    let tick = POLL_TICK.get().wrapping_add(1);
    POLL_TICK.set(tick);
    with_app(|app| {
        if let Some(before) = app.state.reload() {
            after_change(app, &before);
            return;
        }
        if !app.is_live || app.state.cfg.theme != ThemeMode::System {
            return;
        }
        if tick.is_multiple_of(SYSTEM_THEME_TICKS) {
            SystemTheme::shared().ask();
        }
        if let Some(dark) = SystemTheme::shared().known().filter(|dark| *dark != app.dark) {
            app.dark = dark;
            apply_settings_theme(dark, ui_scale());
            refresh(app);
        }
    });
    1
}

fn reset_try_word() {
    with_app(|app| {
        if let Some(engine) = app.try_engine.as_mut() {
            engine.reset_word();
        }
    });
}

pub unsafe extern "C" fn on_try_click(_: *mut GtkWidget, _: *mut c_void, _: *mut c_void) -> c_int {
    reset_try_word();
    0
}

pub unsafe extern "C" fn on_try_focus_out(_: *mut GtkWidget, _: *mut c_void, _: *mut c_void) -> c_int {
    reset_try_word();
    0
}

pub unsafe extern "C" fn on_try_key(entry: *mut GtkWidget, event: *mut GdkEventKey, _: *mut c_void) -> c_int {
    let event = unsafe { &*event };
    if is_modifier_keyval(event.keyval) {
        return 0;
    }
    if (event.state & (IBUS_CONTROL_MASK | IBUS_MOD1_MASK | IBUS_MOD4_MASK)) != 0 {
        reset_try_word();
        return 0;
    }
    let has_selection =
        unsafe { gtk_editable_get_selection_bounds(entry, ptr::null_mut(), ptr::null_mut()) } != 0;
    if has_selection {
        reset_try_word();
        if crate::keyval::keyval_to_char(event.keyval).is_none() {
            return 0;
        }
        unsafe { gtk_editable_delete_selection(entry) };
    }
    let caret = usize::try_from(unsafe { gtk_editable_get_position(entry) }).unwrap_or(0);
    let shown = TryEdit { text: read_entry(entry), caret };
    let needs_clipboard =
        with_app(|app| app.is_live && app.try_engine.is_none() && wants_clipboard(&app.state.cfg)) == Some(true);
    let clipboard = needs_clipboard.then(read_clipboard_gtk);
    let typed = with_app(|app| {
        let cfg = &app.state.cfg;
        let engine = app.try_engine.get_or_insert_with(|| try_engine(cfg.clone(), clipboard));
        let edit = type_key(engine, &shown, event.keyval)?;
        if is_tab_keyval(event.keyval) {
            engine.reset_word();
        }
        let undone = if event.keyval == KEY_ESCAPE { engine.last_word_for_dict() } else { None };
        Some((edit, undone, app.is_live))
    });
    let Some(Some((edit, undone, is_live))) = typed else {
        return 0;
    };
    if undone.is_some() {
        if is_live {
            save_last_esc_word(undone.as_deref());
        }
        crate::gtk_dict::remember_esc_word(undone);
    }
    let text = cstr(&edit.text);
    unsafe {
        gtk_entry_set_text(entry, text.as_ptr());
        gtk_editable_set_position(entry, c_int::try_from(edit.caret).unwrap_or(-1));
    }
    c_int::from(!is_tab_keyval(event.keyval))
}
