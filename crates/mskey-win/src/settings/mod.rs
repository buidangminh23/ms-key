mod actions;
mod controls;
mod events;
mod layout;
pub mod model;
#[cfg(test)]
mod model_tests;
mod paint;
#[cfg(test)]
pub mod render;
mod rows;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_more;
pub mod try_field;

use std::cell::{Cell, RefCell};
use std::ptr;
use std::rc::Rc;

use mskey_core::{Config, HotkeyAction, MacroEntry};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, HBRUSH, HFONT, RDW_ALLCHILDREN, RDW_INVALIDATE, RedrawWindow,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, IsWindowVisible, SendMessageW};

use crate::canvas::line_height;
use crate::dialog_helpers::{scale_px, window_dpi, write_window_text};
use crate::state::with_state;
use crate::theme::{ThemePalette, UI_FACE, apply_dwm_dark_titlebar, icon_face, palette_for, raw_font, strong_face};

pub use events::{handle_message, pre_translate};
pub use layout::Plan;
use model::{Choice, Cmd, Facts, Page, Scope, Toggle, UpdateUi, scope_of};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Mode,
    Search,
    Nav(Page),
    Theme,
    Empty,
    Heading,
    Label,
    Sub,
    Switch(Toggle),
    Combo(Choice),
    Segment(usize),
    Keys(HotkeyAction),
    Try,
    MacroDelete(usize),
    Button(Cmd),
}

#[derive(Clone, Copy)]
pub struct Ctl {
    pub id: u16,
    pub hwnd: HWND,
    pub role: Role,
    pub row: usize,
}

pub const WM_SETTINGS_CMD: u32 = 0x8010;
pub const WM_SETTINGS_FOCUS: u32 = 0x8011;
pub const DESIGN_SIZE: (i32, i32) = (720, 640);
pub const MIN_SIZE: (i32, i32) = (640, 480);

pub struct Fonts {
    pub text: HFONT,
    pub strong: HFONT,
    pub heading: HFONT,
    pub small: HFONT,
    pub chip: HFONT,
    pub big: HFONT,
    pub cap: HFONT,
    pub icon: HFONT,
    pub icon_small: HFONT,
    pub icon_tiny: HFONT,
}

#[derive(Clone, Copy)]
pub struct Lines {
    pub text: i32,
    pub small: i32,
    pub heading: i32,
    pub big: i32,
}

impl Fonts {
    fn new(dpi: i32) -> Self {
        let s = |px: i32| scale_px(px, dpi);
        let (icons, (strong, weight)) = (icon_face(), strong_face());
        Self {
            text: raw_font(UI_FACE, s(14), 400),
            strong: raw_font(strong, s(14), weight),
            heading: raw_font(strong, s(13), weight),
            small: raw_font(UI_FACE, s(12), 400),
            chip: raw_font(UI_FACE, s(12), 400),
            big: raw_font(UI_FACE, s(22), 400),
            cap: raw_font(strong, s(22), weight),
            icon: raw_font(icons, s(18), 400),
            icon_small: raw_font(icons, s(16), 400),
            icon_tiny: raw_font(icons, s(10), 400),
        }
    }

    fn lines(&self) -> Lines {
        Lines {
            text: line_height(self.text),
            small: line_height(self.small),
            heading: line_height(self.heading),
            big: line_height(self.big),
        }
    }

    fn delete(&self) {
        for font in [
            self.text, self.strong, self.heading, self.small, self.chip, self.big, self.cap, self.icon,
            self.icon_small, self.icon_tiny,
        ] {
            unsafe { DeleteObject(font) };
        }
    }
}

pub struct Brushes {
    pub window: HBRUSH,
    pub nav: HBRUSH,
    pub card: HBRUSH,
    pub input: HBRUSH,
}

impl Brushes {
    fn new(pal: ThemePalette) -> Self {
        unsafe {
            Self {
                window: CreateSolidBrush(pal.window_bg),
                nav: CreateSolidBrush(pal.nav_bg),
                card: CreateSolidBrush(pal.card_bg),
                input: CreateSolidBrush(pal.input_bg),
            }
        }
    }

    fn delete(&self) {
        for brush in [self.window, self.nav, self.card, self.input] {
            unsafe { DeleteObject(brush) };
        }
    }
}

pub struct View {
    pub host: HWND,
    pub dpi: i32,
    pub pal: ThemePalette,
    pub fonts: Fonts,
    pub lines: Lines,
    pub brushes: Brushes,
    pub ctls: Rc<Vec<Ctl>>,
    pub cfg: Config,
    pub vietnamese: bool,
    pub elevated: bool,
    pub page: Page,
    pub query: String,
    pub scroll: i32,
    pub plan: Rc<Plan>,
    pub update: UpdateUi,
    pub save_error: Option<String>,
    pub deleted: Vec<(usize, MacroEntry)>,
    pub drag: Option<(i32, i32)>,
}

