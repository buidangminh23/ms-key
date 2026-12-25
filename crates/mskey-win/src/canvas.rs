use std::ptr;

use windows_sys::Win32::Foundation::{COLORREF, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DT_CALCRECT, DT_NOPREFIX, DT_SINGLELINE, DeleteDC, DeleteObject, DrawTextW, GdiFlush, GetTextMetricsW, HBITMAP,
    HDC, HFONT, HGDIOBJ, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TEXTMETRICW, TRANSPARENT,
};

use crate::platform::to_wide;

pub struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

#[derive(Clone, Copy)]
pub struct Shape {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub radius: f32,
}

impl Shape {
    pub fn new(x: i32, y: i32, w: i32, h: i32, radius: i32) -> Self {
        Self { x: x as f32, y: y as f32, w: w as f32, h: h as f32, radius: radius as f32 }
    }

    pub fn inset(self, by: f32) -> Self {
        self.inset_sides(by, by, by, by)
    }

    pub fn inset_sides(self, left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            x: self.x + left,
            y: self.y + top,
            w: (self.w - left - right).max(0.0),
            h: (self.h - top - bottom).max(0.0),
            radius: (self.radius - left.max(top)).max(0.0),
        }
    }

    fn coverage(&self, px: f32, py: f32) -> f32 {
        let (hx, hy) = (self.w / 2.0, self.h / 2.0);
        let radius = self.radius.min(hx).min(hy);
        let qx = (px - self.x - hx).abs() - (hx - radius);
        let qy = (py - self.y - hy).abs() - (hy - radius);
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        let distance = outside + qx.max(qy).min(0.0) - radius;
        (0.5 - distance).clamp(0.0, 1.0)
    }
}

fn to_pixel(color: COLORREF) -> u32 {
    ((color & 0xFF) << 16) | (color & 0xFF00) | ((color >> 16) & 0xFF)
}

fn blend(under: u32, over: u32, alpha: u32) -> u32 {
    let mix = |shift: u32| {
        let (from, to) = ((under >> shift) & 0xFF, (over >> shift) & 0xFF);
        ((from * (256 - alpha) + to * alpha) >> 8) << shift
    };
    mix(16) | mix(8) | mix(0)
}

impl Canvas {
    pub fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [unsafe { std::mem::zeroed() }],
        };
        let dc = unsafe { CreateCompatibleDC(ptr::null_mut()) };
        if dc.is_null() {
            return None;
        }
        let mut bits: *mut std::ffi::c_void = ptr::null_mut();
        let bitmap = unsafe { CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0) };
        if bitmap.is_null() || bits.is_null() {
            unsafe { DeleteDC(dc) };
            return None;
        }
        let previous = unsafe { SelectObject(dc, bitmap) };
        unsafe { SetBkMode(dc, TRANSPARENT as i32) };
        Some(Self { dc, bitmap, previous, bits: bits as *mut u32, width, height })
    }

    pub fn over(source: HDC, rc: &RECT) -> Option<Self> {
        let canvas = Self::new(rc.right - rc.left, rc.bottom - rc.top)?;
        unsafe { BitBlt(canvas.dc, 0, 0, canvas.width, canvas.height, source, rc.left, rc.top, SRCCOPY) };
        Some(canvas)
    }

    #[cfg(test)]
    pub fn dc(&self) -> HDC {
        self.dc
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize)
        }
    }

    pub fn fill(&mut self, color: COLORREF) {
        let pixel = to_pixel(color);
        self.pixels().fill(pixel);
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: COLORREF) {
        let (width, height) = (self.width, self.height);
        let (x0, x1) = (x.clamp(0, width), (x + w).clamp(0, width));
        let (y0, y1) = (y.clamp(0, height), (y + h).clamp(0, height));
        let pixel = to_pixel(color);
        let pixels = self.pixels();
        for row in y0..y1 {
            pixels[(row * width + x0) as usize..(row * width + x1) as usize].fill(pixel);
        }
    }

    pub fn shape(&mut self, shape: Shape, color: COLORREF) {
        let reach = shape.radius.ceil() as i32 + 1;
        let solid = (
            shape.x.ceil() as i32 + reach,
            shape.y.ceil() as i32 + 1,
            (shape.x + shape.w).floor() as i32 - reach,
            (shape.y + shape.h).floor() as i32 - 1,
        );
        self.cover(shape, color, Some(solid), |px, py| shape.coverage(px, py));
    }

    pub fn ring(&mut self, shape: Shape, thickness: f32, color: COLORREF) {
        let inner = shape.inset(thickness);
        self.cover(shape, color, None, |px, py| (shape.coverage(px, py) - inner.coverage(px, py)).max(0.0));
    }

    pub fn boxed(&mut self, shape: Shape, fill: COLORREF, border: COLORREF) {
        self.shape(shape, border);
        self.shape(shape.inset(1.0), fill);
    }

    fn cover(
        &mut self,
        bounds: Shape,
        color: COLORREF,
        solid: Option<(i32, i32, i32, i32)>,
        coverage: impl Fn(f32, f32) -> f32,
    ) {
        let (width, height) = (self.width, self.height);
        let x0 = (bounds.x.floor() as i32).clamp(0, width);
        let x1 = ((bounds.x + bounds.w).ceil() as i32).clamp(0, width);
        let y0 = (bounds.y.floor() as i32).clamp(0, height);
        let y1 = ((bounds.y + bounds.h).ceil() as i32).clamp(0, height);
        let pixel = to_pixel(color);
        let pixels = self.pixels();
        for row in y0..y1 {
            let py = row as f32 + 0.5;
            let skip = solid
                .filter(|(_, top, _, bottom)| (*top..*bottom).contains(&row))
                .map(|(left, _, right, _)| (left.clamp(x0, x1), right.clamp(x0, x1)))
                .filter(|(left, right)| left < right);
            if let Some((left, right)) = skip {
                pixels[(row * width + left) as usize..(row * width + right) as usize].fill(pixel);
            }
            for column in x0..x1 {
                if skip.is_some_and(|(left, right)| (left..right).contains(&column)) {
                    continue;
                }
                let alpha = (coverage(column as f32 + 0.5, py) * 256.0) as u32;
                if alpha == 0 {
                    continue;
                }
                let at = (row * width + column) as usize;
                pixels[at] = if alpha >= 256 { pixel } else { blend(pixels[at], pixel, alpha) };
            }
        }
    }

    pub fn text(&mut self, text: &str, rc: RECT, font: HFONT, color: COLORREF, flags: u32) {
        if text.is_empty() {
            return;
        }
        let mut wide = to_wide(text);
        let mut rc = rc;
        unsafe {
            let previous = SelectObject(self.dc, font);
            SetTextColor(self.dc, color);
            DrawTextW(self.dc, wide.as_mut_ptr(), -1, &mut rc, flags | DT_NOPREFIX);
            SelectObject(self.dc, previous);
        }
    }

    pub fn present(&self, target: HDC, x: i32, y: i32) {
        unsafe {
            GdiFlush();
            BitBlt(target, x, y, self.width, self.height, self.dc, 0, 0, SRCCOPY);
        }
    }

    #[cfg(test)]
    pub fn rgb_at(&mut self, x: i32, y: i32) -> (u8, u8, u8) {
        let width = self.width;
        let pixel = self.pixels()[(y * width + x) as usize];
        ((pixel >> 16) as u8, (pixel >> 8) as u8, pixel as u8)
    }

    #[cfg(test)]
    pub fn rgb_rows(&mut self) -> Vec<u8> {
        self.pixels().iter().flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8]).collect()
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

