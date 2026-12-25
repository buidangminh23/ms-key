use std::cell::RefCell;
use std::ffi::c_void;
use std::os::raw::c_int;
use std::ptr;

use crate::gio_ffi::{cstr, g_idle_add};
use crate::gtk_ffi::{
    GTK_ALIGN_CENTER, GTK_POLICY_AUTOMATIC, GTK_POLICY_NEVER, GTK_WIN_POS_CENTER, GTK_WINDOW_TOPLEVEL, GdkRectangle, GtkWidget,
    connect_signal, gdk_display_get_default, gdk_display_get_monitor, gdk_display_get_primary_monitor,
    gdk_monitor_get_workarea, gtk_adjustment_set_value, gtk_box_pack_start, gtk_button_new, gtk_container_add,
    gtk_container_set_focus_vadjustment, gtk_entry_new, gtk_entry_set_placeholder_text, gtk_entry_set_text,
    gtk_header_bar_new, gtk_header_bar_pack_end, gtk_header_bar_pack_start, gtk_header_bar_set_custom_title,
    gtk_header_bar_set_show_close_button, gtk_label_set_text, gtk_label_set_xalign, gtk_offscreen_window_new,
    g_type_check_instance_is_a, gtk_switch_get_type, gtk_window_get_focus_visible,
    gtk_radio_button_new_from_widget, gtk_scrolled_window_get_vadjustment, gtk_scrolled_window_new,
    gtk_scrolled_window_set_policy, gtk_toggle_button_set_active, gtk_toggle_button_set_mode, gtk_widget_destroy,
    gtk_widget_grab_focus, gtk_widget_hide, gtk_widget_set_hexpand, gtk_widget_set_no_show_all, gtk_widget_set_valign,
    gtk_widget_set_size_request, gtk_widget_set_tooltip_text, gtk_widget_set_vexpand, gtk_widget_show_all,
    gtk_window_get_focus, gtk_window_new, gtk_window_set_default_size, gtk_window_set_position,
    gtk_window_set_title, gtk_window_set_titlebar,
};
use crate::gtk_helpers::{paint_chevron, read_entry};
use crate::gtk_theme::{apply_settings_theme, resolve_dark};
use crate::settings_actions::{
    on_close_click, on_mode, on_nav, on_search, on_theme, on_window_delete, on_window_key,
};
use crate::settings_model::{Page, switch_shortcut_text};
use crate::settings_page::{ICON_BUTTON, KEY_FOCUS_CLASS, build_page, update_page};
use crate::settings_pages::{GroupView, same_shape};
use crate::settings_state::{SettingsState, window_size};
use crate::settings_ui::{
    App, Chrome, IconSlot, Tint, add_class, hbox, icon_image, install_app, paint_icon, px, set_a11y_name,
    set_class, take_app, text, track, ui_scale, vbox, while_syncing,
};

const NAV_ICON: i32 = 18;
pub const TITLE_BAR: i32 = 40;
pub const CLOSE_LABEL: &str = "Đóng";

