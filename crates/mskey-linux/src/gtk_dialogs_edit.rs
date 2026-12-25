use std::cell::RefCell;
use std::ffi::c_void;
use std::fs;
use std::path::Path;
use std::ptr;

use mskey_core::{Config, CustomKeyMap, MacroEntry};

use crate::gtk_dialogs::pick_file_path;
use crate::gtk_ffi::{
    GTK_ALIGN_CENTER, GTK_ALIGN_END, GTK_SELECTION_SINGLE, GtkWidget, GtkWindow, PANGO_ELLIPSIZE_END,
    connect_signal, gtk_container_add, gtk_entry_set_alignment, gtk_entry_set_max_length,
    gtk_entry_set_width_chars, gtk_label_set_ellipsize, gtk_label_set_mnemonic_widget,
    gtk_list_box_get_selected_row, gtk_list_box_insert, gtk_list_box_new, gtk_list_box_row_get_index,
    gtk_list_box_set_selection_mode, gtk_widget_destroy, gtk_widget_grab_focus, gtk_widget_set_halign,
    gtk_widget_set_hexpand, gtk_widget_set_size_request, gtk_widget_set_tooltip_text, gtk_widget_set_valign,
    gtk_widget_show_all,
};
use crate::gtk_helpers::{
    clear_listbox, create_modal_gtk, make_action_bar, make_button, make_chip_slot, make_entry,
    make_entry_placeholder, make_hbox, make_label, make_scroller, make_vbox, pack, read_entry, run_modal_gtk,
    show_info_modal, write_entry,
};
use crate::gtk_theme::add_css_class;
use crate::linux_extra::{
    expansion_from_entry_text, expansion_to_entry_text, import_macro_text, read_text_file,
    refused_shortcut_message, store_macro,
};
use crate::settings_pages::{MACRO_OFF, chip_name, one_line};
use crate::settings_ui::{px, set_a11y_name};

struct MacroWidgets {
    dlg: *mut GtkWidget,
    cfg: Config,
    list: *mut GtkWidget,
    key_ed: *mut GtkWidget,
    val_ed: *mut GtkWidget,
    search_ed: *mut GtkWidget,
    filtered_indices: Vec<usize>,
}

struct CustomWidgets {
    dlg: *mut GtkWidget,
    cfg: Config,
    edits: Vec<*mut GtkWidget>,
    saved: bool,
}

thread_local! {
    static MACRO_DLG: RefCell<Option<MacroWidgets>> = const { RefCell::new(None) };
    static CUST_DLG: RefCell<Option<CustomWidgets>> = const { RefCell::new(None) };
}

pub const MACRO_TITLE: &str = "Bảng gõ tắt";

pub fn show_macro_dialog(parent: *mut GtkWindow, cfg: &mut Config) -> bool {
    let dlg = create_modal_gtk(parent, MACRO_TITLE, 520, 480);
    let root = make_vbox(12);
    let search_ed = make_entry_placeholder("", "Tìm từ viết tắt hoặc nội dung");
    pack(root, search_ed, false, false, 0);

    let list = unsafe { gtk_list_box_new() };
    unsafe { gtk_list_box_set_selection_mode(list, GTK_SELECTION_SINGLE) };
    set_a11y_name(list, "Các mục gõ tắt");
    pack(root, make_scroller(list), true, true, 0);

    let fields = make_hbox(8);
    let key_ed = make_entry_placeholder("", "Từ viết tắt");
    let val_ed = make_entry_placeholder("", "Nội dung thay thế");
    let val_hint = crate::gio_ffi::cstr("\\n là xuống dòng, \\\\ là một dấu \\");
    unsafe {
        gtk_widget_set_tooltip_text(val_ed, val_hint.as_ptr());
        gtk_widget_set_size_request(key_ed, px(144), -1);
        gtk_widget_set_hexpand(val_ed, 1);
    }
    pack(fields, key_ed, false, false, 0);
    pack(fields, val_ed, true, true, 0);
    pack(root, fields, false, false, 0);

    let b_imp = make_button("Nhập", false);
    let b_exp = make_button("Xuất", false);
    let b_tgl = make_button("Bật/Tắt", false);
    let b_del = make_button("Xoá", false);
    let b_close = make_button("Đóng", false);
    let b_add = make_button("Lưu mục", true);
    for (button, name) in [
        (b_imp, "Nhập bảng gõ tắt từ tệp .txt"),
        (b_exp, "Xuất bảng gõ tắt ra tệp .txt"),
        (b_tgl, "Bật hoặc tắt mục đang chọn"),
        (b_del, "Xoá mục đang chọn"),
        (b_add, "Thêm mục mới hoặc lưu mục đang sửa"),
    ] {
        let hint = crate::gio_ffi::cstr(name);
        unsafe { gtk_widget_set_tooltip_text(button, hint.as_ptr()) };
        set_a11y_name(button, name);
    }
    pack(root, make_action_bar(&[b_imp, b_exp], &[b_tgl, b_del, b_close, b_add]), false, false, 0);
    unsafe { gtk_container_add(dlg, root) };

    let outer = MACRO_DLG.replace(Some(MacroWidgets {
        dlg,
        cfg: cfg.clone(),
        list,
        key_ed,
        val_ed,
        search_ed,
        filtered_indices: Vec::new(),
    }));
    reload_macro_list();
    connect_signal(search_ed, "changed", on_macro_search as *const c_void, 0);
    connect_signal(b_add, "clicked", on_macro_add as *const c_void, 0);
    connect_signal(b_tgl, "clicked", on_macro_toggle as *const c_void, 0);
    connect_signal(b_del, "clicked", on_macro_del as *const c_void, 0);
    connect_signal(b_imp, "clicked", on_macro_import as *const c_void, 0);
    connect_signal(b_exp, "clicked", on_macro_export as *const c_void, 0);
    connect_signal(b_close, "clicked", on_macro_close as *const c_void, 0);
    connect_signal(list, "row-selected", on_macro_sel as *const c_void, 0);
    run_modal_gtk(dlg);
    if let Some(st) = MACRO_DLG.replace(outer) {
        *cfg = st.cfg;
        return true;
    }
    false
}

