use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::HFONT;

use super::View;
use super::model::{Choice, Facts, Info, Kind, Page, ROWS, Row, Section, hotkey_of, sections, unprefixed};
use crate::canvas::text_width;
use crate::dialog_helpers::format_hotkey;
use crate::dialog_kit::{chip_width, key_parts};

pub const NAV_WIDTH: i32 = 184;
pub const ID_MODE: u16 = 100;
pub const ID_SEARCH: u16 = 101;
pub const ID_NAV: u16 = 110;
pub const ID_THEME: u16 = 500;
pub const ID_EMPTY: u16 = 501;
pub const ID_ROWS: u16 = 1000;
pub const PART_HEADING: u16 = 0;
pub const PART_LABEL: u16 = 1;
pub const PART_SUB: u16 = 2;
pub const PART_MAIN: u16 = 3;
pub const PART_BUTTON: u16 = 4;
pub const PART_SEGMENT: u16 = 8;

pub fn row_id(row: usize, part: u16) -> u16 {
    ID_ROWS + row as u16 * 16 + part
}

pub fn scrolls(id: u16) -> bool {
    id >= ID_THEME
}

pub fn heading_row(row: usize) -> usize {
    let wanted = &ROWS[row];
    ROWS.iter().position(|other| other.page == wanted.page && other.group == wanted.group).unwrap_or(row)
}

pub enum Deco {
    Card(RECT),
    Line(RECT),
    Track(RECT),
    Field(RECT),
    Chip(RECT, String),
}

pub struct Plan {
    pub places: Vec<(u16, RECT)>,
    pub texts: Vec<(u16, String)>,
    pub shown: Vec<(u16, String)>,
    pub decos: Vec<Deco>,
    pub search: RECT,
    pub height: i32,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            places: Vec::new(),
            texts: Vec::new(),
            shown: Vec::new(),
            decos: Vec::new(),
            search: rect(0, 0, 0, 0),
            height: 0,
        }
    }
}

impl Plan {
    pub fn place_of(&self, id: u16) -> Option<RECT> {
        self.places.binary_search_by_key(&id, |(placed, _)| *placed).ok().map(|at| self.places[at].1)
    }

    fn place(&mut self, id: u16, x: i32, y: i32, w: i32, h: i32) {
        self.places.push((id, rect(x, y, w, h)));
    }

    pub fn shown_of(&self, id: u16) -> Option<&str> {
        self.shown.iter().find(|(known, _)| *known == id).map(|(_, text)| text.as_str())
    }

    fn text(&mut self, id: u16, text: String) {
        self.texts.push((id, text));
    }

    fn named(&mut self, id: u16, name: String, shown: String) {
        self.texts.push((id, name));
        self.shown.push((id, shown));
    }
}

pub fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

fn keys_width(view: &View, shown: &str) -> i32 {
    let parts = key_parts(shown);
    let chips: i32 = parts.iter().map(|part| chip_width(view.fonts.chip, view.dpi, part)).sum();
    chips + view.s(4) * (parts.len() as i32 - 1) + view.s(6)
}

struct Builder<'a> {
    view: &'a View,
    facts: Facts<'a>,
    plan: Plan,
}

struct Item {
    id: u16,
    width: i32,
    shrinks: bool,
}

