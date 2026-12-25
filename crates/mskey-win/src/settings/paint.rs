use windows_sys::Win32::Foundation::{COLORREF, HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, HFONT,
};

use super::layout::{Deco, rect};
use super::model::{Page, ROWS};
use super::{Ctl, Role, View};
use crate::canvas::{Canvas, Shape};
use crate::dialog_kit::{self, ComboLook};
use crate::theme::rgb;

const CENTERED: u32 = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
const LEFT: u32 = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
const GLYPH_DELETE: &str = "\u{E74D}";
const GLYPH_SUN: &str = "\u{E706}";
const GLYPH_MOON: &str = "\u{E708}";
const WHITE: COLORREF = 0x00FF_FFFF;

pub struct CtlState {
    pub pushed: bool,
    pub focused: bool,
    pub checked: bool,
    pub hot: bool,
    pub enabled: bool,
    pub text: String,
}

pub fn page_glyph(page: Page) -> &'static str {
    match page {
        Page::Typing => "\u{E765}",
        Page::Tones => "\u{E8D2}",
        Page::Macros => "\u{E945}",
        Page::Hotkeys => "\u{EDA7}",
        Page::Compat => "\u{E74C}",
        Page::System => "\u{E713}",
    }
}

fn darker(color: COLORREF) -> COLORREF {
    let part = |shift: u32| (((color >> shift) & 0xFF) * 72 / 100) as u8;
    rgb(part(0), part(8), part(16))
}

fn shape_of(rc: &RECT, radius: i32) -> Shape {
    Shape::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, radius)
}

pub fn backdrop(view: &View, role: Role) -> COLORREF {
    match role {
        Role::Mode | Role::Nav(_) | Role::Search => view.pal.nav_bg,
        Role::Theme | Role::Heading => view.pal.window_bg,
        Role::Segment(_) | Role::Try => view.pal.input_bg,
        _ => view.pal.card_bg,
    }
}

struct Painter<'a> {
    view: &'a View,
    canvas: &'a mut Canvas,
    state: &'a CtlState,
    width: i32,
    height: i32,
}

