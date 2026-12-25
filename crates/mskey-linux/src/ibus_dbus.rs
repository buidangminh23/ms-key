use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::{CString, c_void};
use std::os::raw::{c_char, c_int};
use std::process::Command;
use std::ptr;
use std::time::{Duration, Instant};

use mskey_core::{Charset, Config, InputMethod, Mechanism, trace, trace_event};

use crate::config_store::{
    NEVER_READ, config_dir, config_file_path, current_exe_path, effective_config_mtime_nanos,
    load_config_and_mtime, read_saved_config, resolve_ibus_address, save_change, save_last_esc_word,
    unreadable_config_notice,
};
use crate::gio_ffi::{
    G_DBUS_CONNECTION_FLAGS_AUTHENTICATION_CLIENT, G_DBUS_CONNECTION_FLAGS_MESSAGE_BUS_CONNECTION,
    GDBusConnection, GDBusInterfaceInfo, GDBusInterfaceVTable, GDBusMethodInvocation, GVariant,
    cstr, from_cstr, g_dbus_connection_call_sync, g_dbus_connection_new_for_address_sync,
    g_dbus_connection_register_object, g_dbus_method_invocation_return_value,
    g_dbus_node_info_lookup_interface, g_dbus_node_info_new_for_xml, g_dbus_node_info_unref,
    g_error_free, g_main_loop_new, g_main_loop_quit, g_main_loop_run, g_main_loop_unref,
    g_timeout_add, g_variant_get_child_value, g_variant_get_uint32, g_variant_new_boolean,
    g_variant_new_object_path, g_variant_new_string, g_variant_new_tuple, g_variant_new_uint32,
    g_variant_unref, gdk_beep,
};
use crate::gtk_helpers::read_clipboard_gtk;
use crate::ibus_logic::{
    ContextTable, IbusOp, IbusSession, SelectionCopy, SelectionCopyWatch, SelectionPaste,
    forwarded_key_events, plan_selection_paste,
};
use crate::ibus_variant::{
    emit_commit_text, emit_delete_surrounding, emit_forward_key, emit_no_args, emit_preedit,
    extract_content_type, extract_cursor_rect, extract_str_arg, extract_surrounding_args,
    extract_u32_arg, register_panel_properties,
};
use crate::keyval::{IBUS_RELEASE_MASK, KEY_ESCAPE};
use crate::linux_extra::{
    apply_clipboard_paste_linux, clipboard_replace_refusal, detect_active_app, ensure_gtk_init,
    hide_linux_caret_hud, is_terminal_app, is_us_keyboard_layout, is_wayland_session,
    notify_in_background, read_clipboard_text,
    show_linux_caret_hud, show_linux_switch_osd, trigger_copy_keystroke, try_clipboard_paste_linux,
    write_clipboard_text,
};
use crate::trace_store::{TraceStore, VERSION};

const FACTORY_XML: &str = "<node><interface name='org.freedesktop.IBus.Factory'><method name='CreateEngine'><arg direction='in' type='s' name='name'/><arg direction='out' type='o'/></method><method name='Destroy'/></interface></node>";

const ENGINE_XML: &str = "\
<node><interface name='org.freedesktop.IBus.Engine'>\
<method name='ProcessKeyEvent'><arg direction='in' type='u' name='keyval'/><arg direction='in' type='u' name='keycode'/><arg direction='in' type='u' name='state'/><arg direction='out' type='b'/></method>\
<method name='SetCapabilities'><arg direction='in' type='u' name='caps'/></method>\
<method name='PropertyActivate'><arg direction='in' type='s' name='name'/><arg direction='in' type='u' name='state'/></method>\
<method name='PropertyShow'><arg direction='in' type='s' name='name'/></method>\
<method name='PropertyHide'><arg direction='in' type='s' name='name'/></method>\
<method name='SetCursorLocation'><arg direction='in' type='i' name='x'/><arg direction='in' type='i' name='y'/><arg direction='in' type='i' name='w'/><arg direction='in' type='i' name='h'/></method>\
<method name='SetSurroundingText'><arg direction='in' type='v' name='text'/><arg direction='in' type='u' name='cursor'/><arg direction='in' type='u' name='anchor'/></method>\
<method name='FocusIn'/><method name='FocusInId'><arg direction='in' type='s' name='object_path'/><arg direction='in' type='s' name='client'/></method>\
<method name='FocusOut'/><method name='FocusOutId'><arg direction='in' type='s' name='object_path'/></method>\
<method name='Reset'/><method name='Enable'/><method name='Disable'/>\
<method name='PageUp'/><method name='PageDown'/><method name='CursorUp'/><method name='CursorDown'/>\
<method name='CandidateClicked'><arg direction='in' type='u' name='index'/><arg direction='in' type='u' name='button'/><arg direction='in' type='u' name='state'/></method>\
<property name='ContentType' type='(uu)' access='write'/>\
</interface></node>";

struct DaemonState {
    conn: *mut GDBusConnection,
    engine_iface: *mut GDBusInterfaceInfo,
    engine_seq: u32,
    contexts: ContextTable,
    focus_serial: u64,
    session: IbusSession,
    last_mtime: u128,
}

