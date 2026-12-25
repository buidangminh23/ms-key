use std::cell::RefCell;
use std::os::raw::c_int;
use std::path::{Path, PathBuf};
use std::ptr;
use std::rc::Rc;

use mskey_core::{Config, HotkeyAction, MacroEntry, ThemeMode};

use crate::config_store::NEVER_READ;
use crate::gio_ffi::{cstr, from_cstr};
use crate::gtk_dialogs::set_converter_text;
use crate::gtk_ffi::*;
use crate::gtk_helpers::{DialogHost, host_dialogs, lay_out_hosted};
use crate::gtk_theme::{apply_settings_theme, use_system_theme};
use crate::settings_actions::{may_close, notice, on_try_key};
use crate::settings_model::{Page, System, Toggle};
use crate::settings_pages::Action;
use crate::settings_state::SettingsState;
use crate::settings_ui::{BoundControl, a11y_name, set_ui_scale, ui_scale, with_app};
use crate::settings_window::{close_window, open_window, refresh};

pub fn fixture_config() -> Config {
    let entry = |shortcut: &str, expansion: &str| MacroEntry {
        shortcut: shortcut.to_string(),
        expansion: expansion.to_string(),
        enabled: true,
    };
    Config {
        macros: vec![entry("vn", "Việt Nam"), entry("dc", "Địa chỉ")],
        theme: ThemeMode::Light,
        ..Config::default()
    }
}

pub fn pump() {
    let fixed = with_app(|app| app.chrome.fixed_size.map(|size| (app.chrome.win, size))).flatten();
    for _ in 0..3 {
        unsafe {
            while gtk_events_pending() != 0 {
                gtk_main_iteration_do(0);
            }
            if let Some((win, (width, height))) = fixed {
                let mut area = GtkAllocation { x: 0, y: 0, width, height };
                gtk_widget_size_allocate(win, &mut area);
            }
            gdk_window_process_all_updates();
        }
    }
}

pub fn open_fixture(path: PathBuf, cfg: Config, size: (i32, i32)) -> *mut GtkWidget {
    let state = SettingsState::new(path, cfg, NEVER_READ, System::LINUX_X11);
    open_state(state, size)
}

pub fn open_state(state: SettingsState, size: (i32, i32)) -> *mut GtkWidget {
    let settings = unsafe { gtk_settings_get_default() };
    if !settings.is_null() {
        let animations = cstr("gtk-enable-animations");
        unsafe { g_object_set(settings, animations.as_ptr(), 0 as c_int, ptr::null::<u8>()) };
    }
    let win = open_window(state, Some(size), false);
    with_app(|app| unsafe {
        let root = gtk_widget_get_parent(app.chrome.bar);
        let body = gtk_widget_get_parent(app.chrome.nav);
        let chain = g_list_append(g_list_append(ptr::null_mut(), body), app.chrome.bar);
        gtk_container_set_focus_chain(root, chain);
        g_list_free(chain);
    });
    pump();
    win
}

pub fn show_page(page: Page) {
    with_app(|app| {
        app.state.go(page);
        refresh(app);
    });
    pump();
}

pub fn show_search(query: &str) {
    with_app(|app| {
        app.state.set_query(query);
        refresh(app);
    });
    pump();
}

pub fn snapshot(win: *mut GtkWidget, file: &Path) -> Result<(), String> {
    pump();
    let_frames_pass();
    pump();
    write_surface(win, file)
}