impl View {
    pub fn s(&self, px: i32) -> i32 {
        scale_px(px, self.dpi)
    }

    pub fn facts(&self) -> Facts<'_> {
        Facts {
            cfg: &self.cfg,
            elevated: self.elevated,
            save_error: self.save_error.as_deref(),
            deleted_macro: self.deleted.last().map(|(_, entry)| entry.shortcut.as_str()),
            update: &self.update,
        }
    }

    pub fn scope(&self) -> Scope {
        scope_of(self.page, &self.query)
    }

    pub fn searching(&self) -> bool {
        matches!(self.scope(), Scope::Search(_))
    }

    pub fn is_nav(&self, hwnd: HWND) -> bool {
        self.ctls.iter().any(|ctl| ctl.hwnd == hwnd && matches!(ctl.role, Role::Nav(_)))
    }

    pub fn ctl(&self, id: u16) -> Option<Ctl> {
        self.ctls.iter().find(|ctl| ctl.id == id).copied()
    }

    pub fn ctl_of(&self, role: Role) -> Option<Ctl> {
        self.ctls.iter().find(|ctl| ctl.role == role).copied()
    }
}

thread_local! {
    static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
    static KEYBOARD: Cell<bool> = const { Cell::new(false) };
    static HOT: Cell<HWND> = const { Cell::new(ptr::null_mut()) };
}

pub fn with_view<R>(read: impl FnOnce(&View) -> R) -> Option<R> {
    VIEW.with(|slot| slot.try_borrow().ok()?.as_ref().map(read))
}

fn with_view_mut<R>(change: impl FnOnce(&mut View) -> R) -> Option<R> {
    VIEW.with(|slot| slot.try_borrow_mut().ok()?.as_mut().map(change))
}

fn is_host(host: HWND) -> bool {
    with_view(|view| view.host == host).unwrap_or(false)
}

#[derive(Default)]
pub struct Options {
    pub dpi: Option<i32>,
    pub elevated: Option<bool>,
}

pub fn create(host: HWND, options: Options) {
    let dpi = options.dpi.unwrap_or_else(|| window_dpi(host));
    let (cfg, vietnamese) = with_state(|st| (st.engine.config().clone(), st.effective_vietnamese()));
    let pal = palette_for(cfg.theme);
    let fonts = Fonts::new(dpi);
    let lines = fonts.lines();
    let ctls = Rc::new(controls::create_all(host));
    controls::set_fonts(&ctls, &fonts, dpi);
    controls::retheme(&ctls, pal);
    apply_dwm_dark_titlebar(host, pal.dark);
    let view = View {
        host,
        dpi,
        pal,
        fonts,
        lines,
        brushes: Brushes::new(pal),
        ctls,
        cfg,
        vietnamese,
        elevated: options.elevated.unwrap_or_else(crate::platform::is_elevated),
        page: Page::Typing,
        query: String::new(),
        scroll: 0,
        plan: Rc::new(Plan::default()),
        update: UpdateUi::default(),
        save_error: None,
        deleted: Vec::new(),
        drag: None,
    };
    VIEW.with(|slot| *slot.borrow_mut() = Some(view));
    refresh(host);
}

pub fn destroy(host: HWND) {
    if !is_host(host) {
        return;
    }
    try_field::forget(host);
    if let Some(view) = VIEW.with(|slot| slot.try_borrow_mut().ok().and_then(|mut view| view.take())) {
        view.fonts.delete();
        view.brushes.delete();
    }
}

pub fn refresh(host: HWND) {
    if !is_host(host) {
        return;
    }
    let (cfg, vietnamese) = with_state(|st| (st.engine.config().clone(), st.effective_vietnamese()));
    let save_error = crate::platform::save_error();
    try_field::set_config(&cfg);
    let rethemed = with_view_mut(|view| {
        let pal = palette_for(cfg.theme);
        let rethemed = (pal != view.pal).then_some(pal);
        if let Some(pal) = rethemed {
            view.brushes.delete();
            view.brushes = Brushes::new(pal);
            view.pal = pal;
        }
        let recoloured = rethemed.is_some() || view.vietnamese != vietnamese;
        view.cfg = cfg;
        view.vietnamese = vietnamese;
        view.save_error = save_error;
        (rethemed, view.ctls.clone(), recoloured)
    });
    if let Some((Some(pal), ctls, _)) = &rethemed {
        apply_dwm_dark_titlebar(host, pal.dark);
        controls::retheme(ctls, *pal);
    }
    controls::sync_values();
    relayout(host);
    redraw(host);
    if matches!(rethemed, Some((_, _, true))) {
        recolour_caret();
    }
}

fn recolour_caret() {
    if let Some(field) = with_view(|view| view.ctl_of(Role::Try)).flatten()
        && unsafe { GetFocus() } == field.hwnd
    {
        try_field::show_accent_caret(field.hwnd);
    }
}

