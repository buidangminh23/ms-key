use std::cell::Cell;
use std::path::Path;
use std::ptr;

use mskey_core::{Config, MacroEntry};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetActiveWindow, SetFocus, SetKeyboardState};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, IsChild, IsDialogMessageW, MSG, PM_REMOVE,
    PeekMessageW, PostMessageW, RegisterClassExW, SW_SHOWNA, SendMessageW, SetForegroundWindow, ShowWindow,
    TranslateMessage, WM_KEYDOWN, WM_KEYUP, WNDCLASSEXW, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::{Options, client_size};
use crate::canvas::Canvas;
use crate::dialog_helpers::tests::on_hidden_desktop;
use crate::platform::to_wide;

const WM_PRINT: u32 = 0x317;
const PRINT_ALL: LPARAM = 0x4 | 0x8 | 0x10;
const CLASS: &str = "MSKeySettingsTestHost";

pub fn fixture() -> Config {
    let entry = |shortcut: &str, expansion: &str| MacroEntry {
        shortcut: shortcut.into(),
        expansion: expansion.into(),
        enabled: true,
    };
    Config { macros: vec![entry("vn", "Việt Nam"), entry("dc", "Địa chỉ")], ..Config::default() }
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    super::handle_message(hwnd, msg, wp, lp).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) })
}

fn create_host(size: (i32, i32)) -> HWND {
    let (class, instance) = (to_wide(CLASS), unsafe { GetModuleHandleW(ptr::null()) });
    let mut registered: WNDCLASSEXW = unsafe { std::mem::zeroed() };
    registered.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
    registered.lpfnWndProc = Some(host_proc);
    registered.hInstance = instance;
    registered.lpszClassName = class.as_ptr();
    unsafe {
        RegisterClassExW(&registered);
        CreateWindowExW(
            WS_EX_TOOLWINDOW, class.as_ptr(), ptr::null(), WS_POPUP | WS_CLIPCHILDREN, 0, 0, size.0, size.1,
            ptr::null_mut(), ptr::null_mut(), instance, ptr::null(),
        )
    }
}

pub fn with_window<T: Send + 'static>(
    name: &'static str,
    cfg: Config,
    dpi: i32,
    size: (i32, i32),
    run: impl FnOnce(HWND) -> T + Send + 'static,
) -> T {
    on_hidden_desktop(name, move || {
        let _state = crate::state::lock_test_state(cfg);
        crate::platform::note_save_outcome(None);
        let host = create_host(size);
        assert!(!host.is_null());
        super::create(host, Options { dpi: Some(dpi), elevated: Some(false) });
        let result = run(host);
        super::destroy(host);
        unsafe { DestroyWindow(host) };
        crate::platform::note_save_outcome(None);
        result
    })
}

thread_local! {
    static HELD: Cell<[u8; 256]> = const { Cell::new([0; 256]) };
}

fn apply_held_keys() {
    unsafe { SetKeyboardState(HELD.get().as_ptr()) };
}

pub fn with_keys<T>(down: &[u16], run: impl FnOnce() -> T) -> T {
    let mut keys = [0u8; 256];
    for key in down {
        keys[*key as usize] = 0x80;
    }
    let before = HELD.replace(keys);
    apply_held_keys();
    let result = run();
    HELD.set(before);
    apply_held_keys();
    result
}

