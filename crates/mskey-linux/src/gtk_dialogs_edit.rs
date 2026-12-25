use std::cell::RefCell;
use std::ffi::c_void;
use std::fs;
use std::path::Path;
use std::ptr;

use mskey_core::{Config, CustomKeyMap, MacroEntry};

use crate::gtk_dialogs::pick_file_path;
use crate::gtk_ffi::{
    GTK_POLICY_AUTOMATIC, GTK_POLICY_NEVER, GTK_SELECTION_SINGLE, GtkWidget, GtkWindow,
    connect_signal, gtk_container_add, gtk_entry_set_max_length, gtk_grid_attach,
    gtk_list_box_get_selected_row, gtk_list_box_new, gtk_list_box_row_get_index,
    gtk_list_box_set_selection_mode, gtk_scrolled_window_new, gtk_scrolled_window_set_policy,
    gtk_widget_destroy, gtk_widget_set_hexpand, gtk_widget_set_size_request,
    gtk_widget_set_tooltip_text, gtk_widget_set_vexpand,
};
use crate::gtk_helpers::{
    append_listbox_row, clear_listbox, create_modal_gtk, make_button, make_entry,
    make_entry_placeholder, make_grid, make_hbox, make_label, make_vbox, pack, read_entry,
    run_modal_gtk, show_info_modal, write_entry,
};
use crate::linux_extra::{
    expansion_from_entry_text, expansion_to_entry_text, merge_imported_macros, read_text_file,
};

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

pub fn show_macro_dialog(parent: *mut GtkWindow, cfg: &mut Config) -> bool {
    let dlg = create_modal_gtk(parent, "Bảng gõ tắt (MS Key)", 464, 340);
    let root = make_vbox(8);
    let grid = make_grid(4, 8);
    let key_ed = make_entry("");
    let val_ed = make_entry("");
    let val_hint = crate::gio_ffi::cstr("\\n là xuống dòng, \\\\ là một dấu \\");
    unsafe {
        gtk_widget_set_tooltip_text(val_ed, val_hint.as_ptr());
        gtk_widget_set_hexpand(val_ed, 1);
        gtk_grid_attach(grid, make_label("Từ viết tắt", false), 0, 0, 1, 1);
        gtk_grid_attach(grid, make_label("Nội dung thay thế", false), 1, 0, 1, 1);
        gtk_grid_attach(grid, key_ed, 0, 1, 1, 1);
        gtk_grid_attach(grid, val_ed, 1, 1, 1, 1);
    }
    pack(root, grid, false, false, 0);

    let bar = make_hbox(6);
    let b_add = make_button("Thêm / Cập nhật", true);
    let b_tgl = make_button("Bật / Tắt", false);
    let b_del = make_button("Xóa mục chọn", false);
    pack(bar, b_add, false, false, 0);
    pack(bar, b_tgl, false, false, 0);
    pack(bar, b_del, false, false, 0);
    pack(root, bar, false, false, 0);

    let bar2 = make_hbox(6);
    let b_imp = make_button("Nhập .txt...", false);
    let b_exp = make_button("Xuất .txt...", false);
    let b_close = make_button("Đóng", false);
    pack(bar2, b_imp, false, false, 0);
    pack(bar2, b_exp, false, false, 0);
    pack(bar2, make_label("", false), true, true, 0);
    pack(bar2, b_close, false, false, 0);
    pack(root, bar2, false, false, 0);

    let search_bar = make_hbox(6);
    let search_ed = make_entry_placeholder("", "Tìm từ viết tắt hoặc nội dung...");
    unsafe { gtk_widget_set_hexpand(search_ed, 1) };
    pack(search_bar, make_label("Tìm kiếm:", false), false, false, 0);
    pack(search_bar, search_ed, true, true, 0);
    pack(root, search_bar, false, false, 0);

    let sw = unsafe { gtk_scrolled_window_new(ptr::null_mut(), ptr::null_mut()) };
    let list = unsafe { gtk_list_box_new() };
    unsafe {
        gtk_widget_set_hexpand(sw, 1);
        gtk_widget_set_vexpand(sw, 1);
        gtk_scrolled_window_set_policy(sw, GTK_POLICY_NEVER, GTK_POLICY_AUTOMATIC);
        gtk_list_box_set_selection_mode(list, GTK_SELECTION_SINGLE);
        gtk_container_add(sw, list);
    }
    pack(root, sw, true, true, 0);
    unsafe { gtk_container_add(dlg, root) };

    MACRO_DLG.with(|c| {
        *c.borrow_mut() = Some(MacroWidgets {
            dlg,
            cfg: cfg.clone(),
            list,
            key_ed,
            val_ed,
            search_ed,
            filtered_indices: Vec::new(),
        });
    });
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
    if let Some(st) = MACRO_DLG.with(|c| c.borrow_mut().take()) {
        *cfg = st.cfg;
        return true;
    }
    false
}