fn let_frames_pass() {
    let settled = std::time::Instant::now();
    while settled.elapsed() < std::time::Duration::from_millis(40) {
        unsafe {
            while gtk_events_pending() != 0 {
                gtk_main_iteration_do(0);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(4));
    }
}

pub fn snapshot_dialog(dialog: *mut GtkWidget, file: &Path) -> Result<(i32, i32), String> {
    lay_out_hosted(dialog);
    let_frames_pass();
    let size = lay_out_hosted(dialog);
    let name = cstr(&file.to_string_lossy());
    unsafe {
        let surface = cairo_image_surface_create(CAIRO_FORMAT_ARGB32, size.0, size.1);
        let context = cairo_create(surface);
        gtk_widget_draw(dialog, context);
        cairo_destroy(context);
        cairo_surface_flush(surface);
        let status = cairo_surface_write_to_png(surface, name.as_ptr());
        cairo_surface_destroy(surface);
        match status {
            0 => Ok(size),
            status => Err(format!("cairo could not write {} (status {status})", file.display())),
        }
    }
}

fn write_surface(win: *mut GtkWidget, file: &Path) -> Result<(), String> {
    let name = cstr(&file.to_string_lossy());
    unsafe {
        let surface = gtk_offscreen_window_get_surface(win);
        if surface.is_null() {
            return Err("the window has no drawing surface".to_string());
        }
        cairo_surface_flush(surface);
        match cairo_surface_write_to_png(surface, name.as_ptr()) {
            0 => Ok(()),
            status => Err(format!("cairo could not write {} (status {status})", file.display())),
        }
    }
}

fn is_container(widget: *mut GtkWidget) -> bool {
    unsafe { g_type_check_instance_is_a(widget, gtk_container_get_type()) != 0 }
}

fn children(widget: *mut GtkWidget) -> Vec<*mut GtkWidget> {
    if !is_container(widget) {
        return Vec::new();
    }
    unsafe {
        let list = gtk_container_get_children(widget);
        let found = (0..g_list_length(list)).map(|index| g_list_nth_data(list, index)).collect();
        g_list_free(list);
        found
    }
}

fn describe(widget: *mut GtkWidget) -> String {
    let kind = unsafe { from_cstr(gtk_widget_get_name(widget)) };
    let name = a11y_name(widget);
    if name.is_empty() { kind } else { format!("{kind} “{name}”") }
}

fn check_widget(
    widget: *mut GtkWidget,
    win: *mut GtkWidget,
    size: (i32, i32),
    scrolls: bool,
    path: &str,
    faults: &mut Vec<String>,
) {
    if unsafe { gtk_widget_get_visible(widget) } == 0 {
        return;
    }
    let here = format!("{path} > {}", describe(widget));
    let mut area = GtkAllocation::default();
    let (mut left, mut top): (c_int, c_int) = (0, 0);
    let (mut least_width, mut least_height): (c_int, c_int) = (0, 0);
    unsafe {
        gtk_widget_get_allocation(widget, &mut area);
        if widget != win {
            gtk_widget_translate_coordinates(widget, win, 0, 0, &mut left, &mut top);
        }
        gtk_widget_get_preferred_width(widget, &mut least_width, ptr::null_mut());
        gtk_widget_get_preferred_height_for_width(widget, area.width.max(1), &mut least_height, ptr::null_mut());
    }
    if left < 0 || left + area.width > size.0 {
        faults.push(format!("{here}: spans x {left}..{} outside the {} wide window", left + area.width, size.0));
    }
    if !scrolls && (top < 0 || top + area.height > size.1) {
        faults.push(format!("{here}: spans y {top}..{} outside the {} high window", top + area.height, size.1));
    }
    if area.width < least_width {
        faults.push(format!("{here}: is {} wide but needs {least_width}", area.width));
    }
    let is_port = with_app(|app| app.chrome.scroller == unsafe { gtk_widget_get_parent(widget) }) == Some(true);
    if !is_port && widget != win && area.height < least_height {
        faults.push(format!("{here}: is {} high but needs {least_height}", area.height));
    }
    let scrolls = scrolls || with_app(|app| app.chrome.scroller == widget) == Some(true);
    for child in children(widget) {
        check_widget(child, win, size, scrolls, &here, faults);
    }
}

pub fn layout_faults(win: *mut GtkWidget, expected: (i32, i32)) -> Vec<String> {
    pump();
    let mut faults = Vec::new();
    let mut area = GtkAllocation::default();
    unsafe { gtk_widget_get_allocation(win, &mut area) };
    if (area.width, area.height) != expected {
        faults.push(format!(
            "the window is {}x{} but {}x{} was asked for",
            area.width, area.height, expected.0, expected.1
        ));
    }
    check_widget(win, win, expected, false, "", &mut faults);
    faults
}

fn tell_focus(widget: *mut GtkWidget, has_focus: bool) {
    if widget.is_null() {
        return;
    }
    let mut event = GdkEventFocus {
        type_: GDK_FOCUS_CHANGE,
        window: unsafe { gtk_widget_get_window(widget) },
        send_event: 1,
        is_in: i16::from(has_focus),
    };
    unsafe { gtk_widget_send_focus_change(widget, (&mut event as *mut GdkEventFocus).cast()) };
}

pub fn press_tab(win: *mut GtkWidget) -> *mut GtkWidget {
    let before = unsafe { gtk_window_get_focus(win) };
    tell_focus(before, true);
    let moved = unsafe { gtk_widget_child_focus(win, GTK_DIR_TAB_FORWARD) } != 0;
    tell_focus(before, false);
    if moved { unsafe { gtk_window_get_focus(win) } } else { ptr::null_mut() }
}

fn named(widget: *mut GtkWidget) -> String {
    let mut at = widget;
    while !at.is_null() {
        let name = a11y_name(at);
        if !name.is_empty() {
            return name;
        }
        at = unsafe { gtk_widget_get_parent(at) };
    }
    String::new()
}

pub fn focus_order(win: *mut GtkWidget, limit: usize) -> Vec<String> {
    unsafe { gtk_window_set_focus(win, ptr::null_mut()) };
    let mut order = Vec::new();
    while order.len() < limit {
        let focus = press_tab(win);
        if focus.is_null() {
            break;
        }
        order.push(named(focus));
    }
    order
}

pub const SHOT_SIZES: [(&str, f64, (i32, i32)); 3] =
    [("100", 1.0, (720, 640)), ("150", 1.5, (1080, 960)), ("640x480", 1.0, (640, 480))];

pub fn type_sample(keys: &str) -> Option<String> {
    let entry = with_app(|app| {
        app.bound.iter().find_map(|item| match item.control {
            BoundControl::Try(entry) => Some(entry),
            _ => None,
        })
    })??;
    for key in keys.chars() {
        let mut event = GdkEventKey {
            type_: GDK_KEY_PRESS,
            window: ptr::null_mut(),
            send_event: 0,
            time: 0,
            state: 0,
            keyval: key as u32,
            length: 0,
            string: ptr::null_mut(),
            hardware_keycode: 0,
            group: 0,
            is_modifier: 0,
        };
        if unsafe { on_try_key(entry, &mut event, ptr::null_mut()) } != 0 {
            continue;
        }
        let typed = cstr(&key.to_string());
        unsafe {
            let mut position = gtk_editable_get_position(entry);
            gtk_editable_insert_text(entry, typed.as_ptr(), -1, &mut position);
            gtk_editable_set_position(entry, position);
        }
    }
    pump();
    Some(unsafe { from_cstr(gtk_entry_get_text(entry)) })
}

fn is_kind(widget: *mut GtkWidget, kind: usize) -> bool {
    unsafe { g_type_check_instance_is_a(widget, kind) != 0 }
}

pub fn descendants(widget: *mut GtkWidget) -> Vec<*mut GtkWidget> {
    let mut found = Vec::new();
    for child in children(widget) {
        found.push(child);
        found.extend(descendants(child));
    }
    found
}

pub fn dialog_buttons(dialog: *mut GtkWidget) -> Vec<(String, *mut GtkWidget)> {
    descendants(dialog)
        .into_iter()
        .filter(|widget| is_kind(*widget, unsafe { gtk_button_get_type() }))
        .map(|button| (unsafe { from_cstr(gtk_button_get_label(button)) }, button))
        .filter(|(label, _)| !label.is_empty())
        .collect()
}

pub fn dialog_entries(dialog: *mut GtkWidget) -> Vec<*mut GtkWidget> {
    descendants(dialog).into_iter().filter(|widget| is_kind(*widget, unsafe { gtk_entry_get_type() })).collect()
}

pub fn dialog_texts(dialog: *mut GtkWidget) -> Vec<String> {
    descendants(dialog)
        .into_iter()
        .filter(|widget| is_kind(*widget, unsafe { gtk_label_get_type() }))
        .filter(|label| unsafe { gtk_widget_get_visible(*label) } != 0)
        .map(|label| unsafe { from_cstr(gtk_label_get_text(label)) })
        .filter(|text| !text.is_empty())
        .collect()
}

pub fn dialog_button(dialog: *mut GtkWidget, label: &str) -> Option<*mut GtkWidget> {
    dialog_buttons(dialog).into_iter().find(|(known, _)| known == label).map(|(_, button)| button)
}

pub fn click_dialog(dialog: *mut GtkWidget, label: &str) -> bool {
    match dialog_button(dialog, label) {
        Some(button) if unsafe { gtk_widget_get_sensitive(button) } != 0 => {
            unsafe { gtk_button_clicked(button) };
            true
        }
        _ => false,
    }
}

pub fn type_into(entry: *mut GtkWidget, text: &str) {
    let text = cstr(text);
    unsafe { gtk_entry_set_text(entry, text.as_ptr()) };
}

pub fn scroll_over(widget: *mut GtkWidget) -> bool {
    let mut event = GdkEventScroll {
        type_: GDK_SCROLL,
        window: unsafe { gtk_widget_get_window(widget) },
        send_event: 1,
        time: 0,
        x: 4.0,
        y: 4.0,
        state: 0,
        direction: GDK_SCROLL_DOWN,
        device: ptr::null_mut(),
        x_root: 4.0,
        y_root: 4.0,
        delta_x: 0.0,
        delta_y: 1.0,
        is_stop: 0,
    };
    unsafe { gtk_widget_event(widget, (&mut event as *mut GdkEventScroll).cast()) != 0 }
}

pub fn focus_with_keyboard(win: *mut GtkWidget, widget: *mut GtkWidget) {
    unsafe {
        gtk_window_set_focus_visible(win, 1);
        gtk_widget_grab_focus(widget);
    }
    tell_focus(widget, true);
    pump();
}

unsafe extern "C" fn on_watched_gone(data: *mut std::ffi::c_void, _: *mut std::ffi::c_void) {
    let flag = unsafe { Rc::from_raw(data as *const std::cell::Cell<bool>) };
    flag.set(true);
}

pub fn gone_flag(widget: *mut GtkWidget) -> Rc<std::cell::Cell<bool>> {
    let flag = Rc::new(std::cell::Cell::new(false));
    let raw = Rc::into_raw(flag.clone());
    unsafe { g_object_weak_ref(widget, Some(on_watched_gone), raw as *mut std::ffi::c_void) };
    flag
}

pub fn left_edge(widget: *mut GtkWidget, win: *mut GtkWidget) -> (i32, i32) {
    let mut area = GtkAllocation::default();
    let (mut left, mut top): (c_int, c_int) = (0, 0);
    unsafe {
        gtk_widget_get_allocation(widget, &mut area);
        gtk_widget_translate_coordinates(widget, win, 0, 0, &mut left, &mut top);
    }
    (left, area.width)
}

pub fn size_of(widget: *mut GtkWidget) -> (i32, i32) {
    let mut area = GtkAllocation::default();
    unsafe { gtk_widget_get_allocation(widget, &mut area) };
    (area.width, area.height)
}

pub fn has_class(widget: *mut GtkWidget, class: &str) -> bool {
    let class = cstr(class);
    unsafe { gtk_style_context_has_class(gtk_widget_get_style_context(widget), class.as_ptr()) != 0 }
}

pub fn rich_fixture() -> Config {
    let entry = |shortcut: &str, expansion: &str, enabled: bool| MacroEntry {
        shortcut: shortcut.to_string(),
        expansion: expansion.to_string(),
        enabled,
    };
    let mut cfg = Config {
        macros: vec![
            entry("vn", "Việt Nam", true),
            entry("dc", "Số 1 Tràng Tiền, Hoàn Kiếm, Hà Nội", true),
            entry("kinhguiquykhachhang", "Kính gửi Quý khách hàng", true),
            entry("ck", "Chuyển khoản qua ngân hàng trong vòng ba ngày làm việc kể từ ngày nhận hoá đơn", false),
            entry("tb", "Trân trọng thông báo", true),
        ],
        user_dict_words: ["Nguyễn Văn A", "kubernetes", "PostgreSQL", "mskey"].map(str::to_string).to_vec(),
        ..fixture_config()
    };
    cfg.save_current_as_profile("Công việc");
    cfg
}

type ShotLog = Rc<RefCell<Vec<String>>>;

struct Shots {
    dir: PathBuf,
    suffix: String,
    log: ShotLog,
    written: Rc<RefCell<usize>>,
}

impl Shots {
    fn file(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}-{}.png", self.suffix))
    }

    fn window(&self, win: *mut GtkWidget, name: &str) {
        match snapshot(win, &self.file(name)) {
            Ok(()) => *self.written.borrow_mut() += 1,
            Err(err) => self.log.borrow_mut().push(err),
        }
    }

    fn dialog(&self, name: &str, prepare: impl FnOnce(*mut GtkWidget) + 'static) -> DialogHost {
        let (file, log, written) = (self.file(name), self.log.clone(), self.written.clone());
        Box::new(move |dialog| {
            prepare(dialog);
            match snapshot_dialog(dialog, &file) {
                Ok(_) => *written.borrow_mut() += 1,
                Err(err) => log.borrow_mut().push(err),
            }
        })
    }
}