fn macro_row(entry: &MacroEntry) -> *mut GtkWidget {
    let row = make_hbox(12);
    let column = make_vbox(2);
    let expansion = make_label(&one_line(&entry.expansion), false);
    unsafe {
        gtk_label_set_ellipsize(expansion, PANGO_ELLIPSIZE_END);
        gtk_widget_set_hexpand(column, 1);
        gtk_widget_set_valign(column, GTK_ALIGN_CENTER);
    }
    pack(column, expansion, false, false, 0);
    let state = if entry.enabled { "" } else { MACRO_OFF };
    if !entry.enabled {
        let note = make_label(MACRO_OFF, false);
        add_css_class(note, "msk-sub");
        pack(column, note, false, false, 0);
    }
    let slot = make_chip_slot(&entry.shortcut, !entry.enabled);
    set_a11y_name(slot, &chip_name(&entry.shortcut, state));
    pack(row, slot, false, false, 0);
    pack(row, column, true, true, 0);
    row
}

fn reload_macro_list() {
    let Some((list, rows)) = MACRO_DLG.with_borrow_mut(|slot| {
        let st = slot.as_mut()?;
        let q = read_entry(st.search_ed).trim().to_lowercase();
        let shown: Vec<usize> = st
            .cfg
            .macros
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                q.is_empty() || m.shortcut.to_lowercase().contains(&q) || m.expansion.to_lowercase().contains(&q)
            })
            .map(|(index, _)| index)
            .collect();
        let rows: Vec<MacroEntry> = shown.iter().map(|index| st.cfg.macros[*index].clone()).collect();
        st.filtered_indices = shown;
        Some((st.list, rows))
    }) else {
        return;
    };
    clear_listbox(list);
    for entry in &rows {
        unsafe {
            gtk_list_box_insert(list, macro_row(entry), -1);
        }
    }
    unsafe { gtk_widget_show_all(list) };
}

unsafe extern "C" fn on_macro_search(_: *mut GtkWidget, _: *mut c_void) {
    reload_macro_list();
}

unsafe extern "C" fn on_macro_sel(_: *mut GtkWidget, _: *mut GtkWidget, _: *mut c_void) {
    MACRO_DLG.with(|c| {
        if let Some(st) = c.borrow().as_ref() {
            let row = unsafe { gtk_list_box_get_selected_row(st.list) };
            if !row.is_null() {
                let row_idx = unsafe { gtk_list_box_row_get_index(row) };
                if row_idx >= 0
                    && let Some(&real_idx) = st.filtered_indices.get(row_idx as usize)
                    && let Some(entry) = st.cfg.macros.get(real_idx)
                {
                    write_entry(st.key_ed, &entry.shortcut);
                    write_entry(st.val_ed, &expansion_to_entry_text(&entry.expansion));
                }
            }
        }
    });
}

unsafe extern "C" fn on_macro_add(_: *mut GtkWidget, _: *mut c_void) {
    let refused = MACRO_DLG.with(|c| {
        let mut slot = c.borrow_mut();
        let st = slot.as_mut()?;
        let shortcut = read_entry(st.key_ed).trim().to_string();
        if shortcut.is_empty() {
            return Some((st.dlg, st.key_ed, None));
        }
        let expansion = expansion_from_entry_text(&read_entry(st.val_ed));
        let ch = store_macro(&mut st.cfg.macros, &shortcut, expansion).err()?;
        Some((st.dlg, st.key_ed, Some(ch)))
    });
    if let Some((dlg, key_ed, ch)) = refused {
        if let Some(ch) = ch {
            show_info_modal(dlg, MACRO_TITLE, &refused_shortcut_message(ch));
        }
        unsafe { gtk_widget_grab_focus(key_ed) };
        return;
    }
    reload_macro_list();
}