pub fn text_width(text: &str, font: HFONT) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let mut wide = to_wide(text);
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe {
        let dc = CreateCompatibleDC(ptr::null_mut());
        let previous = SelectObject(dc, font);
        DrawTextW(dc, wide.as_mut_ptr(), -1, &mut rc, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(dc, previous);
        DeleteDC(dc);
    }
    rc.right
}

pub fn line_height(font: HFONT) -> i32 {
    let mut metrics: TEXTMETRICW = unsafe { std::mem::zeroed() };
    unsafe {
        let dc = CreateCompatibleDC(ptr::null_mut());
        let previous = SelectObject(dc, font);
        GetTextMetricsW(dc, &mut metrics);
        SelectObject(dc, previous);
        DeleteDC(dc);
    }
    metrics.tmHeight
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::rgb;

    #[test]
    fn a_rounded_corner_blends_into_the_background() {
        let mut canvas = Canvas::new(40, 40).unwrap();
        canvas.fill(rgb(255, 255, 255));
        canvas.shape(Shape::new(4, 4, 32, 32, 12), rgb(0, 0, 0));
        assert_eq!(canvas.rgb_at(20, 20), (0, 0, 0));
        assert_eq!(canvas.rgb_at(4, 4), (255, 255, 255));
        assert_eq!(canvas.rgb_at(20, 4), (0, 0, 0));
        let edge: Vec<u8> = (4..16).map(|x| canvas.rgb_at(x, 5).0).collect();
        assert!(edge.iter().any(|shade| (1..255).contains(shade)), "{edge:?}");
        assert!(edge.windows(2).all(|pair| pair[0] >= pair[1]), "{edge:?}");
    }

    #[test]
    fn a_ring_leaves_its_inside_untouched() {
        let mut canvas = Canvas::new(40, 40).unwrap();
        canvas.fill(rgb(10, 20, 30));
        canvas.ring(Shape::new(2, 2, 36, 36, 8), 2.0, rgb(200, 0, 0));
        assert_eq!(canvas.rgb_at(20, 20), (10, 20, 30));
        assert_eq!(canvas.rgb_at(20, 2), (200, 0, 0));
        assert_eq!(canvas.rgb_at(20, 3), (200, 0, 0));
        assert_eq!(canvas.rgb_at(20, 4), (10, 20, 30));
    }

    #[test]
    fn shapes_outside_the_canvas_are_clipped() {
        let mut canvas = Canvas::new(8, 8).unwrap();
        canvas.fill(rgb(1, 2, 3));
        canvas.shape(Shape::new(-20, -20, 24, 24, 4), rgb(9, 9, 9));
        canvas.fill_rect(6, 6, 50, 50, rgb(7, 7, 7));
        assert_eq!(canvas.rgb_at(0, 0), (9, 9, 9));
        assert_eq!(canvas.rgb_at(5, 5), (1, 2, 3));
        assert_eq!(canvas.rgb_at(7, 7), (7, 7, 7));
        assert!(Canvas::new(0, 4).is_none());
    }
}
