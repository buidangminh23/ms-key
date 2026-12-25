use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::os::raw::{c_char, c_int};
use std::ptr;
use std::rc::Rc;

use crate::gio_ffi::{
    cstr, from_cstr, g_free, g_main_loop_new, g_main_loop_quit, g_main_loop_run, g_main_loop_unref,
    g_source_remove, g_timeout_add,
};
use crate::gtk_ffi::{
    GTK_ALIGN_CENTER, GTK_ALIGN_START, GTK_ORIENTATION_HORIZONTAL, GTK_ORIENTATION_VERTICAL,
    GTK_POLICY_AUTOMATIC, GTK_POLICY_NEVER, GTK_WIN_POS_CENTER, GTK_WINDOW_TOPLEVEL, GTK_WRAP_WORD_CHAR,
    GtkAllocation, GtkClipboard, GtkRequisition, GtkTextIter, GtkWidget, GtkWindow, PANGO_ELLIPSIZE_END,
    PANGO_WRAP_WORD_CHAR, connect_signal, g_list_free, g_list_length, g_list_nth_data, g_object_set,
    g_signal_stop_emission_by_name, g_type_check_instance_is_a, gdk_atom_intern_static_string, gdk_atom_name,
    gdk_display_get_default, gdk_selection_owner_get_for_display, gdk_window_process_all_updates,
    gtk_bin_get_child, gtk_box_get_type, gtk_box_new, gtk_box_pack_end, gtk_box_pack_start,
    gtk_button_new_with_label, gtk_cell_layout_get_cells, gtk_clipboard_get_for_display,
    gtk_clipboard_request_targets, gtk_clipboard_request_text, gtk_clipboard_set_text, gtk_combo_box_get_active,
    gtk_combo_box_set_active, gtk_combo_box_text_append_text, gtk_combo_box_text_new, gtk_container_add,
    gtk_container_get_children, gtk_container_remove, gtk_container_set_border_width, gtk_entry_get_text,
    gtk_entry_new, gtk_entry_set_placeholder_text, gtk_entry_set_text, gtk_events_pending, gtk_grid_new,
    gtk_grid_set_column_spacing, gtk_grid_set_row_spacing, gtk_label_new, gtk_label_set_ellipsize,
    gtk_label_set_line_wrap, gtk_label_set_line_wrap_mode, gtk_label_set_max_width_chars, gtk_label_set_text,
    gtk_label_set_width_chars, gtk_label_set_xalign, gtk_label_set_yalign, gtk_main, gtk_main_iteration_do,
    gtk_main_quit, gtk_offscreen_window_new, gtk_scrolled_window_new, gtk_scrolled_window_set_policy,
    gtk_text_buffer_get_end_iter, gtk_text_buffer_get_start_iter, gtk_text_buffer_get_text,
    gtk_text_buffer_set_text, gtk_text_view_get_buffer, gtk_text_view_set_wrap_mode, gtk_widget_destroy,
    gtk_widget_get_parent, gtk_widget_get_preferred_height_for_width, gtk_widget_get_preferred_size, gtk_widget_hide, gtk_widget_set_halign,
    gtk_widget_set_hexpand, gtk_widget_set_margin_start, gtk_widget_set_no_show_all, gtk_widget_show,
    gtk_widget_set_size_request, gtk_widget_set_tooltip_text, gtk_widget_set_valign, gtk_widget_set_vexpand,
    gtk_widget_show_all, gtk_widget_size_allocate, gtk_window_new, gtk_window_set_default_size,
    gtk_window_set_modal, gtk_window_set_position, gtk_window_set_title, gtk_window_set_transient_for,
};
use crate::gtk_theme::{add_css_class, current_dark};
use crate::settings_state::dialog_size;
use crate::settings_ui::{IconSlot, Tint, icon_image, paint_icon, px, set_a11y_name, ui_scale};
use crate::settings_window::work_area;

