use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicIsize, Ordering};

use mskey_core::Engine;

use crate::gio_ffi::{cstr, from_cstr};
use crate::gtk_ffi::{
    GTK_ALIGN_CENTER, GTK_ICON_SIZE_BUTTON, GTK_ORIENTATION_HORIZONTAL, GTK_ORIENTATION_VERTICAL, GdkRGBA, GtkWidget,
    gtk_style_context_get_color, gtk_style_context_get_state,
    PANGO_WRAP_WORD_CHAR, atk_object_get_name, atk_object_set_name, cairo_surface_destroy, g_object_unref,
    g_object_weak_ref, gdk_cairo_surface_create_from_pixbuf, gdk_pixbuf_loader_close,
    gdk_pixbuf_loader_get_pixbuf, gdk_pixbuf_loader_new, gdk_pixbuf_loader_set_size, gdk_pixbuf_loader_write,
    gtk_box_new, gtk_image_new, gtk_image_set_from_icon_name, gtk_image_set_from_surface, gtk_label_new,
    gtk_label_set_line_wrap, gtk_label_set_line_wrap_mode, gtk_label_set_xalign, gtk_style_context_add_class,
    gtk_style_context_remove_class, gtk_widget_get_accessible, gtk_widget_get_scale_factor,
    gtk_widget_get_style_context, gtk_widget_set_name, gtk_widget_set_size_request, gtk_widget_set_valign,
};
use crate::gtk_theme::is_high_contrast;
use crate::settings_css::{Palette, hex_colour};
use crate::settings_icons::{fallback_icon_name, icon_svg};
use crate::settings_model::Page;
use crate::settings_pages::{GroupView, RowId};
use crate::settings_state::SettingsState;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tint {
    Text,
    Sub,
    Selected,
}

#[derive(Clone, Copy)]
pub struct IconSlot {
    pub image: *mut GtkWidget,
    pub name: &'static str,
    pub tint: Tint,
}

#[derive(Clone)]
pub enum BoundControl {
    None,
    Switch(*mut GtkWidget),
    Combo(*mut GtkWidget),
    Radios(Vec<*mut GtkWidget>),
    Keys(*mut GtkWidget),
    Try(*mut GtkWidget),
}

#[derive(Clone)]
pub struct Bound {
    pub id: RowId,
    pub label: *mut GtkWidget,
    pub sub: *mut GtkWidget,
    pub control: BoundControl,
    pub buttons: Vec<*mut GtkWidget>,
}

impl Bound {
    pub fn focusables(&self) -> Vec<*mut GtkWidget> {
        let mut widgets = match &self.control {
            BoundControl::Switch(widget)
            | BoundControl::Combo(widget)
            | BoundControl::Keys(widget)
            | BoundControl::Try(widget) => vec![*widget],
            BoundControl::Radios(radios) => radios.clone(),
            BoundControl::None => Vec::new(),
        };
        widgets.extend(&self.buttons);
        widgets
    }
}

#[derive(Clone, Copy)]
pub struct Chrome {
    pub win: *mut GtkWidget,
    pub bar: *mut GtkWidget,
    pub theme_button: *mut GtkWidget,
    pub theme_icon: *mut GtkWidget,
    pub close_button: *mut GtkWidget,
    pub close_icon: *mut GtkWidget,
    pub mode_button: *mut GtkWidget,
    pub cap: *mut GtkWidget,
    pub mode_name: *mut GtkWidget,
    pub mode_keys: *mut GtkWidget,
    pub search: *mut GtkWidget,
    pub nav: *mut GtkWidget,
    pub nav_items: [(*mut GtkWidget, *mut GtkWidget); 6],
    pub no_page: *mut GtkWidget,
    pub scroller: *mut GtkWidget,
    pub holder: *mut GtkWidget,
    pub fixed_size: Option<(i32, i32)>,
}

