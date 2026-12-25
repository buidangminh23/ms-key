use std::ffi::c_void;
use std::os::raw::c_int;
use std::ptr;

use crate::gio_ffi::cstr;
use crate::gtk_ffi::{
    GTK_ALIGN_CENTER, GTK_ALIGN_START, GtkWidget, PANGO_ELLIPSIZE_END, PANGO_ELLIPSIZE_MIDDLE, connect_signal,
    g_list_free, g_list_length, g_list_nth_data, g_object_set, gtk_box_pack_end, gtk_box_pack_start, gtk_button_new,
    gtk_button_new_with_label, gtk_button_set_label, gtk_combo_box_set_active, gtk_combo_box_text_append_text,
    gtk_combo_box_text_new, gtk_container_add, gtk_container_get_children, gtk_entry_new,
    gtk_entry_set_placeholder_text, gtk_label_set_ellipsize, gtk_label_set_max_width_chars,
    gtk_label_set_mnemonic_widget, gtk_label_set_text, gtk_label_set_xalign, gtk_radio_button_new_from_widget,
    gtk_switch_new, gtk_switch_set_active, gtk_toggle_button_set_active, gtk_toggle_button_set_mode,
    gtk_widget_destroy, gtk_widget_get_toplevel, gtk_widget_set_halign, gtk_widget_set_hexpand,
    gtk_widget_set_sensitive, gtk_widget_set_size_request, gtk_widget_set_tooltip_text, gtk_widget_set_valign,
    gtk_widget_show_all, gtk_window_get_focus_visible,
};
use crate::gtk_helpers::{CHIP_CHARS, CHIP_SLOT, COMBO_WIDTH, dress_combo};
use crate::settings_actions::{
    on_button, on_combo, on_keys, on_radio, on_switch, on_try_click, on_try_focus_out, on_try_key,
};
use crate::settings_model::Choice;
use crate::settings_pages::{ButtonView, Control, GroupView, RowId, RowView, chip_name};
use crate::settings_ui::{
    Bound, BoundControl, IconSlot, Tint, add_class, hbox, icon_image, px, set_a11y_name, set_class,
    set_widget_name, text, track, vbox, while_syncing,
};

pub struct BuiltPage {
    pub root: *mut GtkWidget,
    pub bound: Vec<Bound>,
    pub icons: Vec<IconSlot>,
    pub chevrons: Vec<*mut GtkWidget>,
}

struct PageParts {
    icons: Vec<IconSlot>,
    chevrons: Vec<*mut GtkWidget>,
}

pub const KEY_FOCUS_CLASS: &str = "msk-kf";

unsafe extern "C" fn on_switch_focus(widget: *mut GtkWidget, _: *mut c_void, gains: usize) -> c_int {
    let shows = gains != 0 && unsafe { gtk_window_get_focus_visible(gtk_widget_get_toplevel(widget)) } != 0;
    set_class(widget, KEY_FOCUS_CLASS, shows);
    0
}

pub const ICON_BUTTON: i32 = 18;

fn pack(parent: *mut GtkWidget, child: *mut GtkWidget, expands: bool) {
    unsafe { gtk_box_pack_start(parent, child, c_int::from(expands), c_int::from(expands), 0) };
}

fn tag(row: usize, part: usize) -> usize {
    row | (part << 16)
}

pub fn untag(data: usize) -> (usize, usize) {
    (data & 0xFFFF, data >> 16)
}

fn center(widget: *mut GtkWidget) {
    unsafe { gtk_widget_set_valign(widget, GTK_ALIGN_CENTER) };
}

fn make_switch(view: &RowView, row: usize, on: bool) -> *mut GtkWidget {
    let widget = track(unsafe { gtk_switch_new() });
    unsafe {
        gtk_switch_set_active(widget, c_int::from(on));
        gtk_widget_set_size_request(widget, px(40), px(22));
    }
    center(widget);
    set_a11y_name(widget, &view.label);
    connect_signal(widget, "notify::active", on_switch as *const c_void, tag(row, 0));
    connect_signal(widget, "focus-in-event", on_switch_focus as *const c_void, 1);
    connect_signal(widget, "focus-out-event", on_switch_focus as *const c_void, 0);
    widget
}