pub const COMBO_WIDTH: i32 = 176;
pub const CHIP_SLOT: i32 = 96;
pub const CHIP_CHARS: c_int = 10;
const CHEVRON: i32 = 16;

pub fn make_hbox(spacing: i32) -> *mut GtkWidget {
    unsafe { gtk_box_new(GTK_ORIENTATION_HORIZONTAL, px(spacing)) }
}

pub fn make_vbox(spacing: i32) -> *mut GtkWidget {
    unsafe { gtk_box_new(GTK_ORIENTATION_VERTICAL, px(spacing)) }
}

pub fn pack(bx: *mut GtkWidget, child: *mut GtkWidget, expand: bool, fill: bool, pad: u32) {
    unsafe {
        gtk_box_pack_start(bx, child, if expand { 1 } else { 0 }, if fill { 1 } else { 0 }, pad);
    }
}

pub fn make_grid(row_gap: i32, col_gap: i32) -> *mut GtkWidget {
    unsafe {
        let g = gtk_grid_new();
        gtk_grid_set_row_spacing(g, px(row_gap) as u32);
        gtk_grid_set_column_spacing(g, px(col_gap) as u32);
        g
    }
}

pub fn make_label(text: &str, subtle: bool) -> *mut GtkWidget {
    let ct = cstr(text);
    unsafe {
        let l = gtk_label_new(ct.as_ptr());
        gtk_label_set_xalign(l, 0.0);
        if subtle {
            add_css_class(l, "subtle-text");
        }
        l
    }
}

pub fn set_label_text(lbl: *mut GtkWidget, text: &str) {
    let ct = cstr(text);
    unsafe {
        gtk_label_set_text(lbl, ct.as_ptr());
    }
}

pub fn make_button(text: &str, primary: bool) -> *mut GtkWidget {
    let ct = cstr(text);
    unsafe {
        let b = gtk_button_new_with_label(ct.as_ptr());
        if primary {
            add_css_class(b, "primary-btn");
        }
        b
    }
}

pub fn make_spacer() -> *mut GtkWidget {
    let spacer = make_label("", false);
    unsafe { gtk_widget_set_hexpand(spacer, 1) };
    spacer
}

pub fn make_action_bar(left: &[*mut GtkWidget], right: &[*mut GtkWidget]) -> *mut GtkWidget {
    let bar = make_hbox(8);
    for button in left {
        pack(bar, *button, false, false, 0);
    }
    pack(bar, make_spacer(), true, true, 0);
    for button in right {
        pack(bar, *button, false, false, 0);
    }
    bar
}

pub fn make_group(title: &str) -> (*mut GtkWidget, *mut GtkWidget) {
    let block = make_vbox(8);
    let heading = make_label(title, false);
    add_css_class(heading, "msk-h");
    let card = make_vbox(0);
    add_css_class(card, "msk-card");
    pack(block, heading, false, false, 0);
    pack(block, card, false, false, 0);
    (block, card)
}

pub fn add_group_row(card: *mut GtkWidget, title: &str, control: *mut GtkWidget) -> *mut GtkWidget {
    let row = make_hbox(12);
    add_css_class(row, "msk-row");
    let is_first = unsafe {
        let children = gtk_container_get_children(card);
        let count = g_list_length(children);
        g_list_free(children);
        count == 0
    };
    if !is_first {
        add_css_class(row, "msk-sep");
    }
    let label = make_label(title, false);
    unsafe {
        gtk_widget_set_hexpand(label, 1);
        gtk_widget_set_valign(control, GTK_ALIGN_CENTER);
        crate::gtk_ffi::gtk_label_set_mnemonic_widget(label, control);
    }
    set_a11y_name(control, title);
    pack(row, label, true, true, 0);
    unsafe { gtk_box_pack_end(row, control, 0, 0, 0) };
    pack(card, row, false, false, 0);
    row
}

