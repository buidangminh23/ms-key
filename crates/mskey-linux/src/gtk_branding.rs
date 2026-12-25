use std::ptr;

use crate::gtk_ffi::{
    g_object_unref, gdk_pixbuf_loader_close, gdk_pixbuf_loader_get_pixbuf, gdk_pixbuf_loader_new,
    gdk_pixbuf_loader_write, gtk_window_set_default_icon,
};

pub fn initialize_brand_icon() {
    unsafe {
        let loader = gdk_pixbuf_loader_new();
        if loader.is_null() {
            return;
        }
        let data = include_bytes!("../../../assets/branding/mskey-64.png");
        if gdk_pixbuf_loader_write(loader, data.as_ptr(), data.len(), ptr::null_mut()) != 0
            && gdk_pixbuf_loader_close(loader, ptr::null_mut()) != 0
        {
            let icon = gdk_pixbuf_loader_get_pixbuf(loader);
            if !icon.is_null() {
                gtk_window_set_default_icon(icon);
            }
        }
        g_object_unref(loader);
    }
}
