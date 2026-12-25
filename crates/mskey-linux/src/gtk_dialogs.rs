use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::os::raw::c_int;
use std::path::Path;
use std::ptr;

use mskey_core::{
    CaseTransform, Config, ConvertEncoding, HotkeyCombo, convert_with_encoding,
    detect_convert_encoding,
};

use crate::gio_ffi::{from_cstr, g_free};
use crate::gtk_ffi::{
    GTK_FILE_CHOOSER_ACTION_OPEN, GTK_FILE_CHOOSER_ACTION_SAVE, GdkEventKey, GtkWidget, GtkWindow,
    connect_signal, gtk_container_add, gtk_file_chooser_get_filename, gtk_file_chooser_set_current_name,
    gtk_file_chooser_widget_new, gtk_label_set_line_wrap, gtk_label_set_max_width_chars,
    gtk_label_set_width_chars, gtk_text_view_new, gtk_widget_destroy, gtk_widget_grab_focus,
    gtk_widget_set_hexpand, gtk_widget_set_vexpand,
};
use crate::gtk_helpers::{
    add_group_row, create_modal_gtk, get_combo, is_hosting_dialogs, make_action_bar, make_button, make_combo,
    make_group, make_hbox, make_key_chips, make_label, make_scroller, make_vbox, pack, read_clipboard_gtk,
    read_textview, run_modal_gtk, set_label_text, show_confirm_modal, show_info_modal, write_clipboard_gtk,
    write_textview,
};
use crate::gtk_theme::add_css_class;
use crate::settings_pages::key_chips;
use crate::settings_ui::set_a11y_name;
use crate::keyval::{
    IBUS_CONTROL_MASK, IBUS_MOD1_MASK, IBUS_MOD4_MASK, IBUS_SHIFT_MASK, KEY_ESCAPE,
    format_hotkey_linux, gdk_keyval_to_vk, is_modifier_keyval,
};
use crate::linux_extra::{import_evkey_over, read_clipboard_text, read_text_file};

struct ConvWidgets {
    dlg: *mut GtkWidget,
    from_cb: *mut GtkWidget,
    to_cb: *mut GtkWidget,
    case_cb: *mut GtkWidget,
    tv: *mut GtkWidget,
}

struct TreeChooser {
    dlg: *mut GtkWidget,
    chooser: *mut GtkWidget,
    confirm_overwrite: bool,
    path: Option<String>,
}

thread_local! {
    static CONV_DLG: RefCell<Option<ConvWidgets>> = const { RefCell::new(None) };
    static TREE_DLG: RefCell<Option<TreeChooser>> = const { RefCell::new(None) };
    static CAP_WIN: Cell<*mut GtkWidget> = const { Cell::new(ptr::null_mut()) };
    static CAP_HINT: Cell<*mut GtkWidget> = const { Cell::new(ptr::null_mut()) };
    static CONV_FILLED: Cell<bool> = const { Cell::new(false) };
    static CAP_OUT: Cell<Option<HotkeyCombo>> = const { Cell::new(None) };
}

fn fill_from_clipboard(tv: *mut GtkWidget) {
    if is_hosting_dialogs() {
        CONV_FILLED.set(true);
        return;
    }
    let text = Some(read_clipboard_gtk()).filter(|text| !text.is_empty()).or_else(read_clipboard_text);
    CONV_FILLED.set(text.is_some());
    write_textview(tv, &text.unwrap_or_default());
}

unsafe extern "C" fn on_conv_focus(_: *mut GtkWidget, _: *mut c_void, _: *mut c_void) -> c_int {
    if CONV_FILLED.replace(true) {
        return 0;
    }
    if let Some(tv) = CONV_DLG.with(|c| c.borrow().as_ref().map(|w| w.tv))
        && read_textview(tv).is_empty()
    {
        let text = read_clipboard_gtk();
        if !text.is_empty() && CONV_DLG.with(|c| c.borrow().as_ref().is_some_and(|w| w.tv == tv)) {
            write_textview(tv, &text);
        }
    }
    0
}

