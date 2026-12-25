use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use mskey_core::{Config, Mechanism, trace};
use mskey_linux::ibus_logic::{IBUS_CAP_PREEDIT_TEXT, IBUS_CAP_SURROUNDING_TEXT, IbusSession};
use mskey_linux::ibus_trace::{
    IBUS_INPUT_PURPOSE_PASSWORD, IBUS_INPUT_PURPOSE_PIN, is_secure_purpose,
};
use mskey_linux::keyval::{IBUS_RELEASE_MASK, IBUS_SHIFT_MASK, KEY_BACKSPACE};
use mskey_linux::trace_store::{TraceStore, clock_strings, run_trace_cli};

static TRACE_LOCK: Mutex<()> = Mutex::new(());

struct TraceSession {
    _lock: MutexGuard<'static, ()>,
}

impl TraceSession {
    fn begin() -> Self {
        let lock = TRACE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        trace::set_enabled(false);
        Self { _lock: lock }
    }
}

impl Drop for TraceSession {
    fn drop(&mut self) {
        trace::set_enabled(false);
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("mskey_trace_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rendered() -> String {
    trace::render("9.9.9", "linux", "now").expect("tracing is on")
}

fn events(text: &str) -> Vec<(String, String)> {
    text.lines()
        .skip_while(|line| !line.is_empty())
        .skip(1)
        .map(|line| {
            let mut parts = line.trim_start().splitn(2, ' ');
            let _time = parts.next().unwrap_or("");
            let rest = parts.next().unwrap_or("");
            let mut fields = rest.splitn(2, ' ');
            let kind = fields.next().unwrap_or("").to_string();
            let detail = fields.next().unwrap_or("").trim_start().to_string();
            (kind, detail)
        })
        .collect()
}

fn has_event(list: &[(String, String)], kind: &str, needle: &str) -> bool {
    list.iter().any(|(k, detail)| k == kind && detail.contains(needle))
}

fn run_cli(action: Option<&str>, store: &TraceStore, wait: Duration) -> (i32, String, String) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = run_trace_cli(action, store, &mut out, &mut err, wait);
    (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

fn preedit_session() -> IbusSession {
    let mut sess = IbusSession::new(Config::default());
    sess.set_capabilities(IBUS_CAP_PREEDIT_TEXT);
    sess
}

fn direct_session() -> IbusSession {
    let cfg = Config {
        mechanism: Mechanism::CompatibleHook,
        reedit_surrounding_word: true,
        send_delay_ms: 0,
        ..Config::default()
    };
    let mut sess = IbusSession::new(cfg);
    sess.set_capabilities(IBUS_CAP_SURROUNDING_TEXT);
    sess
}

#[test]
fn marker_round_trip_through_the_command_line() {
    let dir = TempDir::new("marker");
    let store = TraceStore::new(&dir.0);
    assert!(!store.marker_exists());

    let (code, out, _) = run_cli(Some("status"), &store, Duration::ZERO);
    assert_eq!(code, 0);
    assert!(out.contains("typing trace is off"), "{out}");
    assert!(out.contains("no trace files"), "{out}");

    let (code, out, err) = run_cli(Some("on"), &store, Duration::ZERO);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.lines().count(), 1);
    assert!(out.contains("next text field gets focus"), "{out}");
    assert!(store.marker_exists());
    assert_eq!(store.marker_path(), dir.0.join("trace-enabled"));

    let (code, out, _) = run_cli(Some("status"), &store, Duration::ZERO);
    assert_eq!(code, 0);
    assert!(out.contains("typing trace is on"), "{out}");

    let (code, out, err) = run_cli(Some("save"), &store, Duration::ZERO);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("next key press in an app using MS Key"), "{out}");
    assert!(store.request_exists());
    assert_eq!(store.request_path(), dir.0.join("trace-save-request"));
    let (_, out, _) = run_cli(Some("status"), &store, Duration::ZERO);
    assert!(out.contains("save request is waiting"), "{out}");

    let (code, out, err) = run_cli(Some("off"), &store, Duration::ZERO);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.lines().count(), 1);
    assert!(!store.marker_exists());
    assert!(!store.request_exists());

    let (code, out, err) = run_cli(Some("save"), &store, Duration::ZERO);
    assert_eq!(code, 1);
    assert!(out.is_empty());
    assert!(err.contains("--trace on"), "{err}");
    assert!(!store.request_exists());