pub fn pump(host: HWND) {
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
        apply_held_keys();
        if super::pre_translate(host, &msg) {
            continue;
        }
        let inside = msg.hwnd == host || unsafe { IsChild(host, msg.hwnd) } != 0;
        if !inside || unsafe { IsDialogMessageW(host, &msg) } == 0 {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

pub fn activate(host: HWND) {
    unsafe {
        ShowWindow(host, SW_SHOWNA);
        SetForegroundWindow(host);
        SetActiveWindow(host);
    }
    pump(host);
}

pub fn focus(host: HWND, control: HWND) {
    unsafe { SetFocus(control) };
    pump(host);
}

pub fn press(host: HWND, key: u16) {
    let focused = unsafe { GetFocus() };
    unsafe {
        PostMessageW(focused, WM_KEYDOWN, key as WPARAM, 0);
        PostMessageW(focused, WM_KEYUP, key as WPARAM, 0xC000_0001u32 as LPARAM);
    }
    pump(host);
}

pub fn capture(host: HWND) -> Canvas {
    pump(host);
    let (width, height) = client_size(host);
    let canvas = Canvas::new(width, height).expect("a bitmap for the window");
    unsafe { SendMessageW(host, WM_PRINT, canvas.dc() as WPARAM, PRINT_ALL) };
    canvas
}

struct Bits {
    out: Vec<u8>,
    held: u32,
    count: u32,
}

impl Bits {
    fn put(&mut self, value: u32, width: u32) {
        self.held |= value << self.count;
        self.count += width;
        while self.count >= 8 {
            self.out.push(self.held as u8);
            self.held >>= 8;
            self.count -= 8;
        }
    }

    fn code(&mut self, code: u32, width: u32) {
        self.put(code.reverse_bits() >> (32 - width), width);
    }

    fn symbol(&mut self, symbol: u32) {
        match symbol {
            0..=143 => self.code(0x30 + symbol, 8),
            144..=255 => self.code(0x190 + symbol - 144, 9),
            256..=279 => self.code(symbol - 256, 7),
            _ => self.code(0xC0 + symbol - 280, 8),
        }
    }

    fn run(&mut self, length: usize) {
        const BASE: [usize; 29] = [
            3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195,
            227, 258,
        ];
        const EXTRA: [u32; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
        let at = BASE.iter().rposition(|base| *base <= length).unwrap_or(0);
        self.symbol(257 + at as u32);
        self.put((length - BASE[at]) as u32, EXTRA[at]);
        self.code(0, 5);
    }
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut bits = Bits { out: vec![0x78, 0x01], held: 0, count: 0 };
    bits.put(1, 1);
    bits.put(1, 2);
    let mut at = 0;
    while at < data.len() {
        let same = if at == 0 {
            0
        } else {
            data[at..].iter().take(258).take_while(|byte| **byte == data[at - 1]).count()
        };
        if same >= 3 {
            bits.run(same);
            at += same;
        } else {
            bits.symbol(u32::from(data[at]));
            at += 1;
        }
    }
    bits.symbol(256);
    bits.put(0, 7);
    let (mut low, mut high) = (1u32, 0u32);
    for byte in data {
        low = (low + u32::from(*byte)) % 65521;
        high = (high + low) % 65521;
    }
    bits.out.extend_from_slice(&((high << 16) | low).to_be_bytes());
    bits.out
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    png.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(kind);
    png.extend_from_slice(body);
    let crc = crc32(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
}

pub fn png_bytes(canvas: &mut Canvas) -> Vec<u8> {
    let (width, height) = (canvas.width() as usize, canvas.height() as usize);
    let rgb = canvas.rgb_rows();
    let mut raw = Vec::with_capacity((width * 3 + 1) * height);
    for row in rgb.chunks(width * 3) {
        raw.push(1);
        raw.extend(row.iter().enumerate().map(|(at, byte)| byte.wrapping_sub(if at < 3 { 0 } else { row[at - 3] })));
    }
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut header = Vec::new();
    header.extend_from_slice(&(width as u32).to_be_bytes());
    header.extend_from_slice(&(height as u32).to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &header);
    chunk(&mut png, b"IDAT", &deflate(&raw));
    chunk(&mut png, b"IEND", &[]);
    png
}

pub fn save(canvas: &mut Canvas, name: &str) {
    let Some(folder) = std::env::var_os("MSKEY_UI_PNG_DIR") else {
        return;
    };
    let path = Path::new(&folder).join(format!("{name}.png"));
    std::fs::write(&path, png_bytes(canvas)).unwrap_or_else(|err| panic!("cannot write {}: {err}", path.display()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_png_writer_follows_the_format() {
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
        let packed = deflate(&[7, 7, 7, 7, 7, 7, 7, 7, 7, 7]);
        assert_eq!(&packed[..2], &[0x78, 0x01]);
        assert_eq!(&packed[packed.len() - 4..], &[0x01, 0x8B, 0x00, 0x47]);
        assert!(packed.len() < 12);
        let mut canvas = Canvas::new(4, 2).unwrap();
        canvas.fill(crate::theme::rgb(10, 20, 30));
        let png = png_bytes(&mut canvas);
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[16..24], &[0, 0, 0, 4, 0, 0, 0, 2]);
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }
}