pub const SOURCE_ENCODINGS: [&str; 6] = ["Tự động", "Unicode", "TCVN3 (ABC)", "VNI Windows", "Unicode tổ hợp", "VIQR"];
pub const TARGET_ENCODINGS: [&str; 5] = ["Unicode", "TCVN3 (ABC)", "VNI Windows", "Unicode tổ hợp", "VIQR"];
pub const CASE_CHOICES: [&str; 8] = [
    "Giữ nguyên chữ",
    "CHỮ HOA",
    "chữ thường",
    "Hoa đầu câu",
    "Hoa Mỗi Từ",
    "Bỏ dấu tiếng Việt",
    "Chuẩn hoá dấu mới",
    "Chuẩn hoá dấu cũ",
];

pub fn set_converter_text(text: &str) {
    if let Some(tv) = CONV_DLG.with(|c| c.borrow().as_ref().map(|w| w.tv)) {
        write_textview(tv, text);
    }
}

pub fn show_converter_dialog(parent: *mut GtkWindow) {
    let dlg = create_modal_gtk(parent, "Chuyển mã văn bản", 520, 480);
    let root = make_vbox(24);
    let (encoding_block, encoding_card) = make_group("Thiết lập chuyển mã");
    let from_cb = make_combo(&SOURCE_ENCODINGS);
    let to_cb = make_combo(&TARGET_ENCODINGS);
    let case_cb = make_combo(&CASE_CHOICES);
    for (title, combo) in [("Bảng mã nguồn", from_cb), ("Bảng mã đích", to_cb), ("Định dạng chữ", case_cb)] {
        add_group_row(encoding_card, title, combo);
    }
    pack(root, encoding_block, false, false, 0);

    let text_block = make_vbox(8);
    let text_heading = make_label("Văn bản", false);
    add_css_class(text_heading, "msk-h");
    let tv = unsafe { gtk_text_view_new() };
    set_a11y_name(tv, "Văn bản cần chuyển mã");
    fill_from_clipboard(tv);
    pack(text_block, text_heading, false, false, 0);
    pack(text_block, make_scroller(tv), true, true, 0);
    pack(root, text_block, true, true, 0);

    let b_read = make_button("Đọc clipboard", false);
    let b_run = make_button("Chuyển mã và sao chép", true);
    let b_close = make_button("Đóng", false);
    pack(root, make_action_bar(&[b_read], &[b_close, b_run]), false, false, 0);
    unsafe { gtk_container_add(dlg, root) };

    CONV_DLG.with(|c| {
        *c.borrow_mut() = Some(ConvWidgets { dlg, from_cb, to_cb, case_cb, tv });
    });
    connect_signal(dlg, "focus-in-event", on_conv_focus as *const c_void, 0);
    connect_signal(b_read, "clicked", on_conv_read as *const c_void, 0);
    connect_signal(b_run, "clicked", on_conv_run as *const c_void, 0);
    connect_signal(b_close, "clicked", on_conv_close as *const c_void, 0);
    unsafe { gtk_widget_grab_focus(tv) };
    run_modal_gtk(dlg);
    CONV_DLG.with(|c| {
        *c.borrow_mut() = None;
    });
}

unsafe extern "C" fn on_conv_read(_: *mut GtkWidget, _: *mut c_void) {
    let tv = CONV_DLG.with(|c| c.borrow().as_ref().map(|w| w.tv));
    if let Some(tv) = tv {
        fill_from_clipboard(tv);
    }
}