unsafe extern "C" fn on_macro_toggle(_: *mut GtkWidget, _: *mut c_void) {
    MACRO_DLG.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            let row = unsafe { gtk_list_box_get_selected_row(st.list) };
            if !row.is_null() {
                let row_idx = unsafe { gtk_list_box_row_get_index(row) };
                if row_idx >= 0
                    && let Some(&real_idx) = st.filtered_indices.get(row_idx as usize)
                    && let Some(m) = st.cfg.macros.get_mut(real_idx)
                {
                    m.enabled = !m.enabled;
                }
            }
        }
    });
    reload_macro_list();
}

unsafe extern "C" fn on_macro_import(_: *mut GtkWidget, _: *mut c_void) {
    const TITLE: &str = "Nhập bảng gõ tắt (.txt)";
    let dlg = MACRO_DLG.with(|c| c.borrow().as_ref().map(|w| w.dlg).unwrap_or(ptr::null_mut()));
    let Some(path) = pick_file_path(dlg, TITLE, false, "") else {
        return;
    };
    let message = match read_text_file(Path::new(&path)) {
        Ok(raw) => {
            let merged = MACRO_DLG.with_borrow_mut(|slot| {
                slot.as_mut().map(|st| import_macro_text(&mut st.cfg.macros, &raw))
            });
            reload_macro_list();
            merged.map(|(_, message)| message).unwrap_or_default()
        }
        Err(err) => format!("Không nhập được bảng gõ tắt. {err}"),
    };
    show_info_modal(dlg, TITLE, &message);
}

unsafe extern "C" fn on_macro_export(_: *mut GtkWidget, _: *mut c_void) {
    const TITLE: &str = "Xuất bảng gõ tắt (.txt)";
    let pair = MACRO_DLG.with(|c| c.borrow().as_ref().map(|w| (w.dlg, w.cfg.format_macro_text())));
    if let Some((dlg, txt)) = pair
        && let Some(path) = pick_file_path(dlg, TITLE, true, "macros.txt")
    {
        let message = match fs::write(&path, txt) {
            Ok(()) => format!("Đã xuất bảng gõ tắt ra {path}."),
            Err(err) => format!("Không xuất được bảng gõ tắt. {err}"),
        };
        show_info_modal(dlg, TITLE, &message);
    }
}

unsafe extern "C" fn on_macro_del(_: *mut GtkWidget, _: *mut c_void) {
    MACRO_DLG.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            let row = unsafe { gtk_list_box_get_selected_row(st.list) };
            if !row.is_null() {
                let row_idx = unsafe { gtk_list_box_row_get_index(row) };
                if row_idx >= 0
                    && let Some(&real_idx) = st.filtered_indices.get(row_idx as usize)
                    && real_idx < st.cfg.macros.len()
                {
                    st.cfg.macros.remove(real_idx);
                }
            }
        }
    });
    reload_macro_list();
}

unsafe extern "C" fn on_macro_close(_: *mut GtkWidget, _: *mut c_void) {
    if let Some(dlg) = MACRO_DLG.with(|c| c.borrow().as_ref().map(|w| w.dlg)) {
        unsafe { gtk_widget_destroy(dlg) };
    }
}