impl Builder<'_> {
    fn s(&self, px: i32) -> i32 {
        self.view.s(px)
    }

    fn width(&self, text: &str, font: HFONT) -> i32 {
        text_width(text, font)
    }

    fn nav(&mut self) {
        let s = |px: i32| self.view.s(px);
        let line = self.view.lines.text;
        self.plan.place(ID_MODE, s(8), s(8), s(168), s(64));
        self.plan.search = rect(s(8), s(80), s(168), s(32));
        self.plan.place(ID_SEARCH, s(18), s(80) + (s(32) - line) / 2, s(148), line);
        for page in Page::ALL {
            let at = page.index() as i32;
            self.plan.place(ID_NAV + at as u16, s(8), s(124) + s(40) * at, s(168), s(36));
        }
    }

    fn section(&mut self, section: &Section, left: i32, right: i32, top: i32) -> i32 {
        let first = section.rows[0];
        let lines = self.view.lines;
        let card_top = if section.title.is_empty() {
            top
        } else {
            let id = row_id(heading_row(first), PART_HEADING);
            self.plan.place(id, left, top, right - left - self.s(40), lines.heading);
            self.plan.text(id, section.title.clone());
            top + lines.heading + self.s(8)
        };
        let mut y = card_top + 1;
        for (at, row) in section.rows.iter().enumerate() {
            if at > 0 {
                self.plan.decos.push(Deco::Line(rect(left + 1, y, right - left - 2, 1)));
                y += 1;
            }
            y += self.row(*row, left + self.s(16), right - self.s(16), y);
        }
        y += 1;
        self.plan.decos.push(Deco::Card(rect(left, card_top, right - left, y - card_top)));
        y
    }

    fn row(&mut self, idx: usize, x0: i32, x1: i32, y: i32) -> i32 {
        let row = &ROWS[idx];
        match row.kind {
            Kind::Toggle(_) => {
                let height = self.row_height(!row.sub.is_empty());
                self.plan.place(row_id(idx, PART_MAIN), x0, y, x1 - x0 + self.s(4), height);
                height
            }
            Kind::Try => {
                let big = self.view.lines.big;
                self.plan.decos.push(Deco::Field(rect(x0, y + self.s(16), x1 - x0, self.s(56))));
                let top = y + self.s(16) + (self.s(56) - big) / 2;
                self.plan.place(row_id(idx, PART_MAIN), x0 + self.s(16), top, x1 - x0 - self.s(32), big);
                self.s(88)
            }
            Kind::Segments => self.segments(idx, x0, x1, y),
            Kind::Macro(slot) => self.macro_row(idx, slot, x0, x1, y),
            _ => self.labelled(idx, row, x0, x1, y),
        }
    }

    fn row_height(&self, two_lines: bool) -> i32 {
        let lines = self.view.lines;
        if two_lines {
            self.s(48).max(lines.text + lines.small + self.s(8))
        } else {
            self.s(44).max(lines.text + self.s(12))
        }
    }

    fn segments(&mut self, idx: usize, x0: i32, x1: i32, y: i32) -> i32 {
        let track = rect(x0 - self.s(8), y + self.s(8), x1 - x0 + self.s(16), self.s(40));
        self.plan.decos.push(Deco::Track(track));
        let labels = Choice::Method.options(self.facts.cfg);
        let widths: Vec<i32> = labels.iter().map(|label| self.width(label, self.view.fonts.strong)).collect();
        let inner = track.right - track.left - self.s(8);
        let spare = ((inner - widths.iter().sum::<i32>()) / labels.len() as i32).max(self.s(6));
        let mut x = track.left + self.s(4);
        for (at, width) in widths.iter().enumerate() {
            let last = at + 1 == widths.len();
            let item = if last { track.right - self.s(4) - x } else { width + spare };
            self.plan.place(row_id(idx, PART_SEGMENT + at as u16), x, track.top + self.s(4), item.max(1), self.s(32));
            x += item;
        }
        self.s(56)
    }

    fn macro_row(&mut self, idx: usize, slot: usize, x0: i32, x1: i32, y: i32) -> i32 {
        let height = self.row_height(false);
        let Some(entry) = self.facts.cfg.macros.get(slot) else {
            return height;
        };
        let chip = chip_width(self.view.fonts.chip, self.view.dpi, &entry.shortcut).min(self.s(96));
        self.plan.decos.push(Deco::Chip(rect(x0, y + (height - self.s(26)) / 2, chip, self.s(26)), entry.shortcut.clone()));
        let text_left = x0 + self.s(108);
        let text = self.view.lines.text;
        let label = row_id(idx, PART_LABEL);
        self.plan.place(label, text_left, y + (height - text) / 2, (x1 - self.s(44) - text_left).max(1), text);
        self.plan.text(label, self.facts.label(&ROWS[idx]));
        let delete = row_id(idx, PART_MAIN);
        self.plan.place(delete, x1 - self.s(32), y + (height - self.s(32)) / 2, self.s(32), self.s(32));
        self.plan.text(delete, unprefixed(&format!("Xoá {}", entry.shortcut)));
        height
    }

    fn items(&mut self, idx: usize, row: &Row) -> Vec<Item> {
        let mut items = Vec::new();
        let main = row_id(idx, PART_MAIN);
        match row.kind {
            Kind::Choice(_) => items.push(Item { id: main, width: self.s(176), shrinks: true }),
            Kind::Keys(action) => {
                let shown = format_hotkey(hotkey_of(self.facts.cfg, action));
                items.push(Item { id: main, width: keys_width(self.view, &shown), shrinks: false });
                self.plan.named(main, format!("{}, {shown}", row.label), shown);
            }
            _ => {}
        }
        for (at, cmd) in row.buttons.iter().enumerate() {
            if !self.facts.shows_button(*cmd) {
                continue;
            }
            let label = self.facts.button_label(*cmd);
            let id = row_id(idx, PART_BUTTON + at as u16);
            let width = self.width(&label, self.view.fonts.text) + self.s(26);
            items.push(Item { id, width, shrinks: false });
            self.plan.named(id, self.facts.button_name(*cmd, row), label);
        }
        items
    }

    fn labelled(&mut self, idx: usize, row: &Row, x0: i32, x1: i32, y: i32) -> i32 {
        let (label, sub) = (self.facts.label(row), self.facts.sub(row));
        let mut items = self.items(idx, row);
        let (gap, lines) = (self.s(8), self.view.lines);
        let total = |items: &[Item]| items.iter().map(|item| item.width).sum::<i32>() + gap * (items.len() as i32 - 1).max(0);
        let wanted = self.width(&label, self.view.fonts.text).max(self.width(&sub, self.view.fonts.small));
        let needed = wanted.min(self.s(120));
        let room = |items: &[Item]| x1 - x0 - total(items) - self.s(16);
        let short = needed - room(&items);
        if short > 0
            && let Some(item) = items.iter_mut().find(|item| item.shrinks)
        {
            item.width = (item.width - short).max(self.s(120));
        }
        let wraps = room(&items) < needed.min(self.s(72));
        let first = self.row_height(!sub.is_empty());
        let label_width = if wraps { x1 - x0 } else { room(&items).max(1) };
        let block = if sub.is_empty() { lines.text } else { lines.text + lines.small };
        let text_top = y + (first - block) / 2;
        self.plan.place(row_id(idx, PART_LABEL), x0, text_top, label_width, lines.text);
        self.plan.text(row_id(idx, PART_LABEL), label);
        if !sub.is_empty() {
            self.plan.place(row_id(idx, PART_SUB), x0, text_top + lines.text, label_width, lines.small);
            self.plan.text(row_id(idx, PART_SUB), sub);
        }
        let control = self.s(32);
        if !wraps {
            let ring_room = if matches!(row.kind, Kind::Keys(_)) { self.s(3) } else { 0 };
            let mut x = x1 - total(&items) + ring_room;
            for item in &items {
                self.plan.place(item.id, x, y + (first - control) / 2, item.width, control);
                x += item.width + gap;
            }
            return first;
        }
        let (mut x, mut top) = (x0, y + first - self.s(4));
        for item in &items {
            let width = item.width.min(x1 - x0);
            if x > x0 && x + width > x1 {
                x = x0;
                top += control + gap;
            }
            self.plan.place(item.id, x, top, width, control);
            x += width + gap;
        }
        top + control + self.s(8) - y
    }
}