unsafe extern "C" fn on_conv_run(_: *mut GtkWidget, _: *mut c_void) {
    let data = CONV_DLG.with(|c| {
        c.borrow()
            .as_ref()
            .map(|w| (get_combo(w.from_cb), get_combo(w.to_cb), get_combo(w.case_cb), w.tv, w.dlg))
    });
    if let Some((f, t, ca, tv, dlg)) = data {
        let src = read_textview(tv);
        let from_enc = match f {
            0 => detect_convert_encoding(&src),
            1 => ConvertEncoding::Unicode,
            2 => ConvertEncoding::Tcvn3,
            3 => ConvertEncoding::VniWindows,
            4 => ConvertEncoding::UnicodeComposite,
            5 => ConvertEncoding::Viqr,
            _ => ConvertEncoding::Unicode,
        };
        let to_enc = match t {
            1 => ConvertEncoding::Tcvn3,
            2 => ConvertEncoding::VniWindows,
            3 => ConvertEncoding::UnicodeComposite,
            4 => ConvertEncoding::Viqr,
            _ => ConvertEncoding::Unicode,
        };
        let case_tf = match ca {
            1 => CaseTransform::Upper,
            2 => CaseTransform::Lower,
            3 => CaseTransform::Sentence,
            4 => CaseTransform::Title,
            5 => CaseTransform::StripDiacritics,
            6 => CaseTransform::NormalizeModernTone,
            7 => CaseTransform::NormalizeClassicTone,
            _ => CaseTransform::None,
        };
        let out = convert_with_encoding(&src, from_enc, to_enc, case_tf);
        write_textview(tv, &out);
        if !write_clipboard_gtk(&out) {
            show_info_modal(dlg, "Chuyển mã văn bản", "Không sao chép được kết quả vào clipboard.");
        }
    }
}

unsafe extern "C" fn on_conv_close(_: *mut GtkWidget, _: *mut c_void) {
    if let Some(dlg) = CONV_DLG.with(|c| c.borrow().as_ref().map(|w| w.dlg)) {
        unsafe { gtk_widget_destroy(dlg) };
    }
}

pub const CAPTURE_HINT: &str = "Nhấn tổ hợp phím mới, ví dụ Ctrl + Shift + F6.";

pub fn capture_hotkey_dialog(parent: *mut GtkWindow, current: HotkeyCombo) -> Option<HotkeyCombo> {
    CAP_OUT.with(|c| c.set(None));
    let dlg = create_modal_gtk(parent, "Đổi phím tắt", 360, 0);
    CAP_WIN.with(|c| c.set(dlg));
    let root = make_vbox(12);
    let shown = make_hbox(12);
    let keys = make_key_chips(&key_chips(&format_hotkey_linux(current)));
    set_a11y_name(keys, &format!("Phím tắt đang dùng: {}", format_hotkey_linux(current)));
    pack(shown, make_label("Đang dùng", true), false, false, 0);
    pack(shown, keys, false, false, 0);
    pack(root, shown, false, false, 0);
    let hint = make_label(CAPTURE_HINT, false);
    unsafe {
        gtk_label_set_line_wrap(hint, 1);
        gtk_label_set_width_chars(hint, 36);
        gtk_label_set_max_width_chars(hint, 36);
    }
    CAP_HINT.with(|c| c.set(hint));
    pack(root, hint, false, false, 0);
    let b_cancel = make_button("Huỷ", false);
    pack(root, make_action_bar(&[], &[b_cancel]), false, false, 0);
    unsafe { gtk_container_add(dlg, root) };
    connect_signal(dlg, "key-press-event", on_cap_keypress as *const c_void, 0);
    connect_signal(b_cancel, "clicked", on_cap_cancel as *const c_void, 0);
    run_modal_gtk(dlg);
    CAP_WIN.with(|c| c.set(ptr::null_mut()));
    CAP_HINT.with(|c| c.set(ptr::null_mut()));
    CAP_OUT.with(|c| c.get())
}

#[derive(Debug, PartialEq, Eq)]
enum HotkeyCapture {
    Waiting,
    Cancelled,
    NeedsModifier,
    Accepted(HotkeyCombo),
}

impl HotkeyCapture {
    fn consumes_key(&self) -> bool {
        *self != HotkeyCapture::Waiting
    }
}

fn hotkey_capture(keyval: u32, state: u32) -> HotkeyCapture {
    if is_modifier_keyval(keyval) {
        return HotkeyCapture::Waiting;
    }
    let combo = HotkeyCombo {
        ctrl: (state & IBUS_CONTROL_MASK) != 0,
        alt: (state & IBUS_MOD1_MASK) != 0,
        shift: (state & IBUS_SHIFT_MASK) != 0,
        win_cmd: (state & IBUS_MOD4_MASK) != 0,
        key_code: gdk_keyval_to_vk(keyval),
    };
    let has_modifier = combo.ctrl || combo.alt || combo.win_cmd;
    if keyval == KEY_ESCAPE && !has_modifier && !combo.shift {
        return HotkeyCapture::Cancelled;
    }
    if combo.key_code == 0 || !(has_modifier || (0x70..=0x87).contains(&combo.key_code)) {
        return HotkeyCapture::NeedsModifier;
    }
    HotkeyCapture::Accepted(combo)
}