impl Painter<'_> {
    fn s(&self, px: i32) -> i32 {
        self.view.s(px)
    }

    fn whole(&self, radius: i32) -> Shape {
        Shape::new(0, 0, self.width, self.height, self.s(radius))
    }

    fn ring(&mut self, shape: Shape) {
        if self.state.focused {
            let thickness = self.s(2).max(2) as f32;
            self.canvas.ring(shape, thickness, self.view.pal.accent);
        }
    }

    fn ink(&self) -> COLORREF {
        if self.state.enabled { self.view.pal.text } else { self.view.pal.subtle_text }
    }

    fn hover(&mut self, radius: i32) {
        if self.state.pushed || self.state.hot {
            let shape = self.whole(radius);
            self.canvas.shape(shape, self.view.pal.hover);
        }
    }

    fn label(&mut self, text: &str, rc: RECT, font: HFONT, color: COLORREF, flags: u32) {
        self.canvas.text(text, rc, font, color, flags);
    }

    fn mode(&mut self) {
        let view = self.view;
        let s = |px: i32| view.s(px);
        self.hover(8);
        let accent = view.pal.mode_accent(view.vietnamese);
        let (x, y) = (s(8), (self.height - s(44)) / 2);
        self.canvas.shape(Shape::new(x, y, s(44), s(44), s(8)), darker(accent));
        self.canvas.shape(Shape::new(x, y, s(44), s(40), s(8)), accent);
        let letter = if view.vietnamese { "V" } else { "E" };
        self.label(letter, rect(x, y, s(44), s(40)), view.fonts.cap, WHITE, CENTERED);
        let left = x + s(56);
        let top = (self.height - view.lines.text - view.lines.small) / 2;
        let title = if view.vietnamese { "Tiếng Việt" } else { "Tiếng Anh" };
        let room = self.width - left - s(4);
        self.label(title, rect(left, top, room, view.lines.text), view.fonts.strong, view.pal.text, LEFT);
        let shortcut = super::model::switch_shortcut(&view.cfg);
        let below = rect(left, top + view.lines.text, room, view.lines.small);
        self.label(&shortcut, below, view.fonts.small, view.pal.subtle_text, LEFT);
        let shape = self.whole(8);
        self.ring(shape);
    }

    fn nav(&mut self, page: Page) {
        let view = self.view;
        let s = |px: i32| view.s(px);
        let shape = self.whole(8);
        if self.state.checked {
            self.canvas.boxed(shape, view.pal.selected, view.pal.border);
        } else {
            self.hover(8);
        }
        let icon_ink = if self.state.checked { view.pal.mode_accent(view.vietnamese) } else { view.pal.subtle_text };
        self.label(page_glyph(page), rect(s(12), 0, s(18), self.height), view.fonts.icon, icon_ink, CENTERED);
        let font = if self.state.checked { view.fonts.strong } else { view.fonts.text };
        let left = s(42);
        self.label(page.title(), rect(left, 0, self.width - left - s(8), self.height), font, view.pal.text, LEFT);
        self.ring(shape);
    }

    fn switch(&mut self, row: usize) {
        let view = self.view;
        let s = |px: i32| view.s(px);
        let facts = view.facts();
        let (label, sub) = (facts.label(&ROWS[row]), facts.sub(&ROWS[row]));
        let pill_x = self.width - s(4) - s(40);
        let room = pill_x - s(16);
        let block = if sub.is_empty() { view.lines.text } else { view.lines.text + view.lines.small };
        let top = (self.height - block) / 2;
        self.label(&label, rect(0, top, room, view.lines.text), view.fonts.text, view.pal.text, LEFT);
        if !sub.is_empty() {
            let below = rect(0, top + view.lines.text, room, view.lines.small);
            self.label(&sub, below, view.fonts.small, view.pal.subtle_text, LEFT);
        }
        let pill_y = (self.height - s(22)) / 2;
        let pill = Shape::new(pill_x, pill_y, s(40), s(22), s(11));
        let fill = if self.state.checked { view.pal.mode_accent(view.vietnamese) } else { view.pal.switch_off };
        self.canvas.shape(pill, fill);
        let knob_x = if self.state.checked { pill_x + s(40) - s(3) - s(16) } else { pill_x + s(3) };
        self.canvas.shape(Shape::new(knob_x, pill_y + s(3), s(16), s(16), s(8)), WHITE);
        self.ring(pill.inset(-(s(3) as f32)));
    }

    fn button(&mut self) {
        let view = self.view;
        let shape = self.whole(8);
        let fill = if self.state.pushed {
            view.pal.border
        } else if self.state.hot && self.state.enabled {
            view.pal.hover
        } else {
            view.pal.button_bg
        };
        self.canvas.boxed(shape, fill, view.pal.button_border);
        let text = self.state.text.clone();
        let ink = self.ink();
        self.label(&text, rect(0, 0, self.width, self.height), view.fonts.text, ink, CENTERED);
        self.ring(shape);
    }

    fn icon_button(&mut self, glyph: &str, ink: COLORREF) {
        self.hover(8);
        let font = self.view.fonts.icon_small;
        self.label(glyph, rect(0, 0, self.width, self.height), font, ink, CENTERED);
        let shape = self.whole(8);
        self.ring(shape);
    }

    fn keys(&mut self) {
        let view = self.view;
        let origin = (self.s(3), (self.height - self.s(26)) / 2);
        dialog_kit::key_chips(self.canvas, view.pal, view.fonts.chip, view.dpi, origin, &self.state.text);
        let shape = self.whole(8);
        self.ring(shape);
    }

    fn segment(&mut self) {
        let view = self.view;
        let shape = self.whole(6);
        if self.state.checked {
            self.canvas.boxed(shape, view.pal.selected, view.pal.border);
        } else {
            self.hover(6);
        }
        let font = if self.state.checked { view.fonts.strong } else { view.fonts.text };
        let text = self.state.text.clone();
        self.label(&text, rect(0, 0, self.width, self.height), font, view.pal.text, CENTERED);
        self.ring(shape);
    }
}