    for action in [None, Some("bogus"), Some("")] {
        let (code, out, err) = run_cli(action, &store, Duration::ZERO);
        assert_eq!(code, 2);
        assert!(out.is_empty());
        assert!(err.contains("usage: mskey-linux --trace on|off|status|save"), "{err}");
    }
    assert!(store.trace_files().is_empty());
}

#[test]
fn save_request_writes_exactly_one_private_file() {
    let _trace = TraceSession::begin();
    let dir = TempDir::new("save");
    let store = TraceStore::new(&dir.0);
    store.set_marker(true).unwrap();
    assert!(store.sync_enabled("9.9.9"));
    assert!(trace::enabled());
    assert!(store.sync_enabled("9.9.9"));

    let mut sess = preedit_session();
    for ch in "chaof ".chars() {
        let _ = sess.process_key(ch as u32, 0, 0);
    }
    assert!(store.serve_save_request("9.9.9").is_none());
    assert!(store.trace_files().is_empty());

    store.request_save().unwrap();
    let saved = store.serve_save_request("9.9.9").expect("trace file");
    assert!(!store.request_exists());
    assert_eq!(store.trace_files(), vec![saved.clone()]);
    assert_eq!(store.newest_trace(), Some(saved.clone()));
    assert_eq!(saved.parent(), Some(store.traces_dir()));
    assert_eq!(store.traces_dir(), dir.0.join("traces"));

    let name = saved.file_name().unwrap().to_str().unwrap();
    let stamp = name.strip_prefix("mskey-trace-").and_then(|rest| rest.strip_suffix(".txt")).unwrap();
    assert_eq!(stamp.len(), 15, "{name}");
    assert!(
        stamp.char_indices().all(|(index, ch)| if index == 8 { ch == '-' } else { ch.is_ascii_digit() }),
        "{name}"
    );

    let body = fs::read_to_string(&saved).unwrap();
    assert!(body.starts_with("MS Key typing trace\napp: MS Key 9.9.9 (linux)\nsaved: "), "{body}");
    let list = events(&body);
    assert!(has_event(&list, "on", "ver=9.9.9 plat=linux"), "{body}");
    assert!(has_event(&list, "key", "kv=63 ch=\"c\""), "{body}");
    assert!(has_event(&list, "out", "commit=\"chào \""), "{body}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&saved).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(store.traces_dir()).unwrap().permissions().mode() & 0o777, 0o700);
    }

    assert!(store.serve_save_request("9.9.9").is_none());
    assert_eq!(store.trace_files().len(), 1);

    store.set_marker(false).unwrap();
    assert!(!store.sync_enabled("9.9.9"));
    assert!(!trace::enabled());
    assert!(trace::render("9.9.9", "linux", "now").is_none());
}

#[test]
fn nothing_is_written_while_tracing_is_off() {
    let _trace = TraceSession::begin();
    let dir = TempDir::new("off");
    let store = TraceStore::new(&dir.0);
    assert!(!store.sync_enabled("9.9.9"));

    let mut sess = preedit_session();
    for ch in "vieejt ".chars() {
        let _ = sess.process_key(ch as u32, 0, 0);
    }
    store.request_save().unwrap();
    assert!(store.serve_save_request("9.9.9").is_none());
    assert!(store.save("9.9.9").unwrap().is_none());
    assert!(store.request_exists());
    assert!(!store.traces_dir().exists());
    assert!(store.trace_files().is_empty());
    assert!(store.newest_trace().is_none());
}

#[test]
fn command_line_save_reports_the_file_the_engine_wrote() {
    let _trace = TraceSession::begin();
    let dir = TempDir::new("cli_save");
    let store = TraceStore::new(&dir.0);
    store.set_marker(true).unwrap();
    assert!(store.sync_enabled("9.9.9"));
    let mut sess = preedit_session();
    let _ = sess.process_key('a' as u32, 30, 0);

    let engine_dir = dir.0.clone();
    let engine = thread::spawn(move || {
        let engine_store = TraceStore::new(&engine_dir);
        for _ in 0..200 {
            if let Some(path) = engine_store.serve_save_request("9.9.9") {
                return Some(path);
            }
            thread::sleep(Duration::from_millis(10));
        }
        None
    });
    let (code, out, err) = run_cli(Some("save"), &store, Duration::from_secs(5));
    let written = engine.join().unwrap().expect("engine served the request");
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("typing trace saved to"), "{out}");
    assert!(out.contains(written.to_str().unwrap()), "{out}");
    assert!(!store.request_exists());
    assert_eq!(store.trace_files(), vec![written]);
}