pub fn make_scroller(child: *mut GtkWidget) -> *mut GtkWidget {
    unsafe {
        let scroller = gtk_scrolled_window_new(ptr::null_mut(), ptr::null_mut());
        add_css_class(scroller, "msk-box");
        gtk_widget_set_hexpand(scroller, 1);
        gtk_widget_set_vexpand(scroller, 1);
        gtk_scrolled_window_set_policy(scroller, GTK_POLICY_NEVER, GTK_POLICY_AUTOMATIC);
        gtk_container_add(scroller, child);
        scroller
    }
}

pub fn make_chip(text: &str) -> *mut GtkWidget {
    let chip = make_label(text, false);
    add_css_class(chip, "msk-kbd");
    unsafe { gtk_label_set_xalign(chip, 0.5) };
    chip
}

pub fn make_key_chips(keys: &[String]) -> *mut GtkWidget {
    let holder = make_hbox(4);
    for key in keys {
        pack(holder, make_chip(key), false, false, 0);
    }
    holder
}

pub fn make_chip_slot(shortcut: &str, is_dimmed: bool) -> *mut GtkWidget {
    let slot = make_hbox(0);
    let chip = make_chip(shortcut);
    let hint = cstr(shortcut);
    unsafe {
        gtk_widget_set_size_request(slot, px(CHIP_SLOT), -1);
        gtk_widget_set_halign(chip, GTK_ALIGN_START);
        gtk_widget_set_valign(chip, GTK_ALIGN_CENTER);
        gtk_label_set_ellipsize(chip, PANGO_ELLIPSIZE_END);
        gtk_label_set_max_width_chars(chip, CHIP_CHARS);
        gtk_widget_set_tooltip_text(chip, hint.as_ptr());
    }
    if is_dimmed {
        add_css_class(chip, "msk-dim");
    }
    pack(slot, chip, false, false, 0);
    slot
}

unsafe extern "C" fn on_combo_scroll(widget: *mut GtkWidget, _: *mut c_void, _: *mut c_void) -> c_int {
    unsafe { g_signal_stop_emission_by_name(widget, c"scroll-event".as_ptr()) };
    0
}

fn is_box(widget: *mut GtkWidget) -> bool {
    !widget.is_null() && unsafe { g_type_check_instance_is_a(widget, gtk_box_get_type()) } != 0
}

pub fn dress_combo(combo: *mut GtkWidget, text_chars: c_int) -> Option<*mut GtkWidget> {
    connect_signal(combo, "scroll-event", on_combo_scroll as *const c_void, 0);
    unsafe {
        let cells = gtk_cell_layout_get_cells(combo);
        if g_list_length(cells) > 0 {
            let (ellipsize, width) = (cstr("ellipsize"), cstr("max-width-chars"));
            g_object_set(
                g_list_nth_data(cells, 0),
                ellipsize.as_ptr(),
                PANGO_ELLIPSIZE_END,
                width.as_ptr(),
                text_chars,
                ptr::null::<u8>(),
            );
        }
        g_list_free(cells);
        let cell = gtk_bin_get_child(combo);
        let holder = if cell.is_null() { ptr::null_mut() } else { gtk_widget_get_parent(cell) };
        if !is_box(holder) {
            return None;
        }
        let children = gtk_container_get_children(holder);
        for index in 0..g_list_length(children) {
            let child = g_list_nth_data(children, index);
            if child != cell {
                gtk_widget_set_no_show_all(child, 1);
                gtk_widget_hide(child);
            }
        }
        g_list_free(children);
        let image = icon_image(CHEVRON);
        gtk_widget_set_margin_start(image, px(4));
        gtk_box_pack_end(holder, image, 0, 0, 0);
        gtk_widget_show(image);
        Some(image)
    }
}

pub fn paint_chevron(image: *mut GtkWidget) {
    paint_icon(&IconSlot { image, name: "chevron", tint: Tint::Text }, CHEVRON, current_dark(), true);
}

