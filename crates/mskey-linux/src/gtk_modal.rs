use std::cell::RefCell;
use std::ffi::c_void;
use std::os::raw::c_int;
use std::rc::Rc;

use crate::gtk_ffi::{
    GtkWidget, GtkWindow, connect_signal, gtk_container_add, gtk_editable_select_region, gtk_label_set_line_wrap,
    gtk_label_set_max_width_chars, gtk_label_set_width_chars, gtk_widget_destroy, gtk_widget_grab_focus,
    gtk_widget_hide, gtk_widget_set_hexpand, gtk_widget_set_no_show_all, gtk_widget_set_sensitive,
    gtk_widget_show,
};
use crate::gtk_helpers::{
    MESSAGE_CHARS, create_modal_gtk, lay_out_hosted, make_action_bar, make_button, make_entry_placeholder,
    make_label, make_vbox, pack, read_entry, run_modal_gtk, set_label_text,
};
use crate::gtk_theme::add_css_class;

pub struct PromptField<'a> {
    pub label: &'a str,
    pub placeholder: &'a str,
    pub initial: &'a str,
    pub is_required: bool,
}

pub type PromptCheck = Rc<dyn Fn(*mut GtkWindow, &[String]) -> Result<(), (usize, String)>>;

pub fn accept_any() -> PromptCheck {
    Rc::new(|_, _| Ok(()))
}

struct Prompt {
    dialog: *mut GtkWidget,
    entries: Vec<(*mut GtkWidget, bool)>,
    confirm: *mut GtkWidget,
    problem: *mut GtkWidget,
    check: PromptCheck,
    answer: Option<Vec<String>>,
}

thread_local! {
    static PROMPT: RefCell<Option<Prompt>> = const { RefCell::new(None) };
}

fn show_problem(dialog: *mut GtkWidget, problem: *mut GtkWidget, reason: &str) {
    unsafe {
        if reason.is_empty() {
            gtk_widget_hide(problem);
        } else {
            set_label_text(problem, reason);
            gtk_widget_show(problem);
        }
    }
    lay_out_hosted(dialog);
}

unsafe extern "C" fn on_prompt_accept(_: *mut GtkWidget, _: *mut c_void) {
    let Some((dialog, entries, problem, check)) = PROMPT.with_borrow(|slot| {
        slot.as_ref().map(|prompt| (prompt.dialog, prompt.entries.clone(), prompt.problem, prompt.check.clone()))
    }) else {
        return;
    };
    let typed: Vec<String> = entries.iter().map(|(entry, _)| read_entry(*entry)).collect();
    let missing = entries.iter().zip(&typed).position(|((_, is_required), text)| *is_required && text.trim().is_empty());
    let verdict = match missing {
        Some(field) => Err((field, String::new())),
        None => check(dialog, &typed),
    };
    match verdict {
        Ok(()) => {
            PROMPT.with_borrow_mut(|slot| {
                if let Some(prompt) = slot.as_mut() {
                    prompt.answer = Some(typed);
                }
            });
            unsafe { gtk_widget_destroy(dialog) };
        }
        Err((field, reason)) => {
            show_problem(dialog, problem, &reason);
            if let Some((entry, _)) = entries.get(field) {
                unsafe {
                    gtk_widget_grab_focus(*entry);
                    gtk_editable_select_region(*entry, 0, -1);
                }
            }
        }
    }
}

unsafe extern "C" fn on_prompt_change(_: *mut GtkWidget, _: *mut c_void) {
    let Some((dialog, entries, confirm, problem)) = PROMPT.with_borrow(|slot| {
        slot.as_ref().map(|prompt| (prompt.dialog, prompt.entries.clone(), prompt.confirm, prompt.problem))
    }) else {
        return;
    };
    let is_complete = entries.iter().all(|(entry, is_required)| !is_required || !read_entry(*entry).trim().is_empty());
    unsafe { gtk_widget_set_sensitive(confirm, c_int::from(is_complete)) };
    show_problem(dialog, problem, "");
}

unsafe extern "C" fn on_prompt_cancel(_: *mut GtkWidget, _: *mut c_void) {
    if let Some(dialog) = PROMPT.with_borrow(|slot| slot.as_ref().map(|prompt| prompt.dialog)) {
        unsafe { gtk_widget_destroy(dialog) };
    }
}

pub fn prompt_fields(
    parent: *mut GtkWindow,
    title: &str,
    fields: &[PromptField],
    accept: &str,
    check: PromptCheck,
) -> Option<Vec<String>> {
    let dialog = create_modal_gtk(parent, title, 400, 0);
    let root = make_vbox(12);
    let mut entries = Vec::new();
    for field in fields {
        let column = make_vbox(4);
        let entry = make_entry_placeholder(field.initial, field.placeholder);
        unsafe { gtk_widget_set_hexpand(entry, 1) };
        pack(column, make_label(field.label, true), false, false, 0);
        pack(column, entry, false, false, 0);
        pack(root, column, false, false, 0);
        connect_signal(entry, "activate", on_prompt_accept as *const c_void, 0);
        connect_signal(entry, "changed", on_prompt_change as *const c_void, 0);
        entries.push((entry, field.is_required));
    }
    let problem = make_label("", false);
    add_css_class(problem, "msk-note");
    unsafe {
        gtk_label_set_line_wrap(problem, 1);
        gtk_label_set_width_chars(problem, MESSAGE_CHARS);
        gtk_label_set_max_width_chars(problem, MESSAGE_CHARS);
        gtk_widget_set_no_show_all(problem, 1);
    }
    pack(root, problem, false, false, 0);
    let cancel = make_button("Huỷ", false);
    let confirm = make_button(accept, true);
    pack(root, make_action_bar(&[], &[cancel, confirm]), false, false, 0);
    unsafe { gtk_container_add(dialog, root) };
    connect_signal(cancel, "clicked", on_prompt_cancel as *const c_void, 0);
    connect_signal(confirm, "clicked", on_prompt_accept as *const c_void, 0);
    let outer = PROMPT.replace(Some(Prompt { dialog, entries: entries.clone(), confirm, problem, check, answer: None }));
    unsafe { on_prompt_change(confirm, std::ptr::null_mut()) };
    if let Some((entry, _)) = entries.first() {
        unsafe {
            gtk_widget_grab_focus(*entry);
            gtk_editable_select_region(*entry, 0, -1);
        }
    }
    run_modal_gtk(dialog);
    PROMPT.replace(outer).and_then(|prompt| prompt.answer)
}