fn first_switch() -> Option<*mut GtkWidget> {
    with_app(|app| {
        app.bound.iter().find_map(|item| match item.control {
            BoundControl::Switch(widget) => Some(widget),
            _ => None,
        })
    })
    .flatten()
}

fn render_dialogs(shots: &Shots) {
    let run = |hosts: Vec<DialogHost>, action: Action| host_dialogs(hosts, || crate::settings_dialogs::run(action));
    with_app(|app| {
        app.state.go(Page::Macros);
        refresh(app);
    });
    run(vec![shots.dialog("dlg-macros", |_| {})], Action::MacroOpen);
    run(vec![shots.dialog("dlg-dictionary", |_| {})], Action::OpenDict);
    run(vec![shots.dialog("dlg-keymap", |_| {})], Action::EditKeys);
    run(
        vec![shots.dialog("dlg-converter", |_| set_converter_text("Chµo mõng b¹n ®Õn víi MS Key\nTiếng Việt có dấu"))],
        Action::OpenConverter,
    );
    host_dialogs(vec![shots.dialog("dlg-hotkey", |_| {})], || {
        crate::settings_dialogs::capture_hotkey(HotkeyAction::SwitchLanguage);
    });
    run(vec![shots.dialog("dlg-add-macro", |_| {})], Action::MacroAdd);
    run(
        vec![shots.dialog("dlg-add-macro-refused", |dialog| {
            let entries = dialog_entries(dialog);
            type_into(entries[0], "xin chao");
            type_into(entries[1], "Xin chào");
            click_dialog(dialog, "Thêm");
        })],
        Action::MacroAdd,
    );
    run(
        vec![
            Box::new(|dialog| {
                let entries = dialog_entries(dialog);
                type_into(entries[0], "vn");
                type_into(entries[1], "Vietnam");
                click_dialog(dialog, "Thêm");
            }),
            shots.dialog("dlg-add-macro-replace", |_| {}),
        ],
        Action::MacroAdd,
    );
    run(vec![shots.dialog("dlg-save-profile", |_| {})], Action::SaveProfile);
    run(vec![shots.dialog("dlg-confirm", |_| {})], Action::RestoreDefaults);
    host_dialogs(vec![shots.dialog("dlg-info", |_| {})], || {
        notice("Nhập bảng gõ tắt (.txt)", crate::linux_extra::NO_MACROS_IN_FILE);
    });
}

