use std::ptr;
use std::sync::OnceLock;

use mskey_core::ThemeMode;
use windows_sys::Win32::Foundation::{COLORREF, HWND, RECT};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, CreateCompatibleDC,
    CreateFontW, CreateSolidBrush, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, FillRect, GetSysColor,
    GetTextFaceW, HDC, HFONT, SelectObject,
};
use windows_sys::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::Controls::{
    ODS_DISABLED, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, SetWindowTheme,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{HCURSOR, IDC_ARROW, LoadCursorW, SPI_GETHIGHCONTRAST, SystemParametersInfoW};

use crate::canvas::{Canvas, Shape};
use crate::platform::to_wide;

const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePalette {
    pub dark: bool,
    pub window_bg: COLORREF,
    pub nav_bg: COLORREF,
    pub card_bg: COLORREF,
    pub input_bg: COLORREF,
    pub border: COLORREF,
    pub text: COLORREF,
    pub subtle_text: COLORREF,
    pub hover: COLORREF,
    pub selected: COLORREF,
    pub key_bg: COLORREF,
    pub key_border: COLORREF,
    pub switch_off: COLORREF,
    pub accent: COLORREF,
    pub button_bg: COLORREF,
    pub button_border: COLORREF,
    pub danger_badge: COLORREF,
    pub nav_badge: COLORREF,
    pub pick_bg: COLORREF,
    pub pick_text: COLORREF,
    pub pick_border: COLORREF,
}

impl ThemePalette {
    pub fn mode_accent(&self, vietnamese: bool) -> COLORREF {
        if vietnamese { self.danger_badge } else { self.accent }
    }

    pub fn nav_accent(&self, vietnamese: bool) -> COLORREF {
        if vietnamese { self.nav_badge } else { self.accent }
    }
}

pub fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

pub fn resolve_is_dark(mode: ThemeMode) -> bool {
    match mode {
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
        ThemeMode::System => !query_apps_use_light_theme(),
    }
}

fn query_apps_use_light_theme() -> bool {
    let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let val = to_wide("AppsUseLightTheme");
    let mut hkey: HKEY = ptr::null_mut();
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != 0 || hkey.is_null() {
        return true;
    }
    let mut data: u32 = 1;
    let mut size: u32 = 4;
    let mut kind: u32 = 0;
    let q = unsafe {
        RegQueryValueExW(
            hkey,
            val.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            &mut data as *mut u32 as *mut u8,
            &mut size,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }
    if q == 0 { data != 0 } else { true }
}

fn hex(value: u32) -> COLORREF {
    rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

pub fn palette_of(dark: bool) -> ThemePalette {
    if dark {
        ThemePalette {
            dark: true,
            window_bg: hex(0x1C1B1A),
            nav_bg: hex(0x151413),
            card_bg: hex(0x262523),
            input_bg: hex(0x1C1B1A),
            border: hex(0x3A3835),
            text: hex(0xF2F0EC),
            subtle_text: hex(0xABA69D),
            hover: hex(0x2B2927),
            selected: hex(0x33312E),
            key_bg: hex(0x33312E),
            key_border: hex(0x55514B),
            switch_off: hex(0x77726A),
            accent: hex(0x2B88D8),
            button_bg: hex(0x1C1B1A),
            button_border: hex(0x3A3835),
            danger_badge: hex(0xD13438),
            nav_badge: hex(0xF2777A),
            pick_bg: hex(0x33312E),
            pick_text: hex(0xF2F0EC),
            pick_border: hex(0x55514B),
        }
    } else {
        ThemePalette {
            dark: false,
            window_bg: hex(0xF6F5F3),
            nav_bg: hex(0xECEAE6),
            card_bg: hex(0xFFFFFF),
            input_bg: hex(0xF6F5F3),
            border: hex(0xDEDBD5),
            text: hex(0x1F1D1A),
            subtle_text: hex(0x66625B),
            hover: hex(0xE3E0DA),
            selected: hex(0xFFFFFF),
            key_bg: hex(0xFFFFFF),
            key_border: hex(0xC9C5BD),
            switch_off: hex(0x8D887F),
            accent: hex(0x0067B8),
            button_bg: hex(0xF6F5F3),
            button_border: hex(0xDEDBD5),
            danger_badge: hex(0xD13438),
            nav_badge: hex(0xD13438),
            pick_bg: hex(0xE3E0DA),
            pick_text: hex(0x1F1D1A),
            pick_border: hex(0xC9C5BD),
        }
    }
}

#[derive(Clone, Copy)]
pub struct SystemColors {
    pub window: COLORREF,
    pub text: COLORREF,
    pub gray: COLORREF,
    pub highlight: COLORREF,
    pub highlight_text: COLORREF,
}

#[cfg(test)]
thread_local! {
    static FORCED_CONTRAST: std::cell::Cell<Option<SystemColors>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub fn force_high_contrast(colors: Option<SystemColors>) {
    FORCED_CONTRAST.set(colors);
}

pub fn high_contrast_palette(colors: &SystemColors) -> ThemePalette {
    let luminance = |color: COLORREF| (color & 0xFF) * 3 + ((color >> 8) & 0xFF) * 6 + ((color >> 16) & 0xFF);
    ThemePalette {
        dark: luminance(colors.window) < luminance(colors.text),
        window_bg: colors.window,
        nav_bg: colors.window,
        card_bg: colors.window,
        input_bg: colors.window,
        border: colors.text,
        text: colors.text,
        subtle_text: colors.text,
        hover: colors.window,
        selected: colors.window,
        key_bg: colors.window,
        key_border: colors.text,
        switch_off: colors.gray,
        accent: colors.highlight,
        button_bg: colors.window,
        button_border: colors.text,
        danger_badge: colors.highlight,
        nav_badge: colors.highlight,
        pick_bg: colors.highlight,
        pick_text: colors.highlight_text,
        pick_border: colors.text,
    }
}

fn high_contrast_colors() -> Option<SystemColors> {
    #[cfg(test)]
    if let Some(forced) = FORCED_CONTRAST.get() {
        return Some(forced);
    }
    let mut state: HIGHCONTRASTW = unsafe { std::mem::zeroed() };
    state.cbSize = std::mem::size_of::<HIGHCONTRASTW>() as u32;
    let known = unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, state.cbSize, &mut state as *mut _ as *mut _, 0) };
    (known != 0 && state.dwFlags & HCF_HIGHCONTRASTON != 0).then(|| unsafe {
        SystemColors {
            window: GetSysColor(COLOR_WINDOW),
            text: GetSysColor(COLOR_WINDOWTEXT),
            gray: GetSysColor(COLOR_GRAYTEXT),
            highlight: GetSysColor(COLOR_HIGHLIGHT),
            highlight_text: GetSysColor(COLOR_HIGHLIGHTTEXT),
        }
    })
}

pub fn palette_for(mode: ThemeMode) -> ThemePalette {
    match high_contrast_colors() {
        Some(colors) => high_contrast_palette(&colors),
        None => palette_of(resolve_is_dark(mode)),
    }
}

pub fn arrow_cursor() -> HCURSOR {
    unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) }
}