fn reload_macro_list() {
    let mut rows: Vec<(usize, String)> = Vec::new();
    let list = MACRO_DLG.with(|c| {
        if let Some(st) = c.borrow().as_ref() {
            let q = read_entry(st.search_ed).trim().to_lowercase();
            for (idx, m) in st.cfg.macros.iter().enumerate() {
                if !q.is_empty()
                    && !m.shortcut.to_lowercase().contains(&q)
                    && !m.expansion.to_lowercase().contains(&q)
                {
                    continue;
                }
                let prefix = if m.enabled { "" } else { "[Tắt] " };
                let exp = expansion_to_entry_text(&m.expansion);
                rows.push((idx, format!("{prefix}{}  ->  {exp}", m.shortcut)));
            }
            st.list
        } else {
            ptr::null_mut()
        }
    });
    if list.is_null() {
        return;
    }
    MACRO_DLG.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            st.filtered_indices = rows.iter().map(|(i, _)| *i).collect();
        }
    });
    clear_listbox(list);
    for (_, text) in &rows {
        append_listbox_row(list, text);
    }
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
    MACRO_DLG.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            let k = read_entry(st.key_ed).trim().to_string();
            let v = expansion_from_entry_text(&read_entry(st.val_ed));
            if k.is_empty() {
                return;
            }
            if let Some(idx) = MacroEntry::find_typed(&st.cfg.macros, &k, |_| true) {
                let ex = &mut st.cfg.macros[idx];
                ex.expansion = v;
                ex.enabled = true;
            } else {
                st.cfg.macros.push(MacroEntry { shortcut: k, expansion: v, enabled: true });
            }
        }
    });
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
    let message = match read_text_file(Path::new(&path)).map(|raw| Config::parse_macro_text(&raw)) {
        Ok(entries) if entries.is_empty() => "Tệp này không có mục gõ tắt nào.".to_string(),
        Ok(entries) => {
            let count = entries.len();
            MACRO_DLG.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    merge_imported_macros(&mut st.cfg.macros, entries);
                }
            });
            reload_macro_list();
            format!("Đã nhập {count} mục gõ tắt.")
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
        ("Xóa dấu", &mut map.remove_tone),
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

pub fn show_custom_keymap_dialog(parent: *mut GtkWindow, cfg: &mut Config) -> bool {
    let dlg = create_modal_gtk(parent, "Tự định nghĩa kiểu gõ", 420, 360);
    let root = make_vbox(8);
    let grid = make_grid(4, 12);
    let mut shown = cfg.custom_keymap.clone();
    let fields = keymap_fields(&mut shown);
    let mut edits = Vec::with_capacity(fields.len());
    for (idx, (lbl, ch)) in fields.into_iter().enumerate() {
        let col = (idx / 8) as i32 * 2;
        let row = (idx % 8) as i32;
        let ed = make_entry(&ch.to_string());
        unsafe {
            gtk_entry_set_max_length(ed, 1);
            gtk_widget_set_size_request(ed, 56, 28);
            gtk_grid_attach(grid, make_label(lbl, false), col, row, 1, 1);
            gtk_grid_attach(grid, ed, col + 1, row, 1, 1);
        }
        edits.push(ed);
    }
    pack(root, grid, true, true, 0);

    let bar = make_hbox(8);
    let b_def = make_button("Mặc định", false);
    let b_save = make_button("Lưu", true);
    let b_close = make_button("Đóng", false);
    pack(bar, b_def, false, false, 0);
    pack(bar, make_label("", false), true, true, 0);
    pack(bar, b_save, false, false, 0);
    pack(bar, b_close, false, false, 0);
    pack(root, bar, false, false, 0);
    unsafe { gtk_container_add(dlg, root) };

    CUST_DLG.with(|c| {
        *c.borrow_mut() = Some(CustomWidgets { dlg, cfg: cfg.clone(), edits, saved: false });
    });
    connect_signal(b_def, "clicked", on_cust_reset as *const c_void, 0);
    connect_signal(b_save, "clicked", on_cust_save as *const c_void, 0);
    connect_signal(b_close, "clicked", on_cust_close as *const c_void, 0);
    run_modal_gtk(dlg);
    if let Some(st) = CUST_DLG.with(|c| c.borrow_mut().take())
        && st.saved {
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
