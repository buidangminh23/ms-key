use std::fmt::{self, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

pub const CAPACITY: usize = 1024;
pub const DETAIL_BYTES: usize = 120;
pub const MARKER_FILE: &str = "trace-enabled";
pub const TRACE_DIR: &str = "traces";
pub const SAVE_REQUEST_FILE: &str = "trace-save-request";
pub const HIDDEN_KEY: &str = "key=hidden";

static ENABLED: AtomicBool = AtomicBool::new(false);
static RING: Mutex<Option<Ring>> = Mutex::new(None);

#[derive(Clone, Copy)]
struct Event {
    micros: u64,
    kind: &'static str,
    len: u8,
    detail: [u8; DETAIL_BYTES],
}

struct Detail {
    len: usize,
    bytes: [u8; DETAIL_BYTES],
}

impl Write for Detail {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for ch in s.chars() {
            let mut utf8 = [0u8; 4];
            let encoded = ch.encode_utf8(&mut utf8).as_bytes();
            if self.len + encoded.len() > DETAIL_BYTES {
                return Err(fmt::Error);
            }
            self.bytes[self.len..self.len + encoded.len()].copy_from_slice(encoded);
            self.len += encoded.len();
        }
        Ok(())
    }
}

pub struct Ring {
    origin: Instant,
    events: Vec<Event>,
    next: usize,
    overwritten: u64,
}

impl Default for Ring {
    fn default() -> Self {
        Self::new()
    }
}

impl Ring {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
            events: Vec::with_capacity(CAPACITY),
            next: 0,
            overwritten: 0,
        }
    }

    pub fn push(&mut self, kind: &'static str, args: fmt::Arguments<'_>) {
        let micros = self.origin.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
        self.push_at(micros, kind, args);
    }

    pub fn push_at(&mut self, micros: u64, kind: &'static str, args: fmt::Arguments<'_>) {
        let mut detail = Detail { len: 0, bytes: [0; DETAIL_BYTES] };
        let _ = detail.write_fmt(args);
        let event = Event { micros, kind, len: detail.len as u8, detail: detail.bytes };
        if self.events.len() < CAPACITY {
            self.events.push(event);
        } else {
            self.events[self.next] = event;
            self.overwritten += 1;
        }
        self.next = (self.next + 1) % CAPACITY;
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn render(&self, version: &str, platform: &str, saved_at: &str) -> String {
        let mut out = String::with_capacity(256 + self.events.len() * 64);
        let _ = writeln!(out, "MS Key typing trace");
        let _ = writeln!(out, "app: MS Key {version} ({platform})");
        let _ = writeln!(out, "saved: {saved_at}");
        let _ = writeln!(
            out,
            "events: {} (oldest first; {} older events were overwritten)",
            self.events.len(),
            self.overwritten
        );
        let _ = writeln!(
            out,
            "note: this file lists recent key presses, including the letters typed. It was written because \"save typing trace\" was chosen and it is not sent anywhere."
        );
        let _ = writeln!(out);
        let start = if self.events.len() < CAPACITY { 0 } else { self.next };
        for offset in 0..self.events.len() {
            let event = &self.events[(start + offset) % self.events.len()];
            let detail = std::str::from_utf8(&event.detail[..usize::from(event.len)]).unwrap_or("");
            let _ = writeln!(
                out,
                "{:>6}.{:06} {:<5} {}",
                event.micros / 1_000_000,
                event.micros % 1_000_000,
                event.kind,
                detail
            );
        }
        out
    }
}

pub struct Escaped<'a>(pub &'a str);

impl fmt::Display for Escaped<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_char('"')?;
        for ch in self.0.chars() {
            match ch {
                '"' => f.write_str("\\\"")?,
                '\\' => f.write_str("\\\\")?,
                '\n' => f.write_str("\\n")?,
                '\r' => f.write_str("\\r")?,
                '\t' => f.write_str("\\t")?,
                c if c.is_control() => write!(f, "\\u{{{:x}}}", c as u32)?,
                c => f.write_char(c)?,
            }
        }
        f.write_char('"')
    }
}