pub struct App {
    pub state: SettingsState,
    pub chrome: Chrome,
    pub page: *mut GtkWidget,
    pub bound: Vec<Bound>,
    pub shown: Vec<GroupView>,
    pub shown_page: Option<(Page, bool)>,
    pub page_icons: Vec<IconSlot>,
    pub page_chevrons: Vec<*mut GtkWidget>,
    pub shows_save_error: bool,
    pub dark: bool,
    pub is_live: bool,
    pub try_engine: Option<Engine>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static SYNCING: Cell<bool> = const { Cell::new(false) };
    static SCALE: Cell<f64> = const { Cell::new(1.0) };
}

static LIVE_WIDGETS: AtomicIsize = AtomicIsize::new(0);

pub fn install_app(app: App) {
    APP.with(|cell| *cell.borrow_mut() = Some(app));
}

pub fn take_app() -> Option<App> {
    APP.with(|cell| cell.try_borrow_mut().ok().and_then(|mut slot| slot.take()))
}

pub fn with_app<R>(read: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(read))
}

pub fn is_syncing() -> bool {
    SYNCING.get()
}

pub fn while_syncing<R>(work: impl FnOnce() -> R) -> R {
    let before = SYNCING.replace(true);
    let out = work();
    SYNCING.set(before);
    out
}

pub fn ui_scale() -> f64 {
    SCALE.get()
}

pub fn set_ui_scale(scale: f64) {
    SCALE.set(scale.clamp(1.0, 3.0));
}

pub fn px(value: i32) -> i32 {
    (f64::from(value) * SCALE.get()).round() as i32
}

pub fn live_widgets() -> isize {
    LIVE_WIDGETS.load(Ordering::SeqCst)
}

unsafe extern "C" fn on_widget_gone(_: *mut c_void, _: *mut c_void) {
    LIVE_WIDGETS.fetch_sub(1, Ordering::SeqCst);
}

pub fn track(widget: *mut GtkWidget) -> *mut GtkWidget {
    LIVE_WIDGETS.fetch_add(1, Ordering::SeqCst);
    unsafe { g_object_weak_ref(widget, Some(on_widget_gone), ptr::null_mut()) };
    widget
}

pub fn add_class(widget: *mut GtkWidget, class: &str) {
    let name = cstr(class);
    unsafe { gtk_style_context_add_class(gtk_widget_get_style_context(widget), name.as_ptr()) };
}

pub fn set_class(widget: *mut GtkWidget, class: &str, on: bool) {
    let name = cstr(class);
    unsafe {
        let context = gtk_widget_get_style_context(widget);
        if on {
            gtk_style_context_add_class(context, name.as_ptr());
        } else {
            gtk_style_context_remove_class(context, name.as_ptr());
        }
    }
}

pub fn set_widget_name(widget: *mut GtkWidget, name: &str) {
    let name = cstr(name);
    unsafe { gtk_widget_set_name(widget, name.as_ptr()) };
}

pub fn set_a11y_name(widget: *mut GtkWidget, name: &str) {
    let name = cstr(name);
    unsafe {
        let accessible = gtk_widget_get_accessible(widget);
        if !accessible.is_null() {
            atk_object_set_name(accessible, name.as_ptr());
        }
    }
}

pub fn a11y_name(widget: *mut GtkWidget) -> String {
    unsafe {
        let accessible = gtk_widget_get_accessible(widget);
        if accessible.is_null() { String::new() } else { from_cstr(atk_object_get_name(accessible)) }
    }
}

pub fn hbox(spacing: i32, class: &str) -> *mut GtkWidget {
    let widget = track(unsafe { gtk_box_new(GTK_ORIENTATION_HORIZONTAL, px(spacing)) });
    if !class.is_empty() {
        add_class(widget, class);
    }
    widget
}

pub fn vbox(spacing: i32, class: &str) -> *mut GtkWidget {
    let widget = track(unsafe { gtk_box_new(GTK_ORIENTATION_VERTICAL, px(spacing)) });
    if !class.is_empty() {
        add_class(widget, class);
    }
    widget
}