pub fn redraw(host: HWND) {
    unsafe { RedrawWindow(host, ptr::null(), ptr::null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN) };
}

fn client_size(host: HWND) -> (i32, i32) {
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(host, &mut rc) };
    (rc.right, rc.bottom)
}

fn relayout(host: HWND) {
    let (width, height) = client_size(host);
    let Some(plan) = with_view(|view| layout::plan(view, width)) else {
        return;
    };
    let applied = with_view_mut(|view| {
        view.scroll = view.scroll.clamp(0, (plan.height - height).max(0));
        view.plan = Rc::new(plan);
        (view.ctls.clone(), view.plan.clone(), view.scroll, view.dpi)
    });
    if let Some((ctls, plan, scroll, dpi)) = applied {
        controls::apply(host, &ctls, &plan, scroll, dpi);
    }
}

fn scroll_to(host: HWND, wanted: i32) {
    let (_, height) = client_size(host);
    let moved = with_view_mut(|view| {
        let next = wanted.clamp(0, (view.plan.height - height).max(0));
        let moved = next != view.scroll;
        view.scroll = next;
        moved.then(|| (view.ctls.clone(), view.plan.clone(), next, view.dpi))
    });
    if let Some(Some((ctls, plan, scroll, dpi))) = moved {
        controls::apply(host, &ctls, &plan, scroll, dpi);
        redraw(host);
    }
}

fn reveal(host: HWND, control: HWND) {
    let (_, height) = client_size(host);
    let target = with_view(|view| {
        let ctl = view.ctls.iter().find(|ctl| ctl.hwnd == control)?;
        if !layout::scrolls(ctl.id) {
            return None;
        }
        let rc = view.plan.place_of(ctl.id)?;
        let margin = view.s(24);
        let (top, bottom) = (rc.top - margin - view.lines.heading - view.s(8), rc.bottom + margin);
        if top < view.scroll {
            Some(top)
        } else if bottom > view.scroll + height {
            Some((bottom - height).min(top))
        } else {
            None
        }
    });
    if let Some(Some(wanted)) = target {
        scroll_to(host, wanted);
    }
}

pub fn open_page(host: HWND, page: Page) {
    let Some(search) = with_view(|view| view.ctl_of(Role::Search)).flatten() else {
        return;
    };
    with_view_mut(|view| {
        if view.page != page {
            view.deleted.clear();
        }
        view.page = page;
        view.query.clear();
        view.scroll = 0;
    });
    write_window_text(search.hwnd, "");
    controls::sync_values();
    relayout(host);
    redraw(host);
    events::follow_page(page);
}

fn search_changed(host: HWND, typed: String) {
    let changed = with_view_mut(|view| {
        let changed = view.query != typed;
        view.query = typed;
        if changed {
            view.scroll = 0;
        }
        changed
    });
    if changed == Some(true) {
        controls::sync_nav();
        relayout(host);
        redraw(host);
    }
}

fn focus(host: HWND, role: Role) {
    if let Some(ctl) = with_view(|view| view.ctl_of(role)).flatten()
        && unsafe { IsWindowVisible(ctl.hwnd) } != 0
    {
        unsafe { SetFocus(ctl.hwnd) };
        reveal(host, ctl.hwnd);
    }
}

pub fn focus_search(host: HWND) {
    focus(host, Role::Search);
    if let Some(search) = with_view(|view| view.ctl_of(Role::Search)).flatten() {
        unsafe { SendMessageW(search.hwnd, windows_sys::Win32::UI::Controls::EM_SETSEL, 0, -1) };
    }
}

pub fn focus_try_field(host: HWND) {
    open_page(host, Page::Typing);
    focus(host, Role::Try);
}

pub fn set_dpi(host: HWND, dpi: i32) {
    if dpi <= 0 || with_view(|view| view.host != host || view.dpi == dpi).unwrap_or(true) {
        return;
    }
    let fonts = Fonts::new(dpi);
    let lines = fonts.lines();
    let swapped = with_view_mut(|view| {
        view.dpi = dpi;
        view.lines = lines;
        (std::mem::replace(&mut view.fonts, fonts), view.ctls.clone())
    });
    if let Some((old, ctls)) = swapped {
        with_view(|view| controls::set_fonts(&ctls, &view.fonts, dpi));
        old.delete();
    }
    relayout(host);
    redraw(host);
    recolour_caret();
}

pub fn set_update_ui(host: HWND, busy: bool, button: &str, status: &str) {
    if !is_host(host) {
        return;
    }
    let next = UpdateUi { busy, button: button.to_string(), status: status.to_string() };
    let target = with_view_mut(|view| {
        view.update = next;
        view.ctl_of(Role::Button(model::Cmd::CheckUpdate))
    });
    if let Some(Some(ctl)) = target {
        unsafe { EnableWindow(ctl.hwnd, i32::from(!busy)) };
    }
    relayout(host);
    redraw(host);
}
