use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::fs;
use std::path::Path;
use std::ptr;

use mskey_core::Config;

use crate::config_store::load_last_esc_word;
use crate::gtk_dialogs::pick_file_path;
use crate::gtk_ffi::{
    GtkWidget, GtkWindow, connect_signal, gtk_container_add, gtk_text_view_new, gtk_widget_destroy,
    gtk_widget_set_hexpand, gtk_widget_set_tooltip_text,
};
use crate::gtk_helpers::{
    create_modal_gtk, make_action_bar, make_button, make_entry_placeholder, make_hbox, make_label, make_scroller,
    make_vbox, pack, read_entry, read_textview, run_modal_gtk, set_label_text, show_info_modal, write_textview,
};
use crate::settings_ui::set_a11y_name;
use crate::linux_extra::read_text_file;

struct DictWidgets {
    dlg: *mut GtkWidget,
    tv: *mut GtkWidget,
    search_ed: *mut GtkWidget,
    lbl_status: *mut GtkWidget,
    all_words: Vec<String>,
    displayed_words: Vec<String>,
    saved: bool,
}

thread_local! {
    static DICT_DLG: RefCell<Option<DictWidgets>> = const { RefCell::new(None) };
    static LAST_TRY_ESC: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub fn remember_esc_word(word: Option<String>) {
    LAST_TRY_ESC.with(|last| *last.borrow_mut() = word);
}

fn dedup_words(words: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in words {
        let w = raw.trim();
        if !w.is_empty() && seen.insert(w.to_lowercase()) {
            out.push(w.to_string());
        }
    }
    out
}

fn merge_visible_words(all: &[String], displayed: &[String], visible: &[String]) -> Vec<String> {
    let was_displayed: HashSet<String> = displayed.iter().map(|w| w.to_lowercase()).collect();
    let mut seen = HashSet::new();
    let hidden = all.iter().filter(|w| !was_displayed.contains(&w.to_lowercase()));
    hidden.chain(visible).filter(|w| seen.insert(w.to_lowercase())).cloned().collect()
}

fn keep_visible_words(all: &mut Vec<String>, displayed: &mut Vec<String>, visible: Vec<String>) {
    *all = merge_visible_words(all, displayed, &visible);
    *displayed = visible;
}

fn sync_visible_into_all(st: &mut DictWidgets) {
    let visible: Vec<String> = read_textview(st.tv)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    keep_visible_words(&mut st.all_words, &mut st.displayed_words, visible);
}

fn apply_dict_filter(st: &mut DictWidgets) {
    let q = read_entry(st.search_ed).trim().to_lowercase();
    let filtered: Vec<String> = st
        .all_words
        .iter()
        .filter(|w| q.is_empty() || w.to_lowercase().contains(&q))
        .cloned()
        .collect();
    st.displayed_words = filtered.clone();
    write_textview(st.tv, &filtered.join("\n"));
}

pub fn show_user_dict_dialog(parent: *mut GtkWindow, cfg: &mut Config) -> bool {
    let dlg = create_modal_gtk(parent, "Từ điển cá nhân", 520, 440);
    let root = make_vbox(12);

    let search_bar = make_hbox(8);
    let search_ed = make_entry_placeholder("", "Tìm từ trong từ điển");
    let b_add_esc = make_button("Thêm từ Esc gần nhất", false);
    unsafe { gtk_widget_set_hexpand(search_ed, 1) };
    pack(search_bar, search_ed, true, true, 0);
    pack(search_bar, b_add_esc, false, false, 0);
    pack(root, search_bar, false, false, 0);

    let tv = unsafe { gtk_text_view_new() };
    set_a11y_name(tv, "Các từ được giữ nguyên, mỗi dòng một từ");
    let initial_words = dedup_words(cfg.user_dict_words.clone());
    write_textview(tv, &initial_words.join("\n"));
    pack(root, make_scroller(tv), true, true, 0);

    let lbl_status = make_label(&format!("Tổng: {} từ, mỗi dòng một từ", initial_words.len()), true);
    pack(root, lbl_status, false, false, 0);

    let b_imp = make_button("Nhập", false);
    let b_exp = make_button("Xuất", false);
    let b_save = make_button("Lưu", true);
    let b_cancel = make_button("Huỷ", false);
    for (button, name) in [(b_imp, "Nhập từ điển từ tệp .txt"), (b_exp, "Xuất từ điển ra tệp .txt")] {
        let hint = crate::gio_ffi::cstr(name);
        unsafe { gtk_widget_set_tooltip_text(button, hint.as_ptr()) };
        set_a11y_name(button, name);
    }
    pack(root, make_action_bar(&[b_imp, b_exp], &[b_cancel, b_save]), false, false, 0);
    unsafe { gtk_container_add(dlg, root) };

    DICT_DLG.with(|c| {
        *c.borrow_mut() = Some(DictWidgets {
            dlg,
            tv,
            search_ed,
            lbl_status,
            all_words: initial_words.clone(),
            displayed_words: initial_words,
            saved: false,
        });
    });
    connect_signal(search_ed, "changed", on_dict_search as *const c_void, 0);
    connect_signal(b_add_esc, "clicked", on_dict_add_esc as *const c_void, 0);
    connect_signal(b_imp, "clicked", on_dict_import as *const c_void, 0);
    connect_signal(b_exp, "clicked", on_dict_export as *const c_void, 0);
    connect_signal(b_save, "clicked", on_dict_save as *const c_void, 0);
    connect_signal(b_cancel, "clicked", on_dict_cancel as *const c_void, 0);
    run_modal_gtk(dlg);

    if let Some(st) = DICT_DLG.with(|c| c.borrow_mut().take())
        && st.saved
    {
        cfg.user_dict_words = st.all_words;
        return true;
    }
    false
}

unsafe extern "C" fn on_dict_search(_: *mut GtkWidget, _: *mut c_void) {
    DICT_DLG.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            sync_visible_into_all(st);
            apply_dict_filter(st);
            set_label_text(
                st.lbl_status,
                &format!("Hiển thị {}/{} từ", st.displayed_words.len(), st.all_words.len()),
            );
        }
    });
}