thread_local! {
    static RETIRED: RefCell<Vec<*mut GtkWidget>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "C" fn on_retire(_: *mut c_void) -> c_int {
    for widget in RETIRED.take() {
        unsafe { gtk_widget_destroy(widget) };
    }
    0
}

fn retire(widget: *mut GtkWidget) {
    unsafe { gtk_widget_hide(widget) };
    let is_first = RETIRED.with_borrow_mut(|list| {
        list.push(widget);
        list.len() == 1
    });
    if is_first {
        unsafe { g_idle_add(Some(on_retire), ptr::null_mut()) };
    }
}

fn pack(parent: *mut GtkWidget, child: *mut GtkWidget, expands: bool) {
    unsafe { gtk_box_pack_start(parent, child, c_int::from(expands), c_int::from(expands), 0) };
}

pub fn work_area() -> Option<(i32, i32)> {
    unsafe {
        let display = gdk_display_get_default();
        if display.is_null() {
            return None;
        }
        let mut monitor = gdk_display_get_primary_monitor(display);
        if monitor.is_null() {
            monitor = gdk_display_get_monitor(display, 0);
        }
        if monitor.is_null() {
            return None;
        }
        let mut area = GdkRectangle::default();
        gdk_monitor_get_workarea(monitor, &mut area);
        (area.width > 0 && area.height > 0).then_some((area.width, area.height))
    }
}

fn icon_button(size: i32) -> (*mut GtkWidget, *mut GtkWidget) {
    let button = track(unsafe { gtk_button_new() });
    let image = icon_image(size);
    unsafe { gtk_container_add(button, image) };
    add_class(button, "msk-ib");
    (button, image)
}

type BarParts = (*mut GtkWidget, [(*mut GtkWidget, *mut GtkWidget); 2]);

fn build_bar() -> BarParts {
    let bar = track(unsafe { gtk_header_bar_new() });
    let (theme_button, theme_icon) = icon_button(ICON_BUTTON);
    let (close_button, close_icon) = icon_button(ICON_BUTTON);
    let hint = cstr(CLOSE_LABEL);
    unsafe {
        gtk_header_bar_set_show_close_button(bar, 0);
        gtk_header_bar_set_custom_title(bar, text("", "", false));
        gtk_header_bar_pack_start(bar, text("MS Key", "msk-title", false));
        gtk_header_bar_pack_end(bar, close_button);
        gtk_header_bar_pack_end(bar, theme_button);
        gtk_widget_set_tooltip_text(close_button, hint.as_ptr());
    }
    set_a11y_name(close_button, CLOSE_LABEL);
    connect_signal(theme_button, "clicked", on_theme as *const c_void, 0);
    connect_signal(close_button, "clicked", on_close_click as *const c_void, 0);
    (bar, [(theme_button, theme_icon), (close_button, close_icon)])
}

unsafe extern "C" fn on_focus_visible(win: *mut GtkWidget, _: *mut c_void, _: *mut c_void) {
    unsafe {
        let focus = gtk_window_get_focus(win);
        if !focus.is_null() && g_type_check_instance_is_a(focus, gtk_switch_get_type()) != 0 {
            set_class(focus, KEY_FOCUS_CLASS, gtk_window_get_focus_visible(win) != 0);
        }
    }
}

fn build_mode_button() -> (*mut GtkWidget, *mut GtkWidget, *mut GtkWidget, *mut GtkWidget) {
    let button = track(unsafe { gtk_button_new() });
    add_class(button, "msk-mode");
    let row = hbox(12, "");
    let cap = text("V", "msk-cap", false);
    unsafe {
        gtk_label_set_xalign(cap, 0.5);
        gtk_widget_set_size_request(cap, px(44), px(44));
        gtk_widget_set_valign(cap, GTK_ALIGN_CENTER);
    }
    let column = vbox(2, "");
    let name = text("", "msk-strong", false);
    let keys = text("", "msk-sub", false);
    pack(column, name, false);
    pack(column, keys, false);
    unsafe { gtk_widget_set_valign(column, GTK_ALIGN_CENTER) };
    pack(row, cap, false);
    pack(row, column, true);
    unsafe { gtk_container_add(button, row) };
    connect_signal(button, "clicked", on_mode as *const c_void, 0);
    (button, cap, name, keys)
}

fn build_nav_item(group: *mut GtkWidget, page: Page, index: usize) -> (*mut GtkWidget, *mut GtkWidget) {
    let radio = track(unsafe { gtk_radio_button_new_from_widget(group) });
    let row = hbox(12, "");
    let image = icon_image(NAV_ICON);
    pack(row, image, false);
    pack(row, text(page.label(), "", false), true);
    unsafe {
        gtk_container_add(radio, row);
        gtk_toggle_button_set_mode(radio, 0);
    }
    add_class(radio, "msk-nv");
    set_a11y_name(radio, page.label());
    connect_signal(radio, "clicked", on_nav as *const c_void, index);
    (radio, image)
}

fn build_chrome(offscreen: Option<(i32, i32)>) -> Chrome {
    let win = match offscreen {
        Some(_) => track(unsafe { gtk_offscreen_window_new() }),
        None => track(unsafe { gtk_window_new(GTK_WINDOW_TOPLEVEL) }),
    };
    add_class(win, "msk-win");
    let (bar, [(theme_button, theme_icon), (close_button, close_icon)]) = build_bar();
    let body = hbox(0, "");
    let nav = vbox(4, "msk-nav");
    unsafe { gtk_widget_set_size_request(nav, px(184), -1) };
    let (mode_button, cap, mode_name, mode_keys) = build_mode_button();
    pack(nav, mode_button, false);
    let search = track(unsafe { gtk_entry_new() });
    add_class(search, "msk-find");
    let placeholder = cstr("Tìm cài đặt");
    unsafe { gtk_entry_set_placeholder_text(search, placeholder.as_ptr()) };
    set_a11y_name(search, "Tìm cài đặt");
    connect_signal(search, "changed", on_search as *const c_void, 0);
    pack(nav, search, false);
    let mut nav_items = [(ptr::null_mut(), ptr::null_mut()); 6];
    for (index, page) in Page::ALL.into_iter().enumerate() {
        nav_items[index] = build_nav_item(nav_items[0].0, page, index);
        pack(nav, nav_items[index].0, false);
    }
    let no_page = track(unsafe { gtk_radio_button_new_from_widget(nav_items[0].0) });
    unsafe { gtk_widget_set_no_show_all(no_page, 1) };
    pack(nav, no_page, false);
    pack(body, nav, false);

    let scroller = track(unsafe { gtk_scrolled_window_new(ptr::null_mut(), ptr::null_mut()) });
    let holder = vbox(0, "");
    unsafe {
        gtk_scrolled_window_set_policy(scroller, GTK_POLICY_NEVER, GTK_POLICY_AUTOMATIC);
        gtk_widget_set_hexpand(scroller, 1);
        gtk_widget_set_vexpand(scroller, 1);
        gtk_container_add(scroller, holder);
        gtk_container_set_focus_vadjustment(holder, gtk_scrolled_window_get_vadjustment(scroller));
    }
    pack(body, scroller, true);

    let title = cstr("MS Key");
    match offscreen {
        Some((width, height)) => {
            let root = vbox(0, "");
            pack(root, bar, false);
            pack(root, body, true);
            unsafe {
                gtk_widget_set_size_request(root, width, height);
                gtk_container_add(win, root);
            }
        }
        None => {
            let ((width, height), (min_width, min_height)) = window_size(ui_scale(), work_area());
            unsafe {
                gtk_window_set_title(win, title.as_ptr());
                gtk_window_set_titlebar(win, bar);
                gtk_container_add(win, body);
                gtk_window_set_default_size(win, width, height - px(TITLE_BAR));
                gtk_widget_set_size_request(body, min_width, min_height - px(TITLE_BAR));
                gtk_window_set_position(win, GTK_WIN_POS_CENTER);
            }
        }
    }
    connect_signal(win, "key-press-event", on_window_key as *const c_void, 0);
    connect_signal(win, "delete-event", on_window_delete as *const c_void, 0);
    connect_signal(win, "notify::focus-visible", on_focus_visible as *const c_void, 0);
    Chrome {
        win,
        bar,
        theme_button,
        theme_icon,
        close_button,
        close_icon,
        mode_button,
        cap,
        mode_name,
        mode_keys,
        search,
        nav,
        nav_items,
        no_page,
        scroller,
        holder,
        fixed_size: offscreen,
    }
}

fn set_label(label: *mut GtkWidget, value: &str) {
    let value = cstr(value);
    unsafe { gtk_label_set_text(label, value.as_ptr()) };
}

fn sync_chrome(app: &mut App) {
    let cfg = &app.state.cfg;
    let chrome = &app.chrome;
    let vietnamese = cfg.vietnamese_enabled;
    set_class(chrome.win, "msk-en", !vietnamese);
    set_label(chrome.cap, if vietnamese { "V" } else { "E" });
    let name = if vietnamese { "Tiếng Việt" } else { "Tiếng Anh" };
    let keys = switch_shortcut_text(cfg);
    set_label(chrome.mode_name, name);
    set_label(chrome.mode_keys, &keys);
    set_a11y_name(chrome.mode_button, &format!("Đang gõ {name}, bấm để chuyển, phím tắt {keys}"));
    let theme_hint = if app.dark { "Chuyển sang giao diện sáng" } else { "Chuyển sang giao diện tối" };
    set_a11y_name(chrome.theme_button, theme_hint);
    let hint = cstr(theme_hint);
    unsafe { gtk_widget_set_tooltip_text(chrome.theme_button, hint.as_ptr()) };
    let selected = Page::ALL
        .iter()
        .position(|page| Some(*page) == app.state.selected_page())
        .map_or(chrome.no_page, |index| chrome.nav_items[index].0);
    while_syncing(|| unsafe {
        gtk_toggle_button_set_active(selected, 1);
        if read_entry(chrome.search) != app.state.query {
            let query = cstr(&app.state.query);
            gtk_entry_set_text(chrome.search, query.as_ptr());
        }
    });
}

fn paint_icons(app: &App) {
    let vietnamese = app.state.cfg.vietnamese_enabled;
    for (index, page) in Page::ALL.into_iter().enumerate() {
        let tint = if Some(page) == app.state.selected_page() { Tint::Selected } else { Tint::Sub };
        let slot = IconSlot { image: app.chrome.nav_items[index].1, name: page.icon(), tint };
        paint_icon(&slot, NAV_ICON, app.dark, vietnamese);
    }
    let theme = IconSlot {
        image: app.chrome.theme_icon,
        name: if app.dark { "sun" } else { "moon" },
        tint: Tint::Text,
    };
    paint_icon(&theme, ICON_BUTTON, app.dark, vietnamese);
    let close = IconSlot { image: app.chrome.close_icon, name: "close", tint: Tint::Text };
    paint_icon(&close, ICON_BUTTON, app.dark, vietnamese);
    for image in &app.page_chevrons {
        paint_chevron(*image);
    }
    for slot in &app.page_icons {
        paint_icon(slot, ICON_BUTTON, app.dark, vietnamese);
    }
}

fn focused_slot(app: &App) -> Option<(usize, usize)> {
    let focus = unsafe { gtk_window_get_focus(app.chrome.win) };
    if focus.is_null() {
        return None;
    }
    app.bound.iter().enumerate().find_map(|(row, item)| {
        item.focusables().iter().position(|widget| *widget == focus).map(|part| (row, part))
    })
}

fn rebuild_page(app: &mut App, view: &[GroupView], is_new_page: bool) {
    let focus = if is_new_page { None } else { focused_slot(app).map(|(row, part)| (app.bound[row].id, row, part)) };
    let built = while_syncing(|| build_page(view));
    if !app.page.is_null() {
        retire(app.page);
    }
    pack(app.chrome.holder, built.root, true);
    unsafe { gtk_widget_show_all(built.root) };
    app.page = built.root;
    app.bound = built.bound;
    app.page_icons = built.icons;
    app.page_chevrons = built.chevrons;
    if is_new_page {
        unsafe { gtk_adjustment_set_value(gtk_scrolled_window_get_vadjustment(app.chrome.scroller), 0.0) };
    }
    if let Some((id, row, part)) = focus {
        let same = app.bound.iter().position(|item| item.id == id);
        let target = same.or_else(|| (!app.bound.is_empty()).then(|| row.min(app.bound.len() - 1)));
        let widgets = target.map(|row| app.bound[row].focusables()).unwrap_or_default();
        if let Some(widget) = widgets.get(part).or(widgets.last()) {
            unsafe { gtk_widget_grab_focus(*widget) };
        }
    }
}

pub fn refresh(app: &mut App) {
    let view = app.state.view();
    sync_chrome(app);
    let key = (app.state.page, app.state.is_searching());
    if !app.page.is_null() && app.shown_page == Some(key) && same_shape(&app.shown, &view) {
        update_page(&app.bound, &app.shown, &view);
    } else {
        rebuild_page(app, &view, app.shown_page != Some(key));
    }
    app.shown = view;
    app.shown_page = Some(key);
    let has_save_error = app.state.save_error.is_some();
    if has_save_error && !app.shows_save_error {
        unsafe { gtk_adjustment_set_value(gtk_scrolled_window_get_vadjustment(app.chrome.scroller), 0.0) };
    }
    app.shows_save_error = has_save_error;
    paint_icons(app);
}

pub fn apply_theme(app: &mut App) {
    app.dark = resolve_dark(app.state.cfg.theme);
    apply_settings_theme(app.dark, ui_scale());
}

pub fn open_window(state: SettingsState, offscreen: Option<(i32, i32)>, is_live: bool) -> *mut GtkWidget {
    close_window();
    let dark = resolve_dark(state.cfg.theme);
    apply_settings_theme(dark, ui_scale());
    let chrome = while_syncing(|| build_chrome(offscreen));
    let mut app = App {
        state,
        chrome,
        page: ptr::null_mut(),
        bound: Vec::new(),
        shown: Vec::new(),
        shown_page: None,
        page_icons: Vec::new(),
        page_chevrons: Vec::new(),
        shows_save_error: false,
        dark,
        is_live,
        try_engine: None,
    };
    refresh(&mut app);
    let win = app.chrome.win;
    unsafe { gtk_widget_show_all(win) };
    install_app(app);
    win
}

pub fn forget_window() {
    RETIRED.take();
    drop(take_app());
}

pub fn close_window() {
    RETIRED.take();
    if let Some(app) = take_app() {
        unsafe { gtk_widget_destroy(app.chrome.win) };
    }
}