#[test]
fn typing_a_word_records_keys_engine_steps_and_output() {
    let _trace = TraceSession::begin();
    let mut sess = preedit_session();
    let _ = sess.process_key('x' as u32, 0, 0);
    assert!(trace::render("9.9.9", "linux", "now").is_none());

    trace::set_enabled(true);
    sess.focus_in("Firefox");
    for ch in "vieejt".chars() {
        let pressed = sess.process_key(ch as u32, 0, 0);
        assert!(pressed.handled);
        let released = sess.process_key(ch as u32, 0, IBUS_RELEASE_MASK);
        assert!(!released.handled);
    }
    let _ = sess.process_key(' ' as u32, 57, 0);
    let _ = sess.process_key('A' as u32, 30, IBUS_SHIFT_MASK);
    sess.focus_out();

    let text = rendered();
    let list = events(&text);
    assert!(has_event(&list, "focus", "in vi=1 app=\"firefox\""), "{text}");
    assert!(has_event(&list, "key", "kv=76 ch=\"v\" kc=0 dn st=0 mods=- inj=0 vi=1 -> eat"), "{text}");
    assert!(has_event(&list, "key", "kv=76 ch=\"v\" kc=0 up st=40000000 mods=- inj=0 vi=1 -> pass"), "{text}");
    assert!(has_event(&list, "key", "kv=20 ch=\" \" kc=57 dn"), "{text}");
    assert!(has_event(&list, "key", "kv=41 ch=\"A\" kc=30 dn st=1 mods=S"), "{text}");
    assert!(has_event(&list, "eng", "op=key"), "{text}");
    assert!(has_event(&list, "eng", "->\"việt\""), "{text}");
    assert!(has_event(&list, "out", "mode=preedit pre=\"việt\""), "{text}");
    assert!(has_event(&list, "out", "hide=1 commit=\"việt \""), "{text}");
    assert!(has_event(&list, "focus", "out"), "{text}");
    assert!(list.iter().all(|(_, detail)| detail.len() <= trace::DETAIL_BYTES), "{text}");

    let keys: Vec<&str> = list
        .iter()
        .filter(|(kind, detail)| kind == "key" && detail.contains(" dn "))
        .filter_map(|(_, detail)| detail.split("ch=\"").nth(1))
        .filter_map(|rest| rest.split('"').next())
        .collect();
    assert_eq!(keys.concat(), "vieejt A");
}

#[test]
fn password_fields_record_hidden_keys_only() {
    let _trace = TraceSession::begin();
    assert!(is_secure_purpose(IBUS_INPUT_PURPOSE_PASSWORD));
    assert!(is_secure_purpose(IBUS_INPUT_PURPOSE_PIN));
    assert!(!is_secure_purpose(0));

    trace::set_enabled(true);
    for purpose in [IBUS_INPUT_PURPOSE_PASSWORD, IBUS_INPUT_PURPOSE_PIN] {
        let mut sess = preedit_session();
        sess.set_capabilities(IBUS_CAP_PREEDIT_TEXT | IBUS_CAP_SURROUNDING_TEXT);
        sess.set_content_purpose(purpose);
        assert!(sess.secure_input);
        for ch in "hunters2".chars() {
            let _ = sess.process_key(ch as u32, 0, 0);
            let _ = sess.process_key(ch as u32, 0, IBUS_RELEASE_MASK);
        }
        sess.set_surrounding_text("hunters2".to_string(), 8);
        let _ = sess.process_key(KEY_BACKSPACE, 14, 0);
        let _ = sess.reset();
        let _ = sess.focus_out();
    }

    let text = rendered();
    let list = events(&text);
    assert!(has_event(&list, "focus", "purpose=8 secure=1"), "{text}");
    assert!(has_event(&list, "focus", "purpose=9 secure=1"), "{text}");
    assert!(has_event(&list, "key", "key=hidden dn -> "), "{text}");
    assert!(has_event(&list, "key", "key=hidden up -> "), "{text}");
    assert!(has_event(&list, "sur", "text=hidden"), "{text}");
    assert!(list.iter().all(|(kind, _)| kind != "eng" && kind != "out"), "{text}");
    assert!(
        list.iter().filter(|(kind, _)| kind == "key").all(|(_, detail)| detail.starts_with(trace::HIDDEN_KEY)),
        "{text}"
    );
    let body: String = list.iter().map(|(_, detail)| detail.as_str()).collect::<Vec<_>>().join("\n");
    for leaked in ["hunter", "húnter", "kv=", "ch=", "w=", "tail="] {
        assert!(!body.contains(leaked), "{leaked}: {text}");
    }

    let mut sess = preedit_session();
    sess.set_content_purpose(IBUS_INPUT_PURPOSE_PASSWORD);
    sess.set_content_purpose(0);
    assert!(!sess.secure_input);
    let _ = sess.process_key('a' as u32, 30, 0);
    let list = events(&rendered());
    assert!(has_event(&list, "focus", "purpose=0 secure=0"));
    assert!(has_event(&list, "key", "kv=61 ch=\"a\" kc=30 dn"));
}