unsafe extern "C" fn on_dict_add_esc(_: *mut GtkWidget, _: *mut c_void) {
    let candidate = load_last_esc_word()
        .or_else(|| LAST_TRY_ESC.with(|lc| lc.borrow().clone()));
    DICT_DLG.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            sync_visible_into_all(st);
            let Some(word) = candidate.map(|w| w.trim().to_string()).filter(|w| !w.is_empty()) else {
                set_label_text(st.lbl_status, "Chưa có từ vừa hoàn tác bằng Esc gần đây.");
                return;
            };
            if st.all_words.iter().any(|w| w.eq_ignore_ascii_case(&word)) {
                set_label_text(st.lbl_status, &format!("Từ \"{word}\" đã có trong từ điển."));
            } else {
                st.all_words.push(word.clone());
                apply_dict_filter(st);
                set_label_text(st.lbl_status, &format!("Đã thêm từ Esc gần nhất: {word}"));
            }
        }
    });
}

unsafe extern "C" fn on_dict_import(_: *mut GtkWidget, _: *mut c_void) {
    const TITLE: &str = "Nhập từ điển cá nhân (.txt)";
    let dlg = DICT_DLG.with(|c| c.borrow().as_ref().map(|w| w.dlg).unwrap_or(ptr::null_mut()));
    let Some(path) = pick_file_path(dlg, TITLE, false, "") else {
        return;
    };
    let imported = match read_text_file(Path::new(&path)) {
        Ok(raw) => Config::parse_user_dict_text(&raw),
        Err(err) => {
            show_info_modal(dlg, TITLE, &format!("Không nhập được từ điển. {err}"));
            return;
        }
    };
    DICT_DLG.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            sync_visible_into_all(st);
            let before = st.all_words.len();
            for w in imported {
                if !st.all_words.iter().any(|ex| ex.eq_ignore_ascii_case(&w)) {
                    st.all_words.push(w);
                }
            }
            let added = st.all_words.len().saturating_sub(before);
            apply_dict_filter(st);
            set_label_text(
                st.lbl_status,
                &format!("Đã nhập {added} từ mới (tổng {} từ)", st.all_words.len()),
            );
        }
    });
}

unsafe extern "C" fn on_dict_export(_: *mut GtkWidget, _: *mut c_void) {
    const TITLE: &str = "Xuất từ điển cá nhân (.txt)";
    let pair = DICT_DLG.with(|c| {
        let mut b = c.borrow_mut();
        let st = b.as_mut()?;
        sync_visible_into_all(st);
        let tmp = Config { user_dict_words: st.all_words.clone(), ..Config::default() };
        Some((st.dlg, tmp.format_user_dict_text(), st.all_words.len()))
    });
    if let Some((dlg, txt, count)) = pair
        && let Some(path) = pick_file_path(dlg, TITLE, true, "user-dict.txt")
    {
        match fs::write(path, txt) {
            Ok(()) => DICT_DLG.with(|c| {
                if let Some(st) = c.borrow().as_ref() {
                    set_label_text(st.lbl_status, &format!("Đã xuất {count} từ ra tệp .txt"));
                }
            }),
            Err(err) => show_info_modal(dlg, TITLE, &format!("Không xuất được từ điển. {err}")),
        }
    }
}

unsafe extern "C" fn on_dict_save(_: *mut GtkWidget, _: *mut c_void) {
    let dlg = DICT_DLG.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            sync_visible_into_all(st);
            st.saved = true;
            return st.dlg;
        }
        ptr::null_mut()
    });
    if !dlg.is_null() {
        unsafe { gtk_widget_destroy(dlg) };
    }
}

unsafe extern "C" fn on_dict_cancel(_: *mut GtkWidget, _: *mut c_void) {
    if let Some(dlg) = DICT_DLG.with(|c| c.borrow().as_ref().map(|w| w.dlg)) {
        unsafe { gtk_widget_destroy(dlg) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn a_corrected_word_is_kept_once() {
        let all = words(&["ẩn", "hiện"]);
        let first = words(&["hiện", "abx"]);
        let merged = merge_visible_words(&all, &words(&["hiện"]), &first);
        assert_eq!(merged, words(&["ẩn", "hiện", "abx"]));
        let second = merge_visible_words(&merged, &first, &words(&["hiện", "abc"]));
        assert_eq!(second, words(&["ẩn", "hiện", "abc"]));
    }

    #[test]
    fn editing_the_same_word_twice_leaves_one_copy() {
        let mut all = words(&["ẩn", "hiện"]);
        let mut displayed = words(&["hiện"]);
        keep_visible_words(&mut all, &mut displayed, words(&["hiện", "abx"]));
        assert_eq!(all, words(&["ẩn", "hiện", "abx"]));
        keep_visible_words(&mut all, &mut displayed, words(&["hiện", "abc"]));
        assert_eq!(all, words(&["ẩn", "hiện", "abc"]));
        keep_visible_words(&mut all, &mut displayed, words(&["hiện"]));
        assert_eq!(all, words(&["ẩn", "hiện"]));
    }
}