pub fn apply_dwm_dark_titlebar(hwnd: HWND, dark: bool) {
    let val: i32 = if dark { 1 } else { 0 };
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &val as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
    }
}

pub fn apply_combo_theme(hwnd: HWND, dark: bool) {
    let sub = to_wide(if dark { "DarkMode_CFD" } else { "Explorer" });
    unsafe {
        SetWindowTheme(hwnd, sub.as_ptr(), ptr::null());
    }
}

pub const UI_FACE: &str = "Segoe UI";
const SEMIBOLD_FACE: &str = "Segoe UI Semibold";

pub fn raw_font(face: &str, height_px: i32, weight: i32) -> HFONT {
    let name = to_wide(face);
    unsafe { CreateFontW(-height_px, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, name.as_ptr()) }
}

pub fn face_of(font: HFONT) -> String {
    let mut name = [0u16; 64];
    unsafe {
        let dc = CreateCompatibleDC(ptr::null_mut());
        let previous = SelectObject(dc, font);
        let len = GetTextFaceW(dc, name.len() as i32, name.as_mut_ptr());
        SelectObject(dc, previous);
        DeleteDC(dc);
        String::from_utf16_lossy(&name[..(len.max(1) - 1) as usize])
    }
}

pub fn has_face(face: &str) -> bool {
    let probe = raw_font(face, 16, 400);
    let found = face_of(probe);
    unsafe { DeleteObject(probe) };
    found == face
}

pub fn icon_face() -> &'static str {
    static FACE: OnceLock<&'static str> = OnceLock::new();
    FACE.get_or_init(|| if has_face("Segoe Fluent Icons") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" })
}