fn make_combo(
    view: &RowView,
    row: usize,
    options: &[String],
    active: usize,
    chevrons: &mut Vec<*mut GtkWidget>,
) -> *mut GtkWidget {
    let widget = track(unsafe { gtk_combo_box_text_new() });
    for option in options {
        let item = cstr(option);
        unsafe { gtk_combo_box_text_append_text(widget, item.as_ptr()) };
    }
    let is_profile = view.id == RowId::Choice(Choice::Profile);
    let is_narrow = is_profile && view.buttons.len() > 1;
    unsafe {
        gtk_combo_box_set_active(widget, active as c_int);
        gtk_widget_set_size_request(widget, px(if is_narrow { 136 } else { COMBO_WIDTH }), px(32));
    }
    chevrons.extend(dress_combo(widget, 10));
    center(widget);
    set_a11y_name(widget, &view.label);
    connect_signal(widget, "changed", on_combo as *const c_void, tag(row, 0));
    widget
}

pub fn fill_keys(button: *mut GtkWidget, chips: &[String]) {
    unsafe {
        let children = gtk_container_get_children(button);
        for index in 0..g_list_length(children) {
            gtk_widget_destroy(g_list_nth_data(children, index));
        }
        g_list_free(children);
    }
    let holder = hbox(4, "");
    for chip in chips {
        let cap = text(chip, "msk-kbd", false);
        unsafe { gtk_label_set_xalign(cap, 0.5) };
        pack(holder, cap, false);
    }
    unsafe {
        gtk_container_add(button, holder);
        gtk_widget_show_all(holder);
    }
}

fn make_keys(view: &RowView, row: usize, chips: &[String]) -> *mut GtkWidget {
    let widget = track(unsafe { gtk_button_new() });
    add_class(widget, "msk-keys");
    fill_keys(widget, chips);
    center(widget);
    set_a11y_name(widget, &format!("{}: {}", view.label, chips.join(" + ")));
    let hint = cstr("Bấm để đổi phím");
    unsafe { gtk_widget_set_tooltip_text(widget, hint.as_ptr()) };
    connect_signal(widget, "clicked", on_keys as *const c_void, tag(row, 0));
    widget
}

fn make_button(view: &ButtonView, row: usize, part: usize, icons: &mut Vec<IconSlot>) -> *mut GtkWidget {
    let widget = match view.icon {
        Some(name) => {
            let widget = track(unsafe { gtk_button_new() });
            let image = icon_image(ICON_BUTTON);
            unsafe { gtk_container_add(widget, image) };
            icons.push(IconSlot { image, name, tint: Tint::Text });
            add_class(widget, "msk-ib");
            let hint = cstr(&view.label);
            unsafe { gtk_widget_set_tooltip_text(widget, hint.as_ptr()) };
            widget
        }
        None => {
            let label = cstr(&view.label);
            let widget = track(unsafe { gtk_button_new_with_label(label.as_ptr()) });
            add_class(widget, "msk-bt");
            widget
        }
    };
    center(widget);
    set_a11y_name(widget, &view.label);
    unsafe { gtk_widget_set_sensitive(widget, c_int::from(view.enabled)) };
    connect_signal(widget, "clicked", on_button as *const c_void, tag(row, part));
    widget
}

fn try_row(view: &RowView) -> (*mut GtkWidget, Bound) {
    let holder = hbox(0, "msk-try");
    let entry = track(unsafe { gtk_entry_new() });
    add_class(entry, "msk-trybox");
    let (placeholder, module, simple) = (cstr("Gõ thử tại đây"), cstr("im-module"), cstr("gtk-im-context-simple"));
    unsafe {
        gtk_entry_set_placeholder_text(entry, placeholder.as_ptr());
        g_object_set(entry, module.as_ptr(), simple.as_ptr(), ptr::null::<u8>());
        gtk_widget_set_hexpand(entry, 1);
    }
    set_a11y_name(entry, &view.label);
    connect_signal(entry, "key-press-event", on_try_key as *const c_void, 0);
    connect_signal(entry, "button-press-event", on_try_click as *const c_void, 0);
    connect_signal(entry, "focus-out-event", on_try_focus_out as *const c_void, 0);
    pack(holder, entry, true);
    let bound = Bound {
        id: view.id,
        label: ptr::null_mut(),
        sub: ptr::null_mut(),
        control: BoundControl::Try(entry),
        buttons: Vec::new(),
    };
    (holder, bound)
}