pub fn plan(view: &View, client_width: i32) -> Plan {
    let facts = view.facts();
    let found: Vec<Section> = sections(&view.scope(), &facts);
    let mut builder = Builder { view, facts, plan: Plan::default() };
    builder.nav();
    let s = |px: i32| view.s(px);
    let left = s(NAV_WIDTH) + s(24);
    let right = (client_width - s(24)).max(left + s(240));
    builder.plan.place(ID_THEME, right - s(28), s(18), s(28), s(28));
    let untitled = found.first().is_some_and(|section| section.title.is_empty());
    let mut y = if untitled { s(54) } else { s(24) };
    for section in &found {
        y = builder.section(section, left, right, y) + s(24);
    }
    let banner = |row: &usize| ROWS[*row].kind == Kind::Plain(Info::SaveError);
    if found.iter().all(|section| section.rows.iter().all(banner)) {
        let (top, height) = (y + view.lines.heading + s(8), s(44) + 2);
        builder.plan.decos.push(Deco::Card(rect(left, top, right - left, height)));
        let text = view.lines.text;
        builder.plan.place(ID_EMPTY, left + s(16), top + (height - text) / 2, right - left - s(32), text);
        y = top + height + s(24);
    }
    let mut plan = builder.plan;
    plan.height = y;
    plan.places.sort_by_key(|(id, _)| *id);
    plan
}