pub fn strong_face() -> (&'static str, i32) {
    static FACE: OnceLock<(&'static str, i32)> = OnceLock::new();
    *FACE.get_or_init(|| if has_face(SEMIBOLD_FACE) { (SEMIBOLD_FACE, 600) } else { (UI_FACE, 700) })
}

pub fn create_ui_font(height_px: i32, strong: bool) -> HFONT {
    let (face, weight) = if strong { strong_face() } else { (UI_FACE, 400) };
    raw_font(face, height_px, weight)
}

pub fn fill_solid(hdc: HDC, rc: &RECT, color: COLORREF) {
    unsafe {
        let br = CreateSolidBrush(color);
        FillRect(hdc, rc, br);
        DeleteObject(br);
    }
}

pub fn draw_round_box(hdc: HDC, rc: &RECT, diameter: i32, fill: COLORREF, border: COLORREF) {
    let Some(mut canvas) = Canvas::over(hdc, rc) else {
        return;
    };
    let shape = Shape::new(0, 0, canvas.width(), canvas.height(), diameter / 2);
    canvas.boxed(shape, fill, border);
    canvas.present(hdc, rc.left, rc.top);
}

pub fn paint_button(
    canvas: &mut Canvas,
    text: &str,
    state: u32,
    pal: ThemePalette,
    font: HFONT,
    dpi: i32,
    backdrop: COLORREF,
) {
    let pressed = state & ODS_SELECTED != 0;
    let focused = state & (ODS_FOCUS | ODS_NOFOCUSRECT) == ODS_FOCUS;
    let (width, height) = (canvas.width(), canvas.height());
    canvas.fill(backdrop);
    let shape = Shape::new(0, 0, width, height, 8 * dpi / 96);
    canvas.boxed(shape, if pressed { pal.border } else { pal.button_bg }, pal.button_border);
    if focused {
        canvas.ring(shape, (2 * dpi / 96).max(2) as f32, pal.accent);
    }
    let padding = (4 * dpi / 96).max(2);
    let label = RECT { left: padding, top: 0, right: width - padding, bottom: height };
    let ink = if state & ODS_DISABLED != 0 { pal.subtle_text } else { pal.text };
    canvas.text(text, label, font, ink, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
}

pub fn paint_main_button(
    canvas: &mut Canvas,
    text: &str,
    state: u32,
    pal: ThemePalette,
    font: HFONT,
    dpi: i32,
    backdrop: COLORREF,
) {
    let (width, height) = (canvas.width(), canvas.height());
    canvas.fill(backdrop);
    let mut shape = Shape::new(0, 0, width, height, 8 * dpi / 96);
    if state & (ODS_FOCUS | ODS_NOFOCUSRECT) == ODS_FOCUS {
        let ring = (2 * dpi / 96).max(2) as f32;
        canvas.shape(shape, pal.accent);
        canvas.shape(shape.inset(ring), backdrop);
        shape = shape.inset(ring * 2.0);
    }
    canvas.shape(shape, if state & ODS_SELECTED != 0 { pal.subtle_text } else { pal.text });
    let padding = (4 * dpi / 96).max(2);
    let label = RECT { left: padding, top: 0, right: width - padding, bottom: height };
    canvas.text(text, label, font, pal.window_bg, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_palettes_use_the_approved_colours() {
        let (light, dark) = (palette_of(false), palette_of(true));
        assert_eq!((light.window_bg, dark.window_bg), (hex(0xF6F5F3), hex(0x1C1B1A)));
        assert_eq!((light.nav_bg, dark.nav_bg), (hex(0xECEAE6), hex(0x151413)));
        assert_eq!((light.card_bg, dark.card_bg), (hex(0xFFFFFF), hex(0x262523)));
        assert_eq!((light.border, dark.border), (hex(0xDEDBD5), hex(0x3A3835)));
        assert_eq!((light.text, dark.text), (hex(0x1F1D1A), hex(0xF2F0EC)));
        assert_eq!((light.subtle_text, dark.subtle_text), (hex(0x66625B), hex(0xABA69D)));
        assert_eq!((light.hover, dark.hover), (hex(0xE3E0DA), hex(0x2B2927)));
        assert_eq!((light.selected, dark.selected), (hex(0xFFFFFF), hex(0x33312E)));
        assert_eq!((light.key_border, dark.key_border), (hex(0xC9C5BD), hex(0x55514B)));
        assert_eq!((light.switch_off, dark.switch_off), (hex(0x8D887F), hex(0x77726A)));
        for pal in [light, dark] {
            assert_eq!(pal.mode_accent(true), hex(0xD13438));
            assert_eq!(pal.nav_accent(false), pal.accent);
        }
        assert_eq!((light.nav_accent(true), dark.nav_accent(true)), (hex(0xD13438), hex(0xF2777A)));
        assert_eq!((light.mode_accent(false), dark.mode_accent(false)), (hex(0x0067B8), hex(0x2B88D8)));
    }

    #[test]
    fn high_contrast_colours_replace_the_whole_palette() {
        let colors = SystemColors {
            window: rgb(0, 0, 0),
            text: rgb(255, 255, 255),
            gray: rgb(0, 255, 0),
            highlight: rgb(0, 255, 255),
            highlight_text: rgb(0, 0, 1),
        };
        let pal = high_contrast_palette(&colors);
        assert!(pal.dark);
        for surface in [pal.window_bg, pal.nav_bg, pal.card_bg, pal.input_bg, pal.button_bg, pal.key_bg] {
            assert_eq!(surface, colors.window);
        }
        for ink in [pal.text, pal.subtle_text, pal.border, pal.key_border] {
            assert_eq!(ink, colors.text);
        }
        assert_eq!((pal.mode_accent(true), pal.mode_accent(false)), (colors.highlight, colors.highlight));
        assert_eq!((pal.nav_accent(true), pal.nav_accent(false)), (colors.highlight, colors.highlight));
        assert_eq!((pal.pick_bg, pal.pick_text), (colors.highlight, colors.highlight_text));
        let light = high_contrast_palette(&SystemColors { window: colors.text, text: colors.window, ..colors });
        assert!(!light.dark);
    }

    #[test]
    fn strong_text_uses_a_real_semibold_face() {
        use crate::canvas::text_width;
        let strong = create_ui_font(14, true);
        let (face, weight) = strong_face();
        assert_eq!(face_of(strong), face);
        if has_face(SEMIBOLD_FACE) {
            assert_eq!((face, weight), (SEMIBOLD_FACE, 600));
            let smeared = raw_font(UI_FACE, 14, 600);
            let sample = "Dấu và chính tả";
            assert!(text_width(sample, strong) < text_width(sample, smeared));
            unsafe { DeleteObject(smeared) };
        }
        let plain = create_ui_font(14, false);
        assert_eq!(face_of(plain), UI_FACE);
        unsafe {
            DeleteObject(strong);
            DeleteObject(plain);
        }
    }

    #[test]
    fn a_dialog_button_has_clean_corners_and_no_special_outline() {
        for pal in [palette_of(false), palette_of(true)] {
            let font = create_ui_font(14, false);
            let mut canvas = Canvas::new(84, 32).unwrap();
            canvas.fill(rgb(240, 240, 240));
            paint_button(&mut canvas, "Lưu", 0, pal, font, 96, pal.card_bg);
            let to_rgb = |color: COLORREF| (color as u8, (color >> 8) as u8, (color >> 16) as u8);
            for (x, y) in [(0, 0), (83, 0), (0, 31), (83, 31)] {
                assert_eq!(canvas.rgb_at(x, y), to_rgb(pal.card_bg), "{x},{y}");
            }
            assert_eq!(canvas.rgb_at(42, 0), to_rgb(pal.button_border));
            assert_eq!(canvas.rgb_at(3, 16), to_rgb(pal.button_bg));
            unsafe { DeleteObject(font) };
        }
    }

    #[test]
    fn the_main_button_is_filled_and_keeps_a_visible_focus_ring() {
        for pal in [palette_of(false), palette_of(true)] {
            let to_rgb = |color: COLORREF| (color as u8, (color >> 8) as u8, (color >> 16) as u8);
            let paint = |state: u32| {
                let mut canvas = Canvas::new(84, 32).unwrap();
                paint_main_button(&mut canvas, "", state, pal, ptr::null_mut(), 96, pal.window_bg);
                canvas
            };
            let (mut idle, mut focused, mut pressed) = (paint(0), paint(ODS_FOCUS), paint(ODS_SELECTED));
            assert_eq!(idle.rgb_at(0, 0), to_rgb(pal.window_bg));
            assert_eq!((idle.rgb_at(42, 1), idle.rgb_at(42, 16)), (to_rgb(pal.text), to_rgb(pal.text)));
            assert_eq!(focused.rgb_at(42, 1), to_rgb(pal.accent));
            assert_eq!(focused.rgb_at(42, 3), to_rgb(pal.window_bg));
            assert_eq!(focused.rgb_at(42, 16), to_rgb(pal.text));
            assert_eq!(pressed.rgb_at(42, 16), to_rgb(pal.subtle_text));
        }
    }
}