unsafe extern "C" fn on_cap_keypress(
    w: *mut GtkWidget,
    ev: *mut GdkEventKey,
    _: *mut c_void,
) -> c_int {
    let e = unsafe { &*ev };
    let capture = hotkey_capture(e.keyval, e.state);
    let consumed = c_int::from(capture.consumes_key());
    match capture {
        HotkeyCapture::Waiting => return consumed,
        HotkeyCapture::NeedsModifier => {
            let hint = CAP_HINT.with(|c| c.get());
            if !hint.is_null() {
                set_label_text(hint, "Hãy giữ thêm Ctrl, Alt hoặc Super, hoặc dùng phím F1 đến F24.");
            }
            return consumed;
        }
        HotkeyCapture::Cancelled => {}
        HotkeyCapture::Accepted(combo) => CAP_OUT.with(|c| c.set(Some(combo))),
    }
    unsafe { gtk_widget_destroy(w) };
    consumed
}

unsafe extern "C" fn on_cap_cancel(_: *mut GtkWidget, _: *mut c_void) {
    let w = CAP_WIN.with(|c| c.get());
    if !w.is_null() {
        unsafe { gtk_widget_destroy(w) };
    }
}

pub fn pick_file_path(
    parent: *mut GtkWindow,
    title: &str,
    save: bool,
    default_name: &str,
) -> Option<String> {
    pick_file_path_inner(parent, title, save, default_name, true)
}