pub fn make_combo(items: &[&str]) -> *mut GtkWidget {
    unsafe {
        let cb = gtk_combo_box_text_new();
        for &it in items {
            let ct = cstr(it);
            gtk_combo_box_text_append_text(cb, ct.as_ptr());
        }
        gtk_combo_box_set_active(cb, 0);
        gtk_widget_set_size_request(cb, px(COMBO_WIDTH), px(32));
        if let Some(image) = dress_combo(cb, 10) {
            paint_chevron(image);
        }
        cb
    }
}

pub fn get_combo(cb: *mut GtkWidget) -> usize {
    unsafe { gtk_combo_box_get_active(cb).max(0) as usize }
}

pub fn make_entry_placeholder(val: &str, placeholder: &str) -> *mut GtkWidget {
    let e = make_entry(val);
    let cp = cstr(placeholder);
    unsafe {
        gtk_entry_set_placeholder_text(e, cp.as_ptr());
    }
    set_a11y_name(e, placeholder);
    e
}

pub fn make_entry(val: &str) -> *mut GtkWidget {
    let cv = cstr(val);
    unsafe {
        let e = gtk_entry_new();
        gtk_entry_set_text(e, cv.as_ptr());
        e
    }
}

pub fn read_entry(e: *mut GtkWidget) -> String {
    unsafe { from_cstr(gtk_entry_get_text(e)) }
}

pub fn write_entry(e: *mut GtkWidget, val: &str) {
    let cv = cstr(val);
    unsafe {
        gtk_entry_set_text(e, cv.as_ptr());
    }
}

pub fn write_textview(tv: *mut GtkWidget, val: &str) {
    let cv = cstr(val);
    unsafe {
        gtk_text_view_set_wrap_mode(tv, GTK_WRAP_WORD_CHAR);
        let buf = gtk_text_view_get_buffer(tv);
        gtk_text_buffer_set_text(buf, cv.as_ptr(), -1);
    }
}

pub fn read_textview(tv: *mut GtkWidget) -> String {
    unsafe {
        let buf = gtk_text_view_get_buffer(tv);
        let mut s = GtkTextIter { dummy: [0; 80] };
        let mut e = GtkTextIter { dummy: [0; 80] };
        gtk_text_buffer_get_start_iter(buf, &mut s);
        gtk_text_buffer_get_end_iter(buf, &mut e);
        let ptr = gtk_text_buffer_get_text(buf, &s, &e, 1);
        let out = from_cstr(ptr);
        g_free(ptr as *mut c_void);
        out
    }
}

pub fn clear_listbox(lb: *mut GtkWidget) {
    unsafe {
        let list = gtk_container_get_children(lb);
        let count = g_list_length(list);
        for i in 0..count {
            let item = g_list_nth_data(list, i);
            if !item.is_null() {
                gtk_container_remove(lb, item);
            }
        }
        g_list_free(list);
    }
}

pub const STANDARD_CLIPBOARD: &str = "CLIPBOARD";
pub const PRIMARY_SELECTION: &str = "PRIMARY";
const CLIPBOARD_REPLY_MS: u32 = 1000;

enum ClipboardReply {
    Text(Option<String>),
    Targets(Vec<String>),
}

#[derive(Default)]
struct ClipboardWait {
    reply: RefCell<Option<ClipboardReply>>,
    main_loop: Cell<*mut c_void>,
    timed_out: Cell<bool>,
}

fn selection_clipboard(selection: &str) -> Option<*mut GtkClipboard> {
    unsafe {
        let display = gdk_display_get_default();
        if display.is_null() {
            return None;
        }
        let atom = gdk_atom_intern_static_string(selection_name(selection).as_ptr());
        let clipboard = gtk_clipboard_get_for_display(display, atom);
        (!clipboard.is_null()).then_some(clipboard)
    }
}