impl DaemonState {
    fn activate_path(&mut self, path: &str) {
        self.contexts.activate(path, &mut self.session);
    }

    fn save_change(&mut self, change: impl Fn(&mut Config)) -> Config {
        let saved = save_change(self.last_mtime, self.session.engine.config(), change);
        self.last_mtime = saved.seen_mtime;
        self.session.update_config(saved.config.clone());
        saved.config
    }
}

struct EngineCall {
    conn: *mut GDBusConnection,
    path: String,
    method: String,
    parameters: *mut GVariant,
    invocation: *mut GDBusMethodInvocation,
}

impl EngineCall {
    fn run(self) {
        if self.method == "ProcessKeyEvent" {
            handle_process_key(self.conn, &self.path, self.parameters, self.invocation);
        } else {
            dispatch_non_key_method(self.conn, &self.path, &self.method, self.parameters);
            unsafe { g_dbus_method_invocation_return_value(self.invocation, ptr::null_mut()) };
        }
        unsafe { g_variant_unref(self.parameters) };
    }
}

struct SelectionJob {
    path: String,
    focus_serial: u64,
    original: Option<String>,
    watch: SelectionCopyWatch,
}

const SELECTION_START_MS: u32 = 10;
const SELECTION_POLL_MS: u32 = 30;
const SELECTION_RESTORE_MS: u32 = 150;
const SELECTION_SENTINEL: &str = "\u{2063}\u{2060}\u{2063}\u{2060}\u{2063}";

