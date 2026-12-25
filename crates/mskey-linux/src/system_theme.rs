use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::thread;

use crate::config_store::detect_system_dark_mode;

const UNKNOWN: u8 = 0;
const LIGHT: u8 = 1;
const DARK: u8 = 2;

pub struct SystemTheme {
    known: AtomicU8,
    is_asking: AtomicBool,
}

static SHARED: SystemTheme = SystemTheme::new();

impl SystemTheme {
    pub const fn new() -> Self {
        Self { known: AtomicU8::new(UNKNOWN), is_asking: AtomicBool::new(false) }
    }

    pub fn shared() -> &'static SystemTheme {
        &SHARED
    }

    pub fn known(&self) -> Option<bool> {
        match self.known.load(Ordering::SeqCst) {
            LIGHT => Some(false),
            DARK => Some(true),
            _ => None,
        }
    }

    pub fn set(&self, dark: bool) {
        self.known.store(if dark { DARK } else { LIGHT }, Ordering::SeqCst);
    }

    pub fn is_asking(&self) -> bool {
        self.is_asking.load(Ordering::SeqCst)
    }

    pub fn ask(&'static self) -> bool {
        self.ask_with(detect_system_dark_mode)
    }

    pub fn ask_with(&'static self, probe: impl FnOnce() -> bool + Send + 'static) -> bool {
        if self.is_asking.swap(true, Ordering::SeqCst) {
            return false;
        }
        let started = thread::Builder::new().name("mskey-system-theme".to_string()).spawn(move || {
            self.set(probe());
            self.is_asking.store(false, Ordering::SeqCst);
        });
        if started.is_err() {
            self.is_asking.store(false, Ordering::SeqCst);
        }
        started.is_ok()
    }
}

impl Default for SystemTheme {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use super::*;

    fn wait_until(done: impl Fn() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(10), "the probe never finished");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_slow_system_theme_probe_never_holds_the_caller() {
        static THEME: SystemTheme = SystemTheme::new();
        let (release, gate) = mpsc::channel::<()>();
        let started = Instant::now();
        assert!(THEME.ask_with(move || {
            let _ = gate.recv_timeout(Duration::from_secs(10));
            true
        }));
        assert!(started.elapsed() < Duration::from_millis(500), "asking waited for the probe");
        assert_eq!(THEME.known(), None);
        assert!(!THEME.ask_with(|| false), "a second probe started while one was running");
        release.send(()).unwrap();
        wait_until(|| !THEME.is_asking());
        assert_eq!(THEME.known(), Some(true));
        assert!(THEME.ask_with(|| false));
        wait_until(|| !THEME.is_asking());
        assert_eq!(THEME.known(), Some(false));
    }
}