fn segmented_row(view: &RowView, row: usize, options: &[String], active: usize) -> (*mut GtkWidget, Bound) {
    let holder = hbox(0, "msk-seg");
    let mut radios: Vec<*mut GtkWidget> = Vec::new();
    for (index, option) in options.iter().enumerate() {
        let group = radios.first().copied().unwrap_or(ptr::null_mut());
        let radio = track(unsafe { gtk_radio_button_new_from_widget(group) });
        let label = text(option, "", false);
        unsafe {
            gtk_widget_set_halign(label, GTK_ALIGN_CENTER);
            gtk_container_add(radio, label);
            gtk_toggle_button_set_mode(radio, 0);
            gtk_toggle_button_set_active(radio, c_int::from(index == active));
        }
        add_class(radio, "msk-sg");
        set_a11y_name(radio, &format!("{}: {option}", view.label));
        pack(holder, radio, true);
        radios.push(radio);
    }
    for (index, radio) in radios.iter().enumerate() {
        connect_signal(*radio, "clicked", on_radio as *const c_void, tag(row, index));
    }
    let bound = Bound {
        id: view.id,
        label: ptr::null_mut(),
        sub: ptr::null_mut(),
        control: BoundControl::Radios(radios),
        buttons: Vec::new(),
    };
    (holder, bound)
}

fn plain_row(view: &RowView, row: usize, parts: &mut PageParts) -> (*mut GtkWidget, Bound) {
    let holder = hbox(12, "msk-row");
    if let Control::Chip(shortcut) = &view.control {
        let slot = hbox(0, "");
        let chip = text(shortcut, "msk-kbd", false);
        let hint = cstr(shortcut);
        unsafe {
            gtk_widget_set_size_request(slot, px(CHIP_SLOT), -1);
            gtk_widget_set_halign(chip, GTK_ALIGN_START);
            gtk_label_set_xalign(chip, 0.5);
            gtk_label_set_ellipsize(chip, PANGO_ELLIPSIZE_END);
            gtk_label_set_max_width_chars(chip, CHIP_CHARS);
            gtk_widget_set_tooltip_text(chip, hint.as_ptr());
        }
        set_a11y_name(chip, &chip_name(shortcut, &view.sub));
        if !view.sub.is_empty() {
            add_class(chip, "msk-dim");
        }
        center(chip);
        pack(slot, chip, false);
        pack(holder, slot, false);
    }
    let is_one_line = matches!(view.control, Control::Chip(_));
    let column = vbox(2, "");
    let class = if view.id == RowId::NoMatch { "msk-none" } else { "" };
    let label = text(&view.label, class, !is_one_line);
    if is_one_line {
        unsafe { gtk_label_set_ellipsize(label, PANGO_ELLIPSIZE_END) };
    }
    pack(column, label, false);
    let sub = if view.sub.is_empty() {
        ptr::null_mut()
    } else {
        let is_path = view.id == RowId::Sync;
        let sub = text(&view.sub, "msk-sub", !is_path);
        if is_path {
            unsafe { gtk_label_set_ellipsize(sub, PANGO_ELLIPSIZE_MIDDLE) };
        }
        pack(column, sub, false);
        sub
    };
    center(column);
    unsafe { gtk_widget_set_hexpand(column, 1) };
    pack(holder, column, true);

    let side = hbox(8, "");
    let control = match &view.control {
        Control::Switch(on) => BoundControl::Switch(make_switch(view, row, *on)),
        Control::Choice { options, active } => {
            BoundControl::Combo(make_combo(view, row, options, *active, &mut parts.chevrons))
        }
        Control::Keys(chips) => BoundControl::Keys(make_keys(view, row, chips)),
        _ => BoundControl::None,
    };
    if let BoundControl::Switch(widget) | BoundControl::Combo(widget) | BoundControl::Keys(widget) = &control {
        pack(side, *widget, false);
        unsafe { gtk_label_set_mnemonic_widget(label, *widget) };
    }
    if matches!(control, BoundControl::Keys(_)) && view.buttons.is_empty() {
        add_class(holder, "msk-keyrow");
    }
    let buttons: Vec<*mut GtkWidget> =
        view.buttons.iter().enumerate().map(|(part, button)| make_button(button, row, part, &mut parts.icons)).collect();
    for button in &buttons {
        pack(side, *button, false);
    }
    center(side);
    unsafe { gtk_box_pack_end(holder, side, 0, 0, 0) };
    (holder, Bound { id: view.id, label, sub, control, buttons })
}