pub fn key_chip(view: &View, canvas: &mut Canvas, rc: RECT, text: &str) {
    dialog_kit::key_chip(canvas, view.pal, view.fonts.chip, view.dpi, rc, text);
}

pub fn paint_ctl(view: &View, ctl: &Ctl, canvas: &mut Canvas, state: &CtlState) {
    canvas.fill(backdrop(view, ctl.role));
    let (width, height) = (canvas.width(), canvas.height());
    let mut painter = Painter { view, canvas, state, width, height };
    match ctl.role {
        Role::Mode => painter.mode(),
        Role::Nav(page) => painter.nav(page),
        Role::Switch(_) => painter.switch(ctl.row),
        Role::Segment(_) => painter.segment(),
        Role::Keys(_) => painter.keys(),
        Role::MacroDelete(_) => painter.icon_button(GLYPH_DELETE, view.pal.subtle_text),
        Role::Theme => painter.icon_button(if view.pal.dark { GLYPH_SUN } else { GLYPH_MOON }, view.pal.text),
        _ => painter.button(),
    }
}

pub fn paint_combo(view: &View, canvas: &mut Canvas, text: &str, focused: bool, hot: bool) {
    let look = ComboLook {
        pal: view.pal,
        text: view.fonts.text,
        icon: view.fonts.icon_tiny,
        dpi: view.dpi,
        backdrop: view.pal.card_bg,
        focused,
        hot,
    };
    dialog_kit::paint_combo_box(canvas, &look, text);
}

pub fn paint_combo_item(view: &View, canvas: &mut Canvas, text: &str, selected: bool) {
    dialog_kit::paint_pick(canvas, view.pal, view.fonts.text, view.dpi, text, selected);
}

pub fn thumb(view: &View, width: i32, height: i32) -> Option<RECT> {
    let overflow = view.plan.height - height;
    if overflow <= 0 {
        return None;
    }
    let track = height - view.s(16);
    let length = (track * height / view.plan.height).max(view.s(32)).min(track);
    let top = view.s(8) + (track - length) * view.scroll / overflow;
    Some(rect(width - view.s(9), top, view.s(4), length))
}

pub fn paint_host(view: &View, canvas: &mut Canvas, focus: HWND) {
    let (width, height) = (canvas.width(), canvas.height());
    let focused = |role: Role| view.ctl_of(role).is_some_and(|ctl| ctl.hwnd == focus);
    let ring = view.s(2).max(2) as f32;
    canvas.fill(view.pal.window_bg);
    canvas.fill_rect(0, 0, view.s(super::layout::NAV_WIDTH), height, view.pal.nav_bg);
    let search = shape_of(&view.plan.search, view.s(8));
    canvas.boxed(search, view.pal.card_bg, view.pal.border);
    if focused(Role::Search) {
        canvas.ring(search, ring, view.pal.accent);
    }
    let moved = |rc: &RECT| RECT { top: rc.top - view.scroll, bottom: rc.bottom - view.scroll, ..*rc };
    for deco in view.plan.decos.iter() {
        if let Deco::Card(rc) = deco {
            canvas.boxed(shape_of(&moved(rc), view.s(12)), view.pal.card_bg, view.pal.border);
        }
    }
    for deco in view.plan.decos.iter() {
        match deco {
            Deco::Card(_) => {}
            Deco::Line(rc) => {
                let rc = moved(rc);
                canvas.fill_rect(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, view.pal.border);
            }
            Deco::Track(rc) => canvas.shape(shape_of(&moved(rc), view.s(8)), view.pal.input_bg),
            Deco::Field(rc) => {
                let field = shape_of(&moved(rc), view.s(8));
                canvas.boxed(field, view.pal.input_bg, view.pal.border);
                if focused(Role::Try) {
                    canvas.ring(field, ring, view.pal.accent);
                }
            }
            Deco::Chip(rc, text) => key_chip(view, canvas, moved(rc), text),
        }
    }
    if let Some(rc) = thumb(view, width, height) {
        canvas.shape(shape_of(&rc, view.s(2)), view.pal.switch_off);
    }
}