fn selection_name(selection: &str) -> &'static std::ffi::CStr {
    if selection == PRIMARY_SELECTION { c"PRIMARY" } else { c"CLIPBOARD" }
}

unsafe fn finish_clipboard_wait(data: *mut c_void, reply: ClipboardReply) {
    let wait = unsafe { Rc::from_raw(data as *const ClipboardWait) };
    wait.reply.replace(Some(reply));
    let main_loop = wait.main_loop.get();
    if !main_loop.is_null() {
        unsafe { g_main_loop_quit(main_loop) };
    }
}

unsafe extern "C" fn on_clipboard_text(_: *mut GtkClipboard, text: *const c_char, data: *mut c_void) {
    let text = (!text.is_null()).then(|| unsafe { from_cstr(text) });
    unsafe { finish_clipboard_wait(data, ClipboardReply::Text(text)) };
}

unsafe extern "C" fn on_clipboard_targets(
    _: *mut GtkClipboard,
    atoms: *mut *mut c_void,
    count: c_int,
    data: *mut c_void,
) {
    let count = if atoms.is_null() { 0 } else { usize::try_from(count).unwrap_or(0) };
    let names = (0..count)
        .map(|index| unsafe {
            let raw = gdk_atom_name(*atoms.add(index));
            let name = from_cstr(raw);
            g_free(raw as *mut c_void);
            name
        })
        .collect();
    unsafe { finish_clipboard_wait(data, ClipboardReply::Targets(names)) };
}

unsafe extern "C" fn on_clipboard_wait_timeout(data: *mut c_void) -> c_int {
    let wait = unsafe { &*(data as *const ClipboardWait) };
    wait.timed_out.set(true);
    let main_loop = wait.main_loop.get();
    if !main_loop.is_null() {
        unsafe { g_main_loop_quit(main_loop) };
    }
    0
}

fn wait_for_clipboard(
    selection: &str,
    request: impl FnOnce(*mut GtkClipboard, *mut c_void),
) -> Option<ClipboardReply> {
    let clipboard = selection_clipboard(selection)?;
    let wait = Rc::new(ClipboardWait { main_loop: Cell::new(ptr::null_mut()), ..Default::default() });
    request(clipboard, Rc::into_raw(wait.clone()) as *mut c_void);
    if wait.reply.borrow().is_none() {
        unsafe {
            let main_loop = g_main_loop_new(ptr::null_mut(), 0);
            wait.main_loop.set(main_loop);
            let timer = g_timeout_add(
                CLIPBOARD_REPLY_MS,
                Some(on_clipboard_wait_timeout),
                Rc::as_ptr(&wait) as *mut c_void,
            );
            g_main_loop_run(main_loop);
            wait.main_loop.set(ptr::null_mut());
            if !wait.timed_out.get() {
                g_source_remove(timer);
            }
            g_main_loop_unref(main_loop);
        }
    }
    wait.reply.take()
}

pub fn read_selection_text_gtk(selection: &str) -> Option<String> {
    let reply = wait_for_clipboard(selection, |clipboard, data| unsafe {
        gtk_clipboard_request_text(clipboard, Some(on_clipboard_text), data);
    });
    match reply {
        Some(ClipboardReply::Text(text)) => text,
        _ => None,
    }
}

pub fn read_selection_targets_gtk(selection: &str) -> Option<Vec<String>> {
    let reply = wait_for_clipboard(selection, |clipboard, data| unsafe {
        gtk_clipboard_request_targets(clipboard, Some(on_clipboard_targets), data);
    });
    match reply {
        Some(ClipboardReply::Targets(targets)) => Some(targets),
        _ => None,
    }
}

pub fn owns_selection_gtk(selection: &str) -> bool {
    unsafe {
        let display = gdk_display_get_default();
        if display.is_null() {
            return false;
        }
        let atom = gdk_atom_intern_static_string(selection_name(selection).as_ptr());
        !gdk_selection_owner_get_for_display(display, atom).is_null()
    }
}