fn render_states(shots: &Shots, win: *mut GtkWidget) {
    show_page(Page::Macros);
    shots.window(win, "state-macros");
    show_search("gõ thử");
    shots.window(win, "state-search-try");
    show_search("tự");
    shots.window(win, "state-search");
    show_search("");
    show_page(Page::Tone);
    if let Some(switch) = first_switch() {
        focus_with_keyboard(win, switch);
    }
    shots.window(win, "state-switch-focus");
}

fn render_save_failure(shots: &Shots, blocked: &Path, cfg: Config, size: (i32, i32)) {
    let state = SettingsState::new(blocked.join("config.json"), cfg, 0, System::LINUX_X11);
    let win = open_state(state, size);
    show_page(Page::Tone);
    with_app(|app| {
        let flipped = !app.state.cfg.free_tone;
        app.state.set_toggle(Toggle::FreeTone, flipped);
        refresh(app);
    });
    pump();
    shots.window(win, "state-save-failure");
    host_dialogs(vec![shots.dialog("dlg-unsaved-close", |_| {})], may_close);
    close_window();
    pump();
}

fn render_high_contrast(shots: &Shots, config_path: &Path) {
    for (theme, name) in [("HighContrast", "hc-light"), ("HighContrastInverse", "hc-dark")] {
        use_system_theme(theme);
        let win = open_fixture(config_path.to_path_buf(), rich_fixture(), (720, 640));
        for page in [Page::Typing, Page::Tone, Page::Macros, Page::Hotkeys] {
            show_page(page);
            shots.window(win, &format!("{}-{name}", page.slug()));
        }
        host_dialogs(vec![shots.dialog(&format!("dlg-converter-{name}"), |_| {})], || {
            crate::settings_dialogs::run(Action::OpenConverter);
        });
        close_window();
        pump();
    }
    use_system_theme("Adwaita");
    apply_settings_theme(false, ui_scale());
}