pub fn pick_sync_file_path(parent: *mut GtkWindow, current: &str) -> Option<String> {
    let default_name = std::path::Path::new(current.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("mskey-sync.json");
    pick_file_path_inner(parent, "Chọn tệp cấu hình đồng bộ", true, default_name, false)
}

fn pick_file_path_inner(
    parent: *mut GtkWindow,
    title: &str,
    save: bool,
    default_name: &str,
    confirm_overwrite: bool,
) -> Option<String> {
    let dlg = create_modal_gtk(parent, title, 600, 420);
    let root = make_vbox(12);
    let action = if save { GTK_FILE_CHOOSER_ACTION_SAVE } else { GTK_FILE_CHOOSER_ACTION_OPEN };
    let chooser = unsafe { gtk_file_chooser_widget_new(action) };
    unsafe {
        gtk_widget_set_hexpand(chooser, 1);
        gtk_widget_set_vexpand(chooser, 1);
        if save && !default_name.is_empty() {
            let cn = crate::gio_ffi::cstr(default_name);
            gtk_file_chooser_set_current_name(chooser, cn.as_ptr());
        }
    }
    pack(root, chooser, true, true, 0);
    let b_ok = make_button(if save { "Lưu tệp này" } else { "Mở tệp này" }, true);
    let b_cancel = make_button("Huỷ", false);
    pack(root, make_action_bar(&[], &[b_cancel, b_ok]), false, false, 0);
    unsafe { gtk_container_add(dlg, root) };

    TREE_DLG.with(|c| {
        *c.borrow_mut() = Some(TreeChooser {
            dlg,
            chooser,
            confirm_overwrite: save && confirm_overwrite,
            path: None,
        });
    });
    connect_signal(chooser, "file-activated", on_tree_open as *const c_void, 0);
    connect_signal(b_ok, "clicked", on_tree_open as *const c_void, 0);
    connect_signal(b_cancel, "clicked", on_tree_cancel as *const c_void, 0);
    run_modal_gtk(dlg);
    TREE_DLG.with(|c| c.borrow_mut().take().and_then(|s| s.path))
}

pub fn pick_and_import_evkey_tree(
    parent: *mut GtkWindow,
    current: &Config,
) -> Option<Result<Config, String>> {
    let path = pick_file_path(parent, "Chọn tệp setting.tree của EVKey", false, "")?;
    Some(read_text_file(Path::new(&path)).and_then(|raw| import_evkey_over(current, &raw)))
}

unsafe extern "C" fn on_tree_open(_: *mut GtkWidget, _: *mut c_void) {
    let Some((dlg, chooser, confirm_overwrite)) = TREE_DLG
        .with(|c| c.borrow().as_ref().map(|st| (st.dlg, st.chooser, st.confirm_overwrite)))
    else {
        return;
    };
    let raw = unsafe { gtk_file_chooser_get_filename(chooser) };
    if raw.is_null() {
        return;
    }
    let path = unsafe { from_cstr(raw) };
    unsafe { g_free(raw as *mut c_void) };
    if confirm_overwrite
        && Path::new(&path).exists()
        && !show_confirm_modal(
            dlg,
            "Ghi đè tệp",
            &format!("Tệp {path} đã có. Nội dung cũ sẽ bị thay thế."),
            "Ghi đè",
        )
    {
        return;
    }
    let still_open = TREE_DLG.with(|c| {
        let mut chosen = c.borrow_mut();
        let Some(st) = chosen.as_mut().filter(|st| st.dlg == dlg) else {
            return false;
        };
        st.path = Some(path);
        true
    });
    if still_open {
        unsafe { gtk_widget_destroy(dlg) };
    }
}

unsafe extern "C" fn on_tree_cancel(_: *mut GtkWidget, _: *mut c_void) {
    if let Some(dlg) = TREE_DLG.with(|c| c.borrow().as_ref().map(|w| w.dlg)) {
        unsafe { gtk_widget_destroy(dlg) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(ctrl: bool, shift: bool, key_code: u32) -> HotkeyCombo {
        HotkeyCombo { ctrl, shift, alt: false, win_cmd: false, key_code }
    }

    #[test]
    fn escape_cancels_and_bare_keys_are_refused() {
        assert_eq!(hotkey_capture(KEY_ESCAPE, 0), HotkeyCapture::Cancelled);
        for key in ['a' as u32, '1' as u32, ' ' as u32, crate::keyval::KEY_RETURN, crate::keyval::KEY_TAB] {
            assert_eq!(hotkey_capture(key, 0), HotkeyCapture::NeedsModifier);
            assert_eq!(hotkey_capture(key, IBUS_SHIFT_MASK), HotkeyCapture::NeedsModifier);
        }
        for key in [crate::keyval::KEY_ISO_LEVEL3_SHIFT, crate::keyval::KEY_NUM_LOCK] {
            assert_eq!(hotkey_capture(key, 0), HotkeyCapture::Waiting);
        }
    }

    #[test]
    fn a_refused_key_does_not_reach_the_cancel_button() {
        for key in [' ' as u32, crate::keyval::KEY_RETURN, 'a' as u32, KEY_ESCAPE] {
            assert!(hotkey_capture(key, 0).consumes_key());
        }
        assert!(!hotkey_capture(crate::keyval::KEY_NUM_LOCK, 0).consumes_key());
    }

    #[test]
    fn a_modifier_with_an_unknown_key_is_refused() {
        const KEY_VOID_SYMBOL: u32 = 0x00ff_ffff;
        assert_eq!(gdk_keyval_to_vk(KEY_VOID_SYMBOL), 0);
        for state in [IBUS_CONTROL_MASK, IBUS_MOD1_MASK, IBUS_MOD4_MASK] {
            assert_eq!(hotkey_capture(KEY_VOID_SYMBOL, state), HotkeyCapture::NeedsModifier);
        }
        assert_eq!(
            hotkey_capture('k' as u32, IBUS_CONTROL_MASK),
            HotkeyCapture::Accepted(combo(true, false, 'K' as u32))
        );
    }

    #[test]
    fn combinations_and_function_keys_are_accepted() {
        assert_eq!(hotkey_capture(0xffc3, 0), HotkeyCapture::Accepted(combo(false, false, 0x75)));
        assert_eq!(
            hotkey_capture('!' as u32, IBUS_CONTROL_MASK | IBUS_SHIFT_MASK),
            HotkeyCapture::Accepted(combo(true, true, 0x31))
        );
    }
}