pub fn write_selection_gtk(selection: &str, text: &str) -> bool {
    let Some(clipboard) = selection_clipboard(selection) else {
        return false;
    };
    let ct = cstr(text);
    unsafe { gtk_clipboard_set_text(clipboard, ct.as_ptr(), -1) };
    owns_selection_gtk(selection)
}

pub fn read_clipboard_gtk() -> String {
    read_selection_text_gtk(STANDARD_CLIPBOARD).unwrap_or_default()
}

pub fn write_clipboard_gtk(text: &str) -> bool {
    write_selection_gtk(STANDARD_CLIPBOARD, text)
}

pub type DialogHost = Box<dyn FnOnce(*mut GtkWidget)>;

thread_local! {
    static IS_HOSTING: Cell<bool> = const { Cell::new(false) };
    static HOSTS: RefCell<VecDeque<DialogHost>> = const { RefCell::new(VecDeque::new()) };
    static HOSTED_SIZES: RefCell<Vec<(*mut GtkWidget, (i32, i32))>> = const { RefCell::new(Vec::new()) };
    static CONFIRMED: Cell<bool> = const { Cell::new(false) };
}

pub fn is_hosting_dialogs() -> bool {
    IS_HOSTING.get()
}

pub fn host_dialogs<R>(hosts: Vec<DialogHost>, work: impl FnOnce() -> R) -> R {
    let before = IS_HOSTING.replace(true);
    let waiting = HOSTS.replace(hosts.into());
    let out = work();
    HOSTS.set(waiting);
    IS_HOSTING.set(before);
    out
}

fn is_hosted_open(dialog: *mut GtkWidget) -> bool {
    HOSTED_SIZES.with_borrow(|open| open.iter().any(|(known, _)| *known == dialog))
}

unsafe extern "C" fn on_modal_destroy(dialog: *mut GtkWidget, _: *mut c_void) {
    let was_hosted = HOSTED_SIZES.with_borrow_mut(|open| {
        let before = open.len();
        open.retain(|(known, _)| *known != dialog);
        open.len() != before
    });
    if !was_hosted {
        unsafe { gtk_main_quit() };
    }
}

pub fn create_modal_gtk(parent: *mut GtkWindow, title: &str, w: i32, h: i32) -> *mut GtkWidget {
    let ct = cstr(title);
    let is_hosted = is_hosting_dialogs();
    let (width, height) = dialog_size(w, h, ui_scale(), if is_hosted { None } else { work_area() });
    unsafe {
        let win = if is_hosted { gtk_offscreen_window_new() } else { gtk_window_new(GTK_WINDOW_TOPLEVEL) };
        add_css_class(win, "mskey-window");
        gtk_container_set_border_width(win, px(16) as u32);
        if is_hosted {
            HOSTED_SIZES.with_borrow_mut(|open| open.push((win, (width, height))));
        } else {
            gtk_window_set_title(win, ct.as_ptr());
            gtk_window_set_default_size(win, width, height);
            gtk_window_set_position(win, GTK_WIN_POS_CENTER);
            if !parent.is_null() {
                gtk_window_set_transient_for(win, parent);
                gtk_window_set_modal(win, 1);
            }
        }
        connect_signal(win, "destroy", on_modal_destroy as *const c_void, 0);
        win
    }
}