fn keymap_fields(map: &mut CustomKeyMap) -> [(&'static str, &mut char); 16] {
    [
        ("Dấu sắc", &mut map.acute),
        ("Dấu huyền", &mut map.grave),
        ("Dấu hỏi", &mut map.hook),
        ("Dấu ngã", &mut map.tilde),
        ("Dấu nặng", &mut map.dot),
        ("Xoá dấu", &mut map.remove_tone),
        ("Chữ â", &mut map.circumflex_a),
        ("Chữ ê", &mut map.circumflex_e),
        ("Chữ ô", &mut map.circumflex_o),
        ("Chữ ơ", &mut map.horn_o),
        ("Chữ ư", &mut map.horn_u),
        ("Chữ ă", &mut map.breve_a),
        ("Chữ đ", &mut map.d_stroke),
        ("Gõ nhanh ư", &mut map.quick_u_horn),
        ("Móc ơ nhanh", &mut map.quick_o_horn_key),
        ("Móc ư nhanh", &mut map.quick_u_horn_key),
    ]
}

fn keymap_from_fields(typed: &[String]) -> CustomKeyMap {
    let mut map = CustomKeyMap::default();
    for ((_, key), text) in keymap_fields(&mut map).into_iter().zip(typed) {
        if let Some(ch) = text.trim().chars().next() {
            *key = ch;
        }
    }
    map
}

pub const KEY_FIELD: i32 = 56;

pub fn show_custom_keymap_dialog(parent: *mut GtkWindow, cfg: &mut Config) -> bool {
    let dlg = create_modal_gtk(parent, "Tự định nghĩa kiểu gõ", 440, 0);
    let root = make_vbox(16);
    let columns = make_hbox(32);
    let mut shown = cfg.custom_keymap.clone();
    let fields = keymap_fields(&mut shown);
    let half = fields.len().div_ceil(2);
    let mut edits = Vec::with_capacity(fields.len());
    let mut column = ptr::null_mut();
    for (idx, (lbl, ch)) in fields.into_iter().enumerate() {
        if idx % half == 0 {
            column = make_vbox(8);
            unsafe { gtk_widget_set_hexpand(column, 1) };
            pack(columns, column, true, true, 0);
        }
        let row = make_hbox(12);
        let label = make_label(lbl, false);
        let ed = make_entry(&ch.to_string());
        add_css_class(ed, "msk-one");
        set_a11y_name(ed, lbl);
        unsafe {
            gtk_entry_set_max_length(ed, 1);
            gtk_entry_set_width_chars(ed, 1);
            gtk_entry_set_alignment(ed, 0.5);
            gtk_widget_set_size_request(ed, px(KEY_FIELD), -1);
            gtk_widget_set_hexpand(ed, 0);
            gtk_widget_set_halign(ed, GTK_ALIGN_END);
            gtk_widget_set_hexpand(label, 1);
            gtk_label_set_mnemonic_widget(label, ed);
        }
        pack(row, label, true, true, 0);
        pack(row, ed, false, false, 0);
        pack(column, row, false, false, 0);
        edits.push(ed);
    }
    pack(root, columns, false, false, 0);

    let b_def = make_button("Mặc định", false);
    let b_save = make_button("Lưu", true);
    let b_close = make_button("Đóng", false);
    pack(root, make_action_bar(&[b_def], &[b_close, b_save]), false, false, 0);
    unsafe { gtk_container_add(dlg, root) };

    let outer = CUST_DLG.replace(Some(CustomWidgets { dlg, cfg: cfg.clone(), edits, saved: false }));
    connect_signal(b_def, "clicked", on_cust_reset as *const c_void, 0);
    connect_signal(b_save, "clicked", on_cust_save as *const c_void, 0);
    connect_signal(b_close, "clicked", on_cust_close as *const c_void, 0);
    run_modal_gtk(dlg);
    if let Some(st) = CUST_DLG.replace(outer)
        && st.saved
    {
        *cfg = st.cfg;
        return true;
    }
    false
}

unsafe extern "C" fn on_cust_reset(_: *mut GtkWidget, _: *mut c_void) {
    CUST_DLG.with(|c| {
        if let Some(st) = c.borrow().as_ref() {
            let mut defaults = CustomKeyMap::default();
            for (ed, (_, ch)) in st.edits.iter().zip(keymap_fields(&mut defaults)) {
                write_entry(*ed, &ch.to_string());
            }
        }
    });
}

unsafe extern "C" fn on_cust_save(_: *mut GtkWidget, _: *mut c_void) {
    let dlg = CUST_DLG.with(|c| {
        let mut b = c.borrow_mut();
        let Some(st) = b.as_mut() else { return ptr::null_mut() };
        let typed: Vec<String> = st.edits.iter().map(|ed| read_entry(*ed)).collect();
        st.cfg.custom_keymap = keymap_from_fields(&typed);
        st.saved = true;
        st.dlg
    });
    if !dlg.is_null() {
        unsafe { gtk_widget_destroy(dlg) };
    }
}

unsafe extern "C" fn on_cust_close(_: *mut GtkWidget, _: *mut c_void) {
    if let Some(dlg) = CUST_DLG.with(|c| c.borrow().as_ref().map(|w| w.dlg)) {
        unsafe { gtk_widget_destroy(dlg) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_of_the_custom_keymap_can_be_edited() {
        let typed: Vec<String> = ('a'..='p').map(String::from).collect();
        let mut map = keymap_from_fields(&typed);
        let stored: Vec<String> = keymap_fields(&mut map).iter().map(|(_, key)| key.to_string()).collect();
        assert_eq!(stored, typed);
        assert_eq!(map.quick_u_horn, 'n');
        let saved = serde_json::to_value(&map).unwrap();
        let mut keys: Vec<String> =
            saved.as_object().unwrap().values().map(|key| key.as_str().unwrap().to_string()).collect();
        keys.sort();
        assert_eq!(keys, typed);
    }

    #[test]
    fn an_empty_field_goes_back_to_the_default_key() {
        let typed = vec![" ".to_string(); 16];
        assert_eq!(keymap_from_fields(&typed), CustomKeyMap::default());
    }
}