pub fn build_page(groups: &[GroupView]) -> BuiltPage {
    let root = vbox(24, "msk-page");
    let mut bound = Vec::new();
    let mut parts = PageParts { icons: Vec::new(), chevrons: Vec::new() };
    for group in groups {
        let block = vbox(8, "");
        if !group.title.is_empty() {
            pack(block, text(&group.title, "msk-h", true), false);
        }
        let card = vbox(0, "msk-card");
        for (index, view) in group.rows.iter().enumerate() {
            let row = bound.len();
            let (widget, item) = match &view.control {
                Control::Try => try_row(view),
                Control::Segmented { options, active } => segmented_row(view, row, options, *active),
                _ => plain_row(view, row, &mut parts),
            };
            if index > 0 {
                add_class(widget, "msk-sep");
            }
            set_widget_name(widget, &view.id.name());
            pack(card, widget, false);
            bound.push(item);
        }
        pack(block, card, false);
        pack(root, block, false);
    }
    BuiltPage { root, bound, icons: parts.icons, chevrons: parts.chevrons }
}

fn set_text(label: *mut GtkWidget, value: &str) {
    if !label.is_null() {
        let value = cstr(value);
        unsafe { gtk_label_set_text(label, value.as_ptr()) };
    }
}

fn update_row(bound: &Bound, old: &RowView, new: &RowView) {
    if old.label != new.label {
        set_text(bound.label, &new.label);
    }
    if old.sub != new.sub {
        set_text(bound.sub, &new.sub);
    }
    match (&bound.control, &new.control) {
        (BoundControl::Switch(widget), Control::Switch(on)) => unsafe {
            gtk_switch_set_active(*widget, c_int::from(*on));
        },
        (BoundControl::Combo(widget), Control::Choice { active, .. }) => unsafe {
            gtk_combo_box_set_active(*widget, *active as c_int);
        },
        (BoundControl::Radios(radios), Control::Segmented { active, .. }) => {
            if let Some(radio) = radios.get(*active) {
                unsafe { gtk_toggle_button_set_active(*radio, 1) };
            }
        }
        (BoundControl::Keys(widget), Control::Keys(chips)) if old.control != new.control => {
            fill_keys(*widget, chips);
            set_a11y_name(*widget, &format!("{}: {}", new.label, chips.join(" + ")));
        }
        _ => {}
    }
    for ((widget, before), after) in bound.buttons.iter().zip(&old.buttons).zip(&new.buttons) {
        if before.label != after.label {
            set_a11y_name(*widget, &after.label);
            if after.icon.is_none() {
                let label = cstr(&after.label);
                unsafe { gtk_button_set_label(*widget, label.as_ptr()) };
            }
        }
        unsafe { gtk_widget_set_sensitive(*widget, c_int::from(after.enabled)) };
    }
}

pub fn update_page(bound: &[Bound], old: &[GroupView], new: &[GroupView]) {
    let old_rows = old.iter().flat_map(|group| &group.rows);
    let new_rows = new.iter().flat_map(|group| &group.rows);
    while_syncing(|| {
        for ((item, before), after) in bound.iter().zip(old_rows).zip(new_rows) {
            update_row(item, before, after);
        }
    });
}