pub fn esc(text: &str) -> Escaped<'_> {
    Escaped(text)
}

pub fn tail(text: &str, max_chars: usize) -> &str {
    match text.char_indices().rev().nth(max_chars.saturating_sub(1)) {
        Some((index, _)) if max_chars > 0 => &text[index..],
        Some(_) => "",
        None => text,
    }
}

#[inline]
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    let mut ring = RING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if on {
        if ring.is_none() {
            *ring = Some(Ring::new());
        }
    } else {
        *ring = None;
    }
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn record(kind: &'static str, args: fmt::Arguments<'_>) {
    if !enabled() {
        return;
    }
    let mut ring = RING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(ring) = ring.as_mut() {
        ring.push(kind, args);
    }
}

pub fn render(version: &str, platform: &str, saved_at: &str) -> Option<String> {
    let ring = RING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    ring.as_ref().map(|ring| ring.render(version, platform, saved_at))
}

pub fn file_name(stamp: &str) -> String {
    let safe: String = stamp.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    format!("mskey-trace-{safe}.txt")
}

#[macro_export]
macro_rules! trace_event {
    ($kind:expr, $($arg:tt)*) => {
        if $crate::trace::enabled() {
            $crate::trace::record($kind, format_args!($($arg)*));
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_the_newest_events_in_order() {
        let mut ring = Ring::new();
        for index in 0..(CAPACITY as u64 + 3) {
            ring.push_at(index, "key", format_args!("n={index}"));
        }
        assert_eq!(ring.len(), CAPACITY);
        let text = ring.render("1.2.3", "test", "now");
        let lines: Vec<&str> = text.lines().skip_while(|line| !line.is_empty()).skip(1).collect();
        assert_eq!(lines.len(), CAPACITY);
        assert!(lines[0].ends_with("n=3"), "{}", lines[0]);
        assert!(lines[CAPACITY - 1].ends_with(&format!("n={}", CAPACITY + 2)));
        assert!(text.contains("3 older events were overwritten"));
        assert!(text.starts_with("MS Key typing trace\napp: MS Key 1.2.3 (test)\nsaved: now\n"));
    }

    #[test]
    fn detail_is_cut_on_a_character_boundary() {
        let mut ring = Ring::new();
        let long = "ữ".repeat(DETAIL_BYTES);
        ring.push_at(1_500_000, "out", format_args!("{long}"));
        let text = ring.render("v", "p", "t");
        let line = text.lines().last().unwrap();
        assert!(line.starts_with("     1.500000 out   "));
        let detail = line.rsplit(' ').next().unwrap();
        assert_eq!(detail.chars().count(), DETAIL_BYTES / "ữ".len());
        assert!(detail.chars().all(|c| c == 'ữ'));
    }

    #[test]
    fn escaped_text_stays_on_one_line() {
        assert_eq!(esc("a\"b\\c\n\t\r\u{8}").to_string(), "\"a\\\"b\\\\c\\n\\t\\r\\u{8}\"");
        assert_eq!(esc("không").to_string(), "\"không\"");
    }

    #[test]
    fn tail_returns_the_last_characters() {
        assert_eq!(tail("người", 3), "ười");
        assert_eq!(tail("ab", 5), "ab");
        assert_eq!(tail("ab", 0), "");
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_name("20261209-101112"), "mskey-trace-20261209-101112.txt");
        assert_eq!(file_name("../x:y"), "mskey-trace-xy.txt");
    }

    #[test]
    fn global_trace_records_only_while_enabled() {
        set_enabled(false);
        crate::trace_event!("key", "ignored");
        assert!(render("v", "p", "t").is_none());
        set_enabled(true);
        crate::trace_event!("key", "vk={:02X}", 0x4B);
        let text = render("v", "p", "t").unwrap();
        assert!(text.lines().last().unwrap().ends_with("key   vk=4B"));
        set_enabled(false);
        assert!(render("v", "p", "t").is_none());
        assert!(!enabled());
    }
}