pub fn render_all(dir: &Path) -> Result<usize, String> {
    if !crate::settings_run::ensure_gtk_init() {
        return Err("no GTK display available".to_string());
    }
    std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    let scratch = std::env::temp_dir().join(format!("mskey-shot-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).map_err(|err| err.to_string())?;
    let config_path = scratch.join("config.json");
    let blocked = scratch.join("blocked");
    std::fs::write(&blocked, "not a folder").map_err(|err| err.to_string())?;
    let log: ShotLog = Rc::new(RefCell::new(Vec::new()));
    let written = Rc::new(RefCell::new(0));
    for (theme, dark) in [("light", false), ("dark", true)] {
        for (label, scale, size) in SHOT_SIZES {
            set_ui_scale(scale);
            let shots = Shots {
                dir: dir.to_path_buf(),
                suffix: format!("{theme}-{label}"),
                log: log.clone(),
                written: written.clone(),
            };
            let themed = |cfg: Config| Config { theme: if dark { ThemeMode::Dark } else { ThemeMode::Light }, ..cfg };
            let win = open_fixture(config_path.clone(), themed(fixture_config()), size);
            for page in Page::ALL {
                show_page(page);
                if page == Page::Typing {
                    type_sample("Xin chaof Vieejt Nam");
                }
                shots.window(win, page.slug());
            }
            close_window();
            pump();
            if label == "640x480" {
                continue;
            }
            let win = open_fixture(config_path.clone(), themed(rich_fixture()), size);
            render_states(&shots, win);
            render_dialogs(&shots);
            close_window();
            pump();
            render_save_failure(&shots, &blocked, themed(rich_fixture()), size);
        }
    }
    set_ui_scale(1.0);
    let shots = Shots { dir: dir.to_path_buf(), suffix: "100".to_string(), log: log.clone(), written: written.clone() };
    render_high_contrast(&shots, &config_path);
    let _ = std::fs::remove_file(&config_path);
    let _ = std::fs::remove_file(&blocked);
    let _ = std::fs::remove_dir(&scratch);
    let faults = log.borrow();
    if !faults.is_empty() {
        return Err(faults.join("\n"));
    }
    let count = *written.borrow();
    Ok(count)
}