unsafe extern "C" {
    fn g_variant_ref(value: *mut GVariant) -> *mut GVariant;
    fn g_dbus_connection_set_exit_on_close(conn: *mut GDBusConnection, exit_on_close: c_int);
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

thread_local! {
    static DAEMON: RefCell<Option<DaemonState>> = const { RefCell::new(None) };
    static MAIN_LOOP: Cell<*mut c_void> = const { Cell::new(ptr::null_mut()) };
    static CALL_RUNNING: Cell<bool> = const { Cell::new(false) };
    static WAITING_CALLS: RefCell<VecDeque<EngineCall>> = const { RefCell::new(VecDeque::new()) };
    static SELECTION_JOB: RefCell<Option<SelectionJob>> = const { RefCell::new(None) };
    static SELECTION_RESTORE: RefCell<Option<String>> = const { RefCell::new(None) };
    static SELECTION_BUSY: Cell<bool> = const { Cell::new(false) };
    static TRACE_STORE: TraceStore = TraceStore::new(&config_dir());
}

fn sync_trace_marker() {
    TRACE_STORE.with(|store| {
        store.sync_enabled(VERSION);
    });
}

fn serve_trace_request() {
    if trace::enabled() {
        TRACE_STORE.with(|store| {
            store.serve_save_request(VERSION);
        });
    }
}

fn load_start_config() -> (Config, u128) {
    let (config, seen_mtime) = load_config_and_mtime();
    if let Some(notice) = unreadable_config_notice(&config_file_path()) {
        notify_in_background(notice);
    }
    (config, seen_mtime)
}

pub fn run_ibus_service() -> i32 {
    let Some(addr) = resolve_ibus_address() else {
        eprintln!("mskey-linux: cannot locate active IBus address");
        return 1;
    };
    let c_addr = cstr(&addr);
    let mut err: *mut c_void = ptr::null_mut();
    let conn = unsafe {
        g_dbus_connection_new_for_address_sync(
            c_addr.as_ptr(),
            G_DBUS_CONNECTION_FLAGS_AUTHENTICATION_CLIENT
                | G_DBUS_CONNECTION_FLAGS_MESSAGE_BUS_CONNECTION,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut err,
        )
    };
    if conn.is_null() {
        if !err.is_null() {
            unsafe { g_error_free(err) };
        }
        eprintln!("mskey-linux: failed to connect to IBus socket {addr}");
        return 1;
    }

    unsafe { g_dbus_connection_set_exit_on_close(conn, 1) };
    let _ = ensure_gtk_init();
    let f_xml = cstr(FACTORY_XML);
    let f_node = unsafe { g_dbus_node_info_new_for_xml(f_xml.as_ptr(), ptr::null_mut()) };
    let f_name = cstr("org.freedesktop.IBus.Factory");
    let f_iface = unsafe { g_dbus_node_info_lookup_interface(f_node, f_name.as_ptr()) };

    let e_xml = cstr(ENGINE_XML);
    let e_node = unsafe { g_dbus_node_info_new_for_xml(e_xml.as_ptr(), ptr::null_mut()) };
    let e_name = cstr("org.freedesktop.IBus.Engine");
    let e_iface = unsafe { g_dbus_node_info_lookup_interface(e_node, e_name.as_ptr()) };

    sync_trace_marker();
    let (config, initial_mtime) = load_start_config();
    let mut session = IbusSession::new(config);
    session.set_us_layout(is_us_keyboard_layout());
    DAEMON.with(|d| {
        *d.borrow_mut() = Some(DaemonState {
            conn,
            engine_iface: e_iface,
            engine_seq: 0,
            contexts: ContextTable::default(),
            focus_serial: 0,
            session,
            last_mtime: initial_mtime,
        });
    });

    let vtable = GDBusInterfaceVTable {
        method_call: Some(factory_method_call),
        get_property: ptr::null(),
        set_property: ptr::null(),
        padding: [ptr::null_mut(); 8],
    };
    let path = cstr("/org/freedesktop/IBus/Factory");
    unsafe {
        g_dbus_connection_register_object(
            conn,
            path.as_ptr(),
            f_iface,
            &vtable,
            ptr::null_mut(),
            ptr::null(),
            ptr::null_mut(),
        );
        g_timeout_add(500, Some(poll_config_reload), ptr::null_mut());
    }
    // Own the bus name only after the Factory object is exported: IBus calls
    // CreateEngine as soon as the name appears, and an early request makes it
    // fail with UnknownMethod so GNOME falls back to xkb:us.
    request_ibus_name(conn);

    let ml = unsafe { g_main_loop_new(ptr::null_mut(), 0) };
    MAIN_LOOP.with(|c| c.set(ml));
    unsafe {
        g_main_loop_run(ml);
        g_main_loop_unref(ml);
        g_dbus_node_info_unref(f_node);
        g_dbus_node_info_unref(e_node);
    }
    0
}

fn request_ibus_name(conn: *mut GDBusConnection) {
    let dest = cstr("org.freedesktop.DBus");
    let path = cstr("/org/freedesktop/DBus");
    let iface = cstr("org.freedesktop.DBus");
    let meth = cstr("RequestName");
    let svc = cstr("org.freedesktop.IBus.MSKey");
    unsafe {
        let args = [g_variant_new_string(svc.as_ptr()), g_variant_new_uint32(0)];
        let params = g_variant_new_tuple(args.as_ptr(), 2);
        let res = g_dbus_connection_call_sync(
            conn,
            dest.as_ptr(),
            path.as_ptr(),
            iface.as_ptr(),
            meth.as_ptr(),
            params,
            ptr::null(),
            0,
            5000,
            ptr::null_mut(),
            ptr::null_mut(),
        );
        if !res.is_null() {
            g_variant_unref(res);
        }
    }
}

unsafe extern "C" fn poll_config_reload(_: *mut c_void) -> c_int {
    let cur = DAEMON.with(|d| {
        d.borrow()
            .as_ref()
            .map(|st| effective_config_mtime_nanos(st.session.engine.config()))
            .unwrap_or(0)
    });
    let changed = DAEMON.with(|d| {
        let mut b = d.borrow_mut();
        if let Some(st) = b.as_mut()
            && cur > 0
            && cur != st.last_mtime
        {
            let fresh = match read_saved_config() {
                Ok(Some(fresh)) => fresh,
                Ok(None) => {
                    eprintln!("mskey-linux: the configuration file is damaged, keeping the current settings");
                    st.last_mtime = cur;
                    return None;
                }
                Err(err) => {
                    if st.last_mtime != NEVER_READ {
                        eprintln!("mskey-linux: cannot read the configuration file, keeping the current settings: {err}");
                    }
                    st.last_mtime = NEVER_READ;
                    return None;
                }
            };
            let differs = fresh.to_json_pretty().ok() != st.session.engine.config().to_json_pretty().ok();
            if differs {
                st.session.update_config(fresh);
                st.last_mtime = effective_config_mtime_nanos(st.session.engine.config());
                return Some((
                    st.conn,
                    st.contexts.active().to_string(),
                    st.session.engine.config().clone(),
                ));
            }
            st.last_mtime = cur;
        }
        None
    });
    if let Some((conn, path, cfg)) = changed
        && !path.is_empty()
    {
        register_panel_properties(conn, &path, &cfg);
    }
    1
}

unsafe extern "C" fn factory_method_call(
    conn: *mut GDBusConnection,
    _sender: *const c_char,
    _object_path: *const c_char,
    _interface_name: *const c_char,
    method_name: *const c_char,
    _parameters: *mut GVariant,
    invocation: *mut GDBusMethodInvocation,
    _user_data: *mut c_void,
) {
    let method = unsafe { from_cstr(method_name) };
    if method == "CreateEngine" {
        let (path_str, e_iface) = DAEMON.with(|d| {
            let mut b = d.borrow_mut();
            let st = b.as_mut().expect("daemon state");
            st.engine_seq += 1;
            let p = format!("/org/freedesktop/IBus/Engine/{}", st.engine_seq);
            st.activate_path(&p);
            (p, st.engine_iface)
        });
        let c_path = cstr(&path_str);
        let vtable = GDBusInterfaceVTable {
            method_call: Some(engine_method_call),
            get_property: ptr::null(),
            set_property: ptr::null(),
            padding: [ptr::null_mut(); 8],
        };
        unsafe {
            g_dbus_connection_register_object(
                conn,
                c_path.as_ptr(),
                e_iface,
                &vtable,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
            );
            let opath = g_variant_new_object_path(c_path.as_ptr());
            let ret = g_variant_new_tuple(&opath, 1);
            g_dbus_method_invocation_return_value(invocation, ret);
        }
    } else if method == "Destroy" {
        let ml = MAIN_LOOP.with(|c| c.get());
        if !ml.is_null() {
            unsafe { g_main_loop_quit(ml) };
        }
    }
}

unsafe extern "C" fn engine_method_call(
    conn: *mut GDBusConnection,
    _sender: *const c_char,
    object_path: *const c_char,
    _interface_name: *const c_char,
    method_name: *const c_char,
    parameters: *mut GVariant,
    invocation: *mut GDBusMethodInvocation,
    _user_data: *mut c_void,
) {
    let method = unsafe { from_cstr(method_name) };
    let path = unsafe { from_cstr(object_path) };
    let parameters = unsafe { g_variant_ref(parameters) };
    let call = EngineCall { conn, path, method, parameters, invocation };
    if CALL_RUNNING.with(|running| running.replace(true)) {
        WAITING_CALLS.with(|calls| calls.borrow_mut().push_back(call));
        return;
    }
    call.run();
    while let Some(next) = WAITING_CALLS.with(|calls| calls.borrow_mut().pop_front()) {
        next.run();
    }
    CALL_RUNNING.with(|running| running.set(false));
}

fn read_daemon_clipboard() -> Option<String> {
    if is_wayland_session() {
        return read_clipboard_text();
    }
    if ensure_gtk_init() {
        let text = read_clipboard_gtk();
        if !text.is_empty() {
            return Some(text);
        }
    }
    read_clipboard_text()
}

fn handle_process_key(
    conn: *mut GDBusConnection,
    path: &str,
    parameters: *mut GVariant,
    invocation: *mut GDBusMethodInvocation,
) {
    let (kv, kc, st) = unsafe {
        let v0 = g_variant_get_child_value(parameters, 0);
        let v1 = g_variant_get_child_value(parameters, 1);
        let v2 = g_variant_get_child_value(parameters, 2);
        let res = (g_variant_get_uint32(v0), g_variant_get_uint32(v1), g_variant_get_uint32(v2));
        g_variant_unref(v0);
        g_variant_unref(v1);
        g_variant_unref(v2);
        res
    };
    let need_clip = DAEMON.with(|d| {
        d.borrow_mut()
            .as_mut()
            .is_some_and(|st_d| st_d.session.needs_clipboard_for_key(kv, st))
    });
    let clip_opt = if need_clip { read_daemon_clipboard() } else { None };
    let (res, esc_word) = DAEMON.with(|d| {
        let mut b = d.borrow_mut();
        let st_d = b.as_mut().expect("daemon state");
        if st_d.contexts.active() != path {
            st_d.activate_path(path);
        }
        if need_clip {
            st_d.session.set_clipboard_text(clip_opt);
        }
        let r = st_d.session.process_key(kv, kc, st);
        let esc = if kv == KEY_ESCAPE && r.handled && !st_d.session.secure_input {
            st_d.session.engine.last_word_for_dict()
        } else {
            None
        };
        (r, esc)
    });
    if let Some(w) = esc_word {
        save_last_esc_word(Some(&w));
    }
    for op in res.ops {
        apply_dbus_op(conn, path, op);
    }
    unsafe {
        let bv = g_variant_new_boolean(if res.handled { 1 } else { 0 });
        let ret = g_variant_new_tuple(&bv, 1);
        g_dbus_method_invocation_return_value(invocation, ret);
    }
    if (st & IBUS_RELEASE_MASK) == 0 {
        serve_trace_request();
    }
}

fn dispatch_non_key_method(
    conn: *mut GDBusConnection,
    path: &str,
    method: &str,
    parameters: *mut GVariant,
) {
    match method {
        "SetCapabilities" => {
            if let Some(caps) = unsafe { extract_u32_arg(parameters, 0) } {
                DAEMON.with(|d| {
                    if let Some(st) = d.borrow_mut().as_mut() {
                        st.contexts.set_capabilities(path, caps, &mut st.session);
                    }
                });
            }
        }
        "SetCursorLocation" => {
            if let Some(rect) = unsafe { extract_cursor_rect(parameters) } {
                DAEMON.with(|d| {
                    if let Some(st) = d.borrow_mut().as_mut() {
                        st.session.set_cursor_location(rect.0, rect.1, rect.2, rect.3);
                    }
                });
            }
        }
        "SetSurroundingText" => {
            if let Some((txt, cur)) = unsafe { extract_surrounding_args(parameters) } {
                let anchor = unsafe { extract_u32_arg(parameters, 2) }.unwrap_or(cur);
                DAEMON.with(|d| {
                    if let Some(st) = d.borrow_mut().as_mut() {
                        st.session.set_surrounding_text_at(txt, cur, anchor);
                    }
                });
            }
        }
        "Set" => {
            if let Some((purpose, _hints)) = unsafe { extract_content_type(parameters) } {
                DAEMON.with(|d| {
                    if let Some(st) = d.borrow_mut().as_mut() {
                        st.contexts.set_content_purpose(path, purpose, &mut st.session);
                    }
                });
            }
        }
        "FocusIn" | "FocusInId" => {
            let client = if method == "FocusInId" {
                unsafe { extract_str_arg(parameters, 1) }.unwrap_or_default()
            } else {
                String::new()
            };
            let app = detect_active_app()
                .filter(|a| !a.trim().is_empty())
                .unwrap_or(client);
            let us = is_us_keyboard_layout();
            sync_trace_marker();
            let (ops, reedit) = DAEMON.with(|d| {
                let mut b = d.borrow_mut();
                let st = b.as_mut().expect("daemon state");
                st.focus_serial += 1;
                st.activate_path(path);
                st.session.set_us_layout(us);
                let ops = st.session.focus_in(&app);
                (ops, st.session.engine.config().reedit_surrounding_word)
            });
            if reedit {
                emit_no_args(conn, path, "RequireSurroundingText");
            }
            for op in ops {
                apply_dbus_op(conn, path, op);
            }
            serve_trace_request();
        }
        "FocusOut" | "FocusOutId" | "Disable" => {
            hide_linux_caret_hud();
            if method == "Disable" {
                trace_event!("focus", "disable");
            }
            let ops = DAEMON.with(|d| {
                d.borrow_mut()
                    .as_mut()
                    .map(|s| {
                        s.focus_serial += 1;
                        s.session.focus_out()
                    })
                    .unwrap_or_default()
            });
            for op in ops {
                apply_dbus_op(conn, path, op);
            }
            serve_trace_request();
        }
        "Reset" => {
            let ops = DAEMON.with(|d| d.borrow_mut().as_mut().map(|s| s.session.reset()).unwrap_or_default());
            for op in ops {
                apply_dbus_op(conn, path, op);
            }
        }
        "Enable" => {
            let us = is_us_keyboard_layout();
            trace_event!("focus", "enable us={}", u8::from(us));
            let cfg = DAEMON.with(|d| {
                let mut b = d.borrow_mut();
                let st = b.as_mut().expect("daemon state");
                st.activate_path(path);
                st.session.set_us_layout(us);
                let saved = read_saved_config();
                let is_unread = saved.is_err();
                if let Ok(Some(fresh)) = saved {
                    st.session.update_config(fresh);
                }
                let cur = st.session.engine.config().clone();
                st.last_mtime =
                    if is_unread { NEVER_READ } else { effective_config_mtime_nanos(&cur) };
                cur
            });
            register_panel_properties(conn, path, &cfg);
            if cfg.reedit_surrounding_word {
                emit_no_args(conn, path, "RequireSurroundingText");
            }
        }
        "PropertyActivate" => {
            if let Some(name) = unsafe { extract_str_arg(parameters, 0) } {
                handle_property_activate(conn, path, &name);
            }
        }
        _ => {}
    }
}

type SwitchNotice = (bool, (i32, i32), Vec<IbusOp>);

fn handle_property_activate(conn: *mut GDBusConnection, path: &str, name: &str) {
    if name == "OpenSetup" {
        spawn_self_arg("--setup");
        return;
    }
    if name == "OpenConvert" {
        spawn_self_arg("--convert");
        return;
    }
    let updated: Option<(Config, Option<SwitchNotice>)> = DAEMON.with(|d| {
        let mut b = d.borrow_mut();
        let st = b.as_mut()?;
        let change: fn(&mut Config) = match name {
            "InputMode" => {
                let next = !st.session.engine.config().vietnamese_enabled;
                let ops = st.session.set_user_vietnamese(next);
                let cfg = st.save_change(|c| c.vietnamese_enabled = next);
                let rect = st.session.cursor_rect;
                return Some((cfg, Some((next, (rect.0, rect.1), ops))));
            }
            "Method.Telex" => |c| c.input_method = InputMethod::Telex,
            "Method.Vni" => |c| c.input_method = InputMethod::Vni,
            "Method.Viqr" => |c| c.input_method = InputMethod::Viqr,
            "Method.Simple" => |c| c.input_method = InputMethod::SimpleTelex,
            "Method.Custom" => |c| c.input_method = InputMethod::Custom,
            "Charset.Unicode" => |c| c.charset = Charset::Unicode,
            "Charset.Tcvn3" => |c| c.charset = Charset::Tcvn3,
            "Charset.Vni" => |c| c.charset = Charset::VniWindows,
            "Charset.Comp" => |c| c.charset = Charset::UnicodeComposite,
            "Mech.Preedit" => |c| c.mechanism = Mechanism::KeyboardHook,
            "Mech.Direct" => |c| c.mechanism = Mechanism::CompatibleHook,
            _ => return None,
        };
        Some((st.save_change(change), None))
    });
    if let Some((cfg, toggled)) = updated {
        register_panel_properties(conn, path, &cfg);
        if let Some((next, anchor, ops)) = toggled {
            for op in ops {
                apply_dbus_op(conn, path, op);
            }
            if cfg.beep_on_switch {
                unsafe { gdk_beep() };
            }
            if cfg.show_switch_osd {
                show_linux_switch_osd(next, Some(anchor));
            }
            if cfg.show_caret_osd {
                show_linux_caret_hud(next, Some(anchor));
            }
        }
    }
}

fn spawn_self_arg(arg: &str) {
    let exe = current_exe_path().unwrap_or_else(|| "mskey-linux".into());
    match Command::new(&exe).arg(arg).spawn() {
        Ok(mut child) => {
            let reaper = std::thread::Builder::new().spawn(move || {
                let _ = child.wait();
            });
            if let Err(err) = reaper {
                eprintln!("mskey-linux: cannot watch the {arg} window: {err}");
            }
        }
        Err(err) => eprintln!("mskey-linux: cannot start {} {arg}: {err}", exe.display()),
    }
}

fn clear_x11_caps_lock() {
    const RTLD_NOW: c_int = 2;
    const XKB_USE_CORE_KBD: u32 = 0x100;
    const LOCK_MASK: u32 = 2;
    type OpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type LockModifiers = unsafe extern "C" fn(*mut c_void, u32, u32, u32) -> c_int;
    type CloseDisplay = unsafe extern "C" fn(*mut c_void) -> c_int;
    if is_wayland_session() || std::env::var_os("DISPLAY").is_none() {
        return;
    }
    let symbol = |lib: *mut c_void, name: &str| {
        let name: CString = cstr(name);
        unsafe { dlsym(lib, name.as_ptr()) }
    };
    unsafe {
        let lib = dlopen(cstr("libX11.so.6").as_ptr(), RTLD_NOW);
        if lib.is_null() {
            return;
        }
        let open = symbol(lib, "XOpenDisplay");
        let lock = symbol(lib, "XkbLockModifiers");
        let close = symbol(lib, "XCloseDisplay");
        if open.is_null() || lock.is_null() || close.is_null() {
            return;
        }
        let open: OpenDisplay = std::mem::transmute(open);
        let lock: LockModifiers = std::mem::transmute(lock);
        let close: CloseDisplay = std::mem::transmute(close);
        let display = open(ptr::null());
        if display.is_null() {
            return;
        }
        lock(display, XKB_USE_CORE_KBD, LOCK_MASK, 0);
        close(display);
    }
}

fn daemon_cursor_anchor() -> Option<(i32, i32)> {
    DAEMON.with(|d| {
        d.borrow().as_ref().and_then(|s| {
            let (x, y, _, _) = s.session.cursor_rect;
            if x > 0 || y > 0 { Some((x, y)) } else { None }
        })
    })
}

fn schedule_selection_convert(path: &str) {
    if SELECTION_BUSY.with(|busy| busy.replace(true)) {
        return;
    }
    let focus_serial = DAEMON.with(|d| d.borrow().as_ref().map_or(0, |st| st.focus_serial));
    let job = SelectionJob {
        path: path.to_string(),
        focus_serial,
        original: None,
        watch: SelectionCopyWatch::new(None, Instant::now()),
    };
    SELECTION_JOB.with(|slot| *slot.borrow_mut() = Some(job));
    unsafe { g_timeout_add(SELECTION_START_MS, Some(begin_selection_copy), ptr::null_mut()) };
}

fn selection_target_app(job: &SelectionJob) -> Option<String> {
    DAEMON.with(|d| {
        d.borrow()
            .as_ref()
            .filter(|st| st.focus_serial == job.focus_serial && st.contexts.active() == job.path)
            .map(|st| st.session.active_app.clone())
    })
}

unsafe extern "C" fn begin_selection_copy(_: *mut c_void) -> c_int {
    let job = SELECTION_JOB.with(|slot| slot.borrow_mut().take());
    let target = job.and_then(|job| selection_target_app(&job).map(|app| (job, app)));
    let Some((mut job, active_app)) = target else {
        SELECTION_BUSY.with(|busy| busy.set(false));
        return 0;
    };
    if let Some(reason) = clipboard_replace_refusal() {
        trace_event!("key", "convert-selection -> clipboard kept");
        notify_in_background(reason.to_string());
        SELECTION_BUSY.with(|busy| busy.set(false));
        return 0;
    }
    job.original = read_daemon_clipboard();
    let marked = job.original.is_some()
        && write_clipboard_text(SELECTION_SENTINEL)
        && read_daemon_clipboard().as_deref() == Some(SELECTION_SENTINEL);
    let before_copy =
        if marked { Some(SELECTION_SENTINEL.to_string()) } else { job.original.clone() };
    trigger_copy_keystroke(is_terminal_app(&active_app));
    job.watch = SelectionCopyWatch::new(before_copy, Instant::now());
    SELECTION_JOB.with(|slot| *slot.borrow_mut() = Some(job));
    unsafe { g_timeout_add(SELECTION_POLL_MS, Some(poll_selection_copy), ptr::null_mut()) };
    0
}

unsafe extern "C" fn poll_selection_copy(_: *mut c_void) -> c_int {
    let Some(watch) = SELECTION_JOB.with(|slot| slot.borrow().as_ref().map(|job| job.watch.clone())) else {
        SELECTION_BUSY.with(|busy| busy.set(false));
        return 0;
    };
    let outcome = watch.check(read_daemon_clipboard(), Instant::now());
    if outcome == SelectionCopy::Waiting {
        return 1;
    }
    if let Some(job) = SELECTION_JOB.with(|slot| slot.borrow_mut().take()) {
        finish_selection_convert(job, outcome);
    } else {
        SELECTION_BUSY.with(|busy| busy.set(false));
    }
    0
}

fn restore_clipboard(original: Option<&str>) {
    if let Some(original) = original
        && !write_clipboard_text(original)
    {
        eprintln!("mskey-linux: cannot restore the clipboard after reading the selection");
    }
}

unsafe extern "C" fn restore_after_selection_paste(_: *mut c_void) -> c_int {
    let original = SELECTION_RESTORE.with(|slot| slot.borrow_mut().take());
    restore_clipboard(original.as_deref());
    SELECTION_BUSY.with(|busy| busy.set(false));
    0
}

fn finish_selection_convert(job: SelectionJob, outcome: SelectionCopy) {
    let target = selection_target_app(&job);
    if outcome == SelectionCopy::NothingCopied {
        trace_event!("key", "convert-selection -> nothing copied");
    } else if target.is_none() {
        trace_event!("key", "convert-selection -> focus changed");
    }
    let (configured_shift_insert, delay_ms) = DAEMON.with(|d| {
        d.borrow().as_ref().map_or((false, 0), |st| {
            let cfg = st.session.engine.config();
            (cfg.paste_via_shift_insert, cfg.send_delay_ms as u32)
        })
    });
    let shift_insert = configured_shift_insert || target.as_deref().is_some_and(is_terminal_app);
    match plan_selection_paste(&outcome, target.is_some(), is_wayland_session()) {
        SelectionPaste::RestoreOnly => restore_clipboard(job.original.as_deref()),
        SelectionPaste::RestoreThenPaste(converted) => {
            restore_clipboard(job.original.as_deref());
            if !apply_clipboard_paste_linux(&converted, shift_insert, delay_ms) {
                eprintln!("mskey-linux: cannot paste the converted selection");
            }
        }
        SelectionPaste::PasteThenRestore(converted) => {
            if !write_clipboard_text(&converted) {
                eprintln!("mskey-linux: cannot put the converted selection on the clipboard");
            } else if !apply_clipboard_paste_linux(&converted, shift_insert, delay_ms) {
                eprintln!("mskey-linux: cannot paste the converted selection");
            } else {
                SELECTION_RESTORE.with(|slot| *slot.borrow_mut() = job.original);
                let wait = SELECTION_RESTORE_MS + delay_ms.min(500);
                unsafe { g_timeout_add(wait, Some(restore_after_selection_paste), ptr::null_mut()) };
                return;
            }
            restore_clipboard(job.original.as_deref());
        }
    }
    SELECTION_BUSY.with(|busy| busy.set(false));
}

fn apply_dbus_op(conn: *mut GDBusConnection, path: &str, op: IbusOp) {
    match op {
        IbusOp::UpdatePreedit(text) => emit_preedit(conn, path, &text),
        IbusOp::HidePreedit => emit_no_args(conn, path, "HidePreeditText"),
        IbusOp::CommitText(text) => emit_commit_text(conn, path, &text),
        IbusOp::DeleteSurrounding(offset, len) => emit_delete_surrounding(conn, path, offset, len),
        IbusOp::ForwardKey(kv, kc, st) => {
            for (keyval, keycode, state) in forwarded_key_events(kv, kc, st) {
                emit_forward_key(conn, path, keyval, keycode, state);
            }
        }
        IbusOp::ReleaseCapsLock => clear_x11_caps_lock(),
        IbusOp::SyncProperties => {
            if let Some(cfg) = DAEMON.with(|d| {
                d.borrow_mut().as_mut().map(|s| {
                    let enabled = s.session.engine.config().vietnamese_enabled;
                    s.save_change(|c| c.vietnamese_enabled = enabled)
                })
            }) {
                register_panel_properties(conn, path, &cfg);
            }
        }
        IbusOp::TriggerClipboardConvert => spawn_self_arg("--convert"),
        IbusOp::TriggerSelectionConvert => schedule_selection_convert(path),
        IbusOp::Beep => unsafe { gdk_beep() },
        IbusOp::ShowOsd(vi) => show_linux_switch_osd(vi, daemon_cursor_anchor()),
        IbusOp::ShowCaretHud(vi) => show_linux_caret_hud(vi, daemon_cursor_anchor()),
        IbusOp::Delay(ms) => std::thread::sleep(Duration::from_millis(ms as u64)),
        IbusOp::PasteViaClipboard(text, shift_insert) => {
            let delay = DAEMON.with(|d| {
                d.borrow()
                    .as_ref()
                    .map(|s| s.session.engine.config().send_delay_ms as u32)
                    .unwrap_or(0)
            });
            let is_sent = try_clipboard_paste_linux(&text, shift_insert, delay);
            if !is_sent {
                emit_commit_text(conn, path, &text);
            }
            DAEMON.with(|d| {
                if let Some(st) = d.borrow_mut().as_mut() {
                    if is_sent {
                        st.session.paste_sent(delay);
                    } else {
                        st.session.cancel_paste_echo();
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    const SANDBOX: &str = "MSKEY_TEST_DAEMON_SANDBOX";

    fn wait_for_text(path: &Path) -> String {
        for _ in 0..200 {
            match fs::read_to_string(path) {
                Ok(text) if text.ends_with('\n') => return text,
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        panic!("{} was never written", path.display());
    }

    fn start_copy() -> bool {
        schedule_selection_convert("/engine/1");
        assert!(SELECTION_BUSY.get());
        unsafe { begin_selection_copy(ptr::null_mut()) };
        SELECTION_BUSY.get()
    }

    fn check_daemon_with_fake_tools(dir: &Path) {
        let (notice, calls) = (dir.join("notice"), dir.join("calls"));
        let config_path = config_file_path();
        assert!(config_path.starts_with(dir));
        fs::create_dir_all(&config_path).unwrap();
        let (config, last_mtime) = load_start_config();
        assert_eq!(config, Config::default());
        assert_eq!(last_mtime, NEVER_READ);
        assert!(wait_for_text(&notice).contains(&config_path.display().to_string()));
        fs::remove_file(&notice).unwrap();

        let mut session = IbusSession::new(config);
        let mut contexts = ContextTable::default();
        contexts.activate("/engine/1", &mut session);
        let mut state = DaemonState {
            conn: ptr::null_mut(),
            engine_iface: ptr::null_mut(),
            engine_seq: 1,
            contexts,
            focus_serial: 0,
            session,
            last_mtime,
        };
        assert!(!state.save_change(|c| c.vietnamese_enabled = false).vietnamese_enabled);
        assert_eq!(state.last_mtime, NEVER_READ);
        assert!(config_path.is_dir());
        fs::remove_dir(&config_path).unwrap();
        fs::write(&config_path, "{\"charset\":").unwrap();
        assert_eq!(load_start_config().0, Config::default());
        let damaged = wait_for_text(&notice);
        assert!(damaged.contains("bị hỏng") && damaged.contains(".unreadable-"), "{damaged}");
        fs::remove_file(&notice).unwrap();
        fs::remove_file(&config_path).unwrap();
        load_start_config();

        DAEMON.set(Some(state));
        let (clip, image) = (dir.join("clipboard"), dir.join("image"));
        fs::write(&clip, "ảnh").unwrap();
        fs::write(&image, "").unwrap();
        assert!(!start_copy());
        assert!(wait_for_text(&notice).contains("không phải văn bản"));
        assert!(!calls.exists());
        assert_eq!(fs::read_to_string(&clip).unwrap(), "ảnh");

        fs::remove_file(&notice).unwrap();
        fs::write(&image, "text/plain\n").unwrap();
        assert!(!start_copy());
        assert!(wait_for_text(&notice).contains("ô bảng tính"));
        assert!(!calls.exists());

        fs::remove_file(&image).unwrap();
        fs::write(&clip, "chữ").unwrap();
        assert!(start_copy());
        assert_eq!(fs::read_to_string(&calls).unwrap(), "wl-copy\nwtype\n");
    }

    #[test]
    fn x11_without_a_gtk_display_refuses_before_touching_the_clipboard() {
        const NO_DISPLAY: &str = "MSKEY_TEST_NO_GTK_DISPLAY";
        if std::env::var_os(NO_DISPLAY).is_some() {
            assert!(!ensure_gtk_init());
            assert!(!apply_clipboard_paste_linux("chữ", false, 0));
            assert!(clipboard_replace_refusal().is_some_and(|text| text.contains("Không đọc được clipboard")));
            return;
        }
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["x11_without_a_gtk_display_refuses_before_touching_the_clipboard", "--nocapture"])
            .env(NO_DISPLAY, "1")
            .env("GDK_BACKEND", "x11")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && log.contains("1 passed"), "{log}");
    }

    #[test]
    fn an_unreadable_config_and_a_copied_picture_are_kept_and_reported() {
        if let Some(dir) = std::env::var_os(SANDBOX) {
            check_daemon_with_fake_tools(Path::new(&dir));
            return;
        }
        let dir = std::env::temp_dir().join(format!("mskey-daemon-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let paste = "if [ \"$1\" = --list-types ]; then\n\
                     [ -e \"$DIR/image\" ] && cat \"$DIR/image\" && echo image/png && exit 0\n\
                     echo text/plain; exit 0\nfi\ncat \"$DIR/clipboard\"\n";
        for (tool, body) in [
            ("wl-paste", paste),
            ("wl-copy", "echo wl-copy >> \"$DIR/calls\"; cat > \"$DIR/clipboard\"\n"),
            ("wtype", "echo wtype >> \"$DIR/calls\"\n"),
            ("xdotool", "echo xdotool >> \"$DIR/calls\"\n"),
            ("notify-send", "echo \"$*\" >> \"$DIR/notice\"\n"),
        ] {
            let path = dir.join(tool);
            fs::write(&path, format!("#!/bin/sh\nDIR='{}'\n{body}", dir.display())).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["an_unreadable_config_and_a_copied_picture_are_kept_and_reported", "--nocapture"])
            .env(SANDBOX, &dir)
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("WAYLAND_DISPLAY", "mskey-test-no-such-display")
            .env_remove("DISPLAY")
            .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
            .output()
            .unwrap();
        let _ = fs::remove_dir_all(&dir);
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success() && log.contains("1 passed"), "{log}");
    }
}