pub fn text(value: &str, class: &str, wraps: bool) -> *mut GtkWidget {
    let content = cstr(value);
    let widget = track(unsafe { gtk_label_new(content.as_ptr()) });
    unsafe {
        gtk_label_set_xalign(widget, 0.0);
        if wraps {
            gtk_label_set_line_wrap(widget, 1);
            gtk_label_set_line_wrap_mode(widget, PANGO_WRAP_WORD_CHAR);
        }
    }
    if !class.is_empty() {
        add_class(widget, class);
    }
    widget
}

fn icon_surface(name: &str, colour: &str, size: i32, device_scale: i32) -> Option<*mut c_void> {
    let svg = icon_svg(name, colour)?;
    unsafe {
        let loader = gdk_pixbuf_loader_new();
        if loader.is_null() {
            return None;
        }
        let side = size * device_scale.max(1);
        gdk_pixbuf_loader_set_size(loader, side, side);
        let written = gdk_pixbuf_loader_write(loader, svg.as_ptr(), svg.len(), ptr::null_mut()) != 0;
        let closed = gdk_pixbuf_loader_close(loader, ptr::null_mut()) != 0;
        let pixbuf = if written && closed { gdk_pixbuf_loader_get_pixbuf(loader) } else { ptr::null_mut() };
        let surface = if pixbuf.is_null() {
            ptr::null_mut()
        } else {
            gdk_cairo_surface_create_from_pixbuf(pixbuf, device_scale.max(1), ptr::null_mut())
        };
        g_object_unref(loader);
        (!surface.is_null()).then_some(surface)
    }
}

pub fn icon_image(size: i32) -> *mut GtkWidget {
    let image = track(unsafe { gtk_image_new() });
    unsafe {
        gtk_widget_set_size_request(image, px(size), px(size));
        gtk_widget_set_valign(image, GTK_ALIGN_CENTER);
    }
    image
}

type IconKey = (&'static str, String, i32, i32);

thread_local! {
    static ICON_CACHE: RefCell<Vec<(IconKey, *mut c_void)>> = const { RefCell::new(Vec::new()) };
}

const ICON_CACHE_LIMIT: usize = 96;

fn cached_surface(name: &'static str, colour: &str, size: i32, device_scale: i32) -> Option<*mut c_void> {
    let key: IconKey = (name, colour.to_string(), size, device_scale);
    ICON_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((_, surface)) = cache.iter().find(|(known, _)| *known == key) {
            return Some(*surface);
        }
        let surface = icon_surface(name, colour, size, device_scale)?;
        if cache.len() >= ICON_CACHE_LIMIT {
            for (_, old) in cache.drain(..) {
                unsafe { cairo_surface_destroy(old) };
            }
        }
        cache.push((key, surface));
        Some(surface)
    })
}

fn theme_text_colour(widget: *mut GtkWidget) -> String {
    let mut colour = GdkRGBA::default();
    unsafe {
        let context = gtk_widget_get_style_context(widget);
        gtk_style_context_get_color(context, gtk_style_context_get_state(context), &mut colour);
    }
    hex_colour(colour.red, colour.green, colour.blue)
}

pub fn paint_icon(slot: &IconSlot, size: i32, dark: bool, vietnamese: bool) {
    let palette = Palette::of(dark);
    let own;
    let colour = if is_high_contrast() {
        own = theme_text_colour(slot.image);
        own.as_str()
    } else {
        match slot.tint {
            Tint::Text => palette.text,
            Tint::Sub => palette.sub,
            Tint::Selected => palette.selected_icon(vietnamese),
        }
    };
    unsafe {
        let device_scale = gtk_widget_get_scale_factor(slot.image);
        match cached_surface(slot.name, colour, px(size), device_scale) {
            Some(surface) => gtk_image_set_from_surface(slot.image, surface),
            None => {
                let fallback = cstr(fallback_icon_name(slot.name));
                gtk_image_set_from_icon_name(slot.image, fallback.as_ptr(), GTK_ICON_SIZE_BUTTON);
            }
        }
    }
}
