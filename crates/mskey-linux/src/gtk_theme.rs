use std::cell::Cell;
use std::os::raw::{c_char, c_int};
use std::ptr;

use mskey_core::ThemeMode;

use crate::config_store::detect_system_dark_mode;
use crate::gio_ffi::{cstr, from_cstr, g_free};
use crate::gtk_ffi::{
    GTK_STYLE_PROVIDER_PRIORITY_APPLICATION, GtkCssProvider, GtkWidget, g_object_get, g_object_set,
    g_object_unref, gdk_screen_get_default, gtk_css_provider_load_from_data, gtk_css_provider_new,
    gtk_settings_get_default, gtk_style_context_add_class, gtk_style_context_add_provider_for_screen,
    gtk_style_context_remove_provider_for_screen, gtk_widget_get_style_context,
};
use crate::settings_css::{build_css, is_high_contrast_theme};
use crate::system_theme::SystemTheme;

const BUILT_IN_THEME: &str = "Adwaita";

thread_local! {
    static ACTIVE_PROVIDER: Cell<*mut GtkCssProvider> = const { Cell::new(ptr::null_mut()) };
    static HIGH_CONTRAST: Cell<Option<bool>> = const { Cell::new(None) };
    static DARK: Cell<bool> = const { Cell::new(false) };
}

pub fn current_dark() -> bool {
    DARK.get()
}

pub fn is_high_contrast() -> bool {
    HIGH_CONTRAST.get().unwrap_or(false)
}

pub fn use_system_theme(name: &str) {
    let settings = unsafe { gtk_settings_get_default() };
    if settings.is_null() {
        return;
    }
    let (key, value) = (cstr("gtk-theme-name"), cstr(name));
    let prefer_dark = cstr("gtk-application-prefer-dark-theme");
    unsafe {
        g_object_set(settings, prefer_dark.as_ptr(), 0 as c_int, ptr::null::<u8>());
        g_object_set(settings, key.as_ptr(), value.as_ptr(), ptr::null::<u8>());
    }
    HIGH_CONTRAST.set(None);
}

pub fn resolve_dark(mode: ThemeMode) -> bool {
    match mode {
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
        ThemeMode::System => {
            let dark = detect_system_dark_mode();
            SystemTheme::shared().set(dark);
            dark
        }
    }
}

pub fn system_scale() -> f64 {
    let settings = unsafe { gtk_settings_get_default() };
    if settings.is_null() {
        return 1.0;
    }
    let mut dpi: c_int = -1;
    let name = cstr("gtk-xft-dpi");
    unsafe { g_object_get(settings, name.as_ptr(), &mut dpi as *mut c_int, ptr::null::<u8>()) };
    if dpi <= 0 { 1.0 } else { (f64::from(dpi) / (96.0 * 1024.0)).clamp(1.0, 3.0) }
}

fn uses_high_contrast(settings: *mut std::ffi::c_void) -> bool {
    if let Some(known) = HIGH_CONTRAST.get() {
        return known;
    }
    let mut raw: *mut c_char = ptr::null_mut();
    let name = cstr("gtk-theme-name");
    unsafe { g_object_get(settings, name.as_ptr(), &mut raw as *mut *mut c_char, ptr::null::<u8>()) };
    let theme = if raw.is_null() { String::new() } else { unsafe { from_cstr(raw) } };
    if !raw.is_null() {
        unsafe { g_free(raw.cast()) };
    }
    let found = is_high_contrast_theme(&theme);
    HIGH_CONTRAST.set(Some(found));
    found
}

pub fn apply_settings_theme(dark: bool, scale: f64) {
    let screen = unsafe { gdk_screen_get_default() };
    let settings = unsafe { gtk_settings_get_default() };
    if screen.is_null() || settings.is_null() {
        return;
    }
    let high_contrast = uses_high_contrast(settings);
    DARK.set(dark);
    let css = cstr(&build_css(dark, scale, !high_contrast));
    unsafe {
        let provider = gtk_css_provider_new();
        if gtk_css_provider_load_from_data(provider, css.as_ptr(), -1, ptr::null_mut()) == 0 {
            g_object_unref(provider);
            return;
        }
        if !high_contrast {
            let (theme, built_in) = (cstr("gtk-theme-name"), cstr(BUILT_IN_THEME));
            g_object_set(settings, theme.as_ptr(), built_in.as_ptr(), ptr::null::<u8>());
            let prefer_dark = cstr("gtk-application-prefer-dark-theme");
            g_object_set(settings, prefer_dark.as_ptr(), c_int::from(dark), ptr::null::<u8>());
        }
        let old = ACTIVE_PROVIDER.replace(provider);
        if !old.is_null() {
            gtk_style_context_remove_provider_for_screen(screen, old);
            g_object_unref(old);
        }
        gtk_style_context_add_provider_for_screen(screen, provider, GTK_STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
}

pub fn apply_gtk_theme(mode: ThemeMode) {
    apply_settings_theme(resolve_dark(mode), system_scale());
}

pub fn add_css_class(w: *mut GtkWidget, class_name: &str) {
    let cls = cstr(class_name);
    unsafe {
        let ctx = gtk_widget_get_style_context(w);
        gtk_style_context_add_class(ctx, cls.as_ptr());
    }
}