pub fn lay_out_hosted(dialog: *mut GtkWidget) -> (i32, i32) {
    let Some((width, height)) =
        HOSTED_SIZES.with_borrow(|open| open.iter().find(|(known, _)| *known == dialog).map(|(_, size)| *size))
    else {
        return (0, 0);
    };
    let (mut least, mut natural) = (GtkRequisition::default(), GtkRequisition::default());
    unsafe {
        gtk_widget_set_size_request(dialog, -1, -1);
        gtk_widget_get_preferred_size(dialog, &mut least, &mut natural);
    }
    let fit = |asked: i32, least: i32, natural: i32| if asked > 0 { asked.max(least) } else { natural };
    let wide = fit(width, least.width, natural.width);
    let (mut least_high, mut natural_high): (c_int, c_int) = (0, 0);
    unsafe { gtk_widget_get_preferred_height_for_width(dialog, wide, &mut least_high, &mut natural_high) };
    let size = (wide, fit(height, least_high, natural_high));
    unsafe { gtk_widget_set_size_request(dialog, size.0, size.1) };
    for _ in 0..3 {
        unsafe {
            while gtk_events_pending() != 0 {
                gtk_main_iteration_do(0);
            }
            let mut area = GtkAllocation { x: 0, y: 0, width: size.0, height: size.1 };
            gtk_widget_size_allocate(dialog, &mut area);
            gdk_window_process_all_updates();
        }
    }
    size
}

unsafe extern "C" fn on_msg_close_click(_: *mut GtkWidget, win: *mut c_void) {
    unsafe { gtk_widget_destroy(win as *mut GtkWidget) };
}

pub const MESSAGE_CHARS: c_int = 44;

fn make_message_label(msg: &str) -> *mut GtkWidget {
    let label = make_label(msg, false);
    unsafe {
        gtk_label_set_line_wrap(label, 1);
        gtk_label_set_line_wrap_mode(label, PANGO_WRAP_WORD_CHAR);
        gtk_label_set_width_chars(label, MESSAGE_CHARS);
        gtk_label_set_max_width_chars(label, MESSAGE_CHARS);
        gtk_label_set_yalign(label, 0.0);
        gtk_widget_set_valign(label, GTK_ALIGN_START);
    }
    label
}

unsafe extern "C" fn on_confirm_click(_: *mut GtkWidget, win: *mut c_void) {
    CONFIRMED.set(true);
    unsafe { gtk_widget_destroy(win as *mut GtkWidget) };
}

pub fn show_confirm_modal(parent: *mut GtkWindow, title: &str, msg: &str, accept: &str) -> bool {
    let dlg = create_modal_gtk(parent, title, 400, 0);
    let vbox = make_vbox(16);
    pack(vbox, make_message_label(msg), false, false, 0);
    let cancel_btn = make_button("Huỷ", false);
    let accept_btn = make_button(accept, true);
    pack(vbox, make_action_bar(&[], &[cancel_btn, accept_btn]), false, false, 0);
    unsafe { gtk_container_add(dlg, vbox) };
    connect_signal(cancel_btn, "clicked", on_msg_close_click as *const c_void, dlg as usize);
    connect_signal(accept_btn, "clicked", on_confirm_click as *const c_void, dlg as usize);
    CONFIRMED.set(false);
    run_modal_gtk(dlg);
    CONFIRMED.replace(false)
}

pub fn show_info_modal(parent: *mut GtkWindow, title: &str, msg: &str) {
    let dlg = create_modal_gtk(parent, title, 400, 0);
    let vbox = make_vbox(16);
    let close_btn = make_button("Đóng", true);
    pack(vbox, make_message_label(msg), false, false, 0);
    pack(vbox, make_action_bar(&[], &[close_btn]), false, false, 0);
    unsafe {
        gtk_container_add(dlg, vbox);
        connect_signal(close_btn, "clicked", on_msg_close_click as *const c_void, dlg as usize);
    }
    run_modal_gtk(dlg);
}

pub fn run_modal_gtk(modal: *mut GtkWidget) {
    unsafe { gtk_widget_show_all(modal) };
    if !is_hosted_open(modal) {
        unsafe { gtk_main() };
        return;
    }
    lay_out_hosted(modal);
    if let Some(host) = HOSTS.with_borrow_mut(VecDeque::pop_front) {
        host(modal);
    }
    if is_hosted_open(modal) {
        unsafe { gtk_widget_destroy(modal) };
    }
}