#[test]
fn surrounding_reports_and_resets_record_their_decisions() {
    let _trace = TraceSession::begin();
    trace::set_enabled(true);
    let mut sess = direct_session();

    sess.set_surrounding_text_at("xin chao to".to_string(), 11, 8);
    assert_eq!(sess.engine.current_word(), "");
    sess.set_surrounding_text("xin chao to".to_string(), 11);
    assert_eq!(sess.engine.current_word(), "to");
    sess.set_surrounding_text("xin chao to".to_string(), 11);

    let typed = sess.process_key('i' as u32, 0, 0);
    sess.set_surrounding_text("stale".to_string(), 5);
    sess.focus_in("firefox");
    for ch in "ddaay".chars() {
        let _ = sess.process_key(ch as u32, 0, 0);
    }
    let _ = sess.process_key(KEY_BACKSPACE, 14, 0);
    assert!(sess.reset().is_empty());
    let _ = sess.focus_out();
    let _ = sess.reset();

    let text = rendered();
    let list = events(&text);
    assert!(has_event(&list, "sur", "cur=11 anc=8 sup=0 -> selection"), "{text}");
    assert!(has_event(&list, "sur", "cur=11 anc=11 sup=0 -> hydrate w=\"to\" tail=\"xin chao to\""), "{text}");
    assert!(has_event(&list, "sur", "cur=11 anc=11 sup=0 -> same w=\"to\" tail=\"xin chao to\""), "{text}");
    assert!(has_event(&list, "reset", "src=ibus -> ignored why=bs-echo"), "{text}");
    assert!(has_event(&list, "reset", "src=ibus -> honoured"), "{text}");
    assert!(has_event(&list, "eng", "op=key"), "{text}");
    if typed.handled {
        assert!(has_event(&list, "out", "mode=direct"), "{text}");
    }
    assert!(has_event(&list, "sur", "tail=\"stale\""), "{text}");
    assert!(has_event(&list, "out", "mode=direct zwsp=1 bs=1 del=1 commit=\"đ\""), "{text}");

    let mut preedit = preedit_session();
    preedit.set_capabilities(IBUS_CAP_PREEDIT_TEXT | IBUS_CAP_SURROUNDING_TEXT);
    let _ = preedit.process_key('a' as u32, 0, 0);
    preedit.set_surrounding_text("x".to_string(), 1);
    let _ = preedit.reset();
    let list = events(&rendered());
    assert!(has_event(&list, "sur", "-> ignored-preedit"));
    assert!(has_event(&list, "reset", "src=ibus -> honoured w=\"a\""));
    assert!(has_event(&list, "out", "mode=preedit commit=\"a\""));
}

#[test]
fn clock_strings_use_local_time_with_the_utc_offset() {
    assert_eq!(
        clock_strings(1_700_000_000, 25_200),
        ("2023-11-15 05:13:20 +07:00".to_string(), "20231115-051320".to_string())
    );
    assert_eq!(
        clock_strings(1_700_000_000, -16_200),
        ("2023-11-14 17:43:20 -04:30".to_string(), "20231114-174320".to_string())
    );
    assert_eq!(
        clock_strings(0, 0),
        ("1970-01-01 00:00:00 +00:00".to_string(), "19700101-000000".to_string())
    );
    assert_eq!(
        clock_strings(1_709_208_000, 0),
        ("2024-02-29 12:00:00 +00:00".to_string(), "20240229-120000".to_string())
    );
    assert_eq!(
        clock_strings(1_735_689_599, 1),
        ("2025-01-01 00:00:00 +00:00".to_string(), "20250101-000000".to_string())
    );
}
