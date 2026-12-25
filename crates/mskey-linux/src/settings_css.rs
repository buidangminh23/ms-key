pub struct Palette {
    pub page: &'static str,
    pub nav: &'static str,
    pub card: &'static str,
    pub line: &'static str,
    pub text: &'static str,
    pub sub: &'static str,
    pub hover: &'static str,
    pub sel: &'static str,
    pub key: &'static str,
    pub keyline: &'static str,
    pub off: &'static str,
    pub vi: &'static str,
    pub en: &'static str,
    pub vi_icon: &'static str,
    pub focus: &'static str,
}

pub const LIGHT: Palette = Palette {
    page: "#F6F5F3",
    nav: "#ECEAE6",
    card: "#FFFFFF",
    line: "#DEDBD5",
    text: "#1F1D1A",
    sub: "#66625B",
    hover: "#E3E0DA",
    sel: "#FFFFFF",
    key: "#FFFFFF",
    keyline: "#C9C5BD",
    off: "#8D887F",
    vi: "#D13438",
    en: "#0067B8",
    vi_icon: "#D13438",
    focus: "#0067B8",
};

pub const DARK: Palette = Palette {
    page: "#1C1B1A",
    nav: "#151413",
    card: "#262523",
    line: "#3A3835",
    text: "#F2F0EC",
    sub: "#ABA69D",
    hover: "#2B2927",
    sel: "#33312E",
    key: "#33312E",
    keyline: "#55514B",
    off: "#77726A",
    vi: "#D13438",
    en: "#2B88D8",
    vi_icon: "#F2777A",
    focus: "#2B88D8",
};

impl Palette {
    pub fn of(dark: bool) -> &'static Self {
        if dark { &DARK } else { &LIGHT }
    }

    pub fn selected_icon(&self, vietnamese: bool) -> &'static str {
        if vietnamese { self.vi_icon } else { self.en }
    }

    fn named(&self, name: &str) -> Option<&'static str> {
        Some(match name {
            "page" => self.page,
            "nav" => self.nav,
            "card" => self.card,
            "line" => self.line,
            "text" => self.text,
            "sub" => self.sub,
            "hover" => self.hover,
            "sel" => self.sel,
            "key" => self.key,
            "keyline" => self.keyline,
            "off" => self.off,
            "vi" => self.vi,
            "en" => self.en,
            "focus" => self.focus,
            _ => return None,
        })
    }
}

const FLAT: &str =
    "background-image: none; box-shadow: none; text-shadow: none; -gtk-icon-shadow: none; transition: none;";

const SHEET: &str = r#"
* { outline-style: solid; outline-width: <2>; outline-offset: <2>; -gtk-outline-radius: <10>; }
* { outline-color: @focus; }
@define-color placeholder_text_color @sub;
.msk-win, .mskey-window { font-size: <14>; }
.msk-win, .mskey-window { background-color: @page; color: @text; }
.msk-win headerbar, .msk-win .msk-bar { FLAT border: none; border-radius: 0; min-height: <40>; padding: 0 <8> 0 <16>; }
.msk-win headerbar, .msk-win headerbar:backdrop, .msk-win .msk-bar { background-color: @nav; color: @text; }
.msk-win headerbar button { margin-top: <4>; margin-bottom: <4>; }
.msk-win .msk-title { font-weight: 600; }
.msk-win button.msk-ib { FLAT min-width: <32>; min-height: <32>; padding: 0; border: none; border-radius: <8>; }
.msk-win button.msk-ib { background-color: transparent; color: @text; }
.msk-win button.msk-ib:hover { background-color: @hover; }
.msk-win .msk-nav { padding: <8> <8> <16>; }
.msk-win .msk-nav { background-color: @nav; }
.msk-win button.msk-mode { FLAT min-height: <64>; padding: 0 <8>; border: none; border-radius: <8>; font-weight: 400; }
.msk-win button.msk-mode { background-color: transparent; color: @text; }
.msk-win button.msk-mode:hover { background-color: @hover; }
.msk-win .msk-cap { min-width: <44>; min-height: <38>; padding-top: <2>; border-radius: <8>; font-size: <22>; font-weight: 600; }
.msk-win .msk-cap { background-color: @vi; color: #FFFFFF; border-bottom: <4> solid rgba(0, 0, 0, 0.28); }
.msk-win.msk-en .msk-cap { background-color: @en; }
.msk-win .msk-strong { font-weight: 600; }
.msk-win .msk-sub, .mskey-window .msk-sub, .mskey-window .subtle-text { font-size: <12>; }
.msk-win .msk-sub, .mskey-window .msk-sub, .mskey-window .subtle-text { color: @sub; }
^.msk-win .msk-cap { border: 1px solid; }
^.msk-win button.msk-nv:checked, .msk-win button.msk-sg:checked { box-shadow: inset 0 0 0 <2> currentColor; }
.msk-win entry, .mskey-window entry { FLAT min-height: <30>; padding: 0 <8>; border: 1px solid; border-radius: <8>; }
.msk-win entry, .mskey-window entry { background-color: @card; color: @text; border-color: @line; caret-color: @text; }
.msk-win entry:focus, .mskey-window entry:focus { border-color: @focus; box-shadow: inset 0 0 0 1px @focus; }
.msk-win entry.msk-find { margin: <4> 0 <8>; }
.msk-win button.msk-nv { FLAT min-height: <34>; padding: 0 <12>; border: 1px solid; border-radius: <8>; font-weight: 400; }
.msk-win button.msk-nv { background-color: transparent; color: @text; border-color: transparent; }
.msk-win button.msk-nv:hover { background-color: @hover; }
.msk-win button.msk-nv:checked { font-weight: 600; }
.msk-win button.msk-nv:checked { background-color: @sel; border-color: @line; }
.msk-win scrolledwindow, .msk-win viewport { border: none; }
.msk-win scrolledwindow, .msk-win viewport { background-color: @page; }
.msk-win .msk-page { padding: <24>; }
.msk-win .msk-h, .mskey-window .msk-h { font-size: <13>; font-weight: 600; }
.msk-win .msk-h, .mskey-window .msk-h { color: @sub; }
.msk-win .msk-card, .mskey-window .msk-card { border: 1px solid; border-radius: <12>; }
.msk-win .msk-card, .mskey-window .msk-card { background-color: @card; border-color: @line; }
.msk-win .msk-row, .mskey-window .msk-row { min-height: <32>; padding: <6> <16>; }
.msk-win .msk-row.msk-keyrow { padding-right: <12>; }
.msk-win .msk-sep, .mskey-window .msk-sep { border-top: 1px solid; }
.msk-win .msk-sep, .mskey-window .msk-sep { border-top-color: @line; }
.msk-win .msk-none { color: @sub; }
~.msk-win switch { FLAT min-width: 0; min-height: 0; margin: 0; padding: 0; border: none; border-radius: <11>; font-size: 1px; }
.msk-win switch { background-color: @off; color: transparent; }
.msk-win switch:checked { background-color: @vi; }
.msk-win.msk-en switch:checked { background-color: @en; }
.msk-win switch.msk-kf { box-shadow: 0 0 0 <2> @card, 0 0 0 <4> @focus; }
~.msk-win switch image { min-width: 0; min-height: 0; -gtk-icon-transform: scale(0); }
~.msk-win switch slider { FLAT min-width: <16>; min-height: <16>; margin: <3> <2>; border: none; border-radius: <8>; outline-style: none; }
.msk-win switch slider { background-color: #FFFFFF; }
.msk-win switch:disabled, .msk-win button:disabled, .mskey-window button:disabled { opacity: 0.5; }
.msk-win combobox button, .mskey-window combobox button { FLAT min-height: <30>; padding: 0 <8> 0 <12>; border: 1px solid; border-radius: <8>; font-weight: 400; }
.msk-win combobox button, .mskey-window combobox button { background-color: @page; color: @text; border-color: @line; }
.msk-win combobox button:hover, .mskey-window combobox button:hover { background-color: @hover; }
.mskey-window combobox button { background-color: @card; }
menu { font-size: <14>; padding: <4> 0; }
menu { background-color: @card; color: @text; border: 1px solid @line; }
menu menuitem { min-height: <32>; padding: 0 <12>; }
menu menuitem { color: @text; }
menu menuitem:hover { background-color: @hover; color: @text; }
.msk-win button.msk-bt, .mskey-window button { FLAT min-height: <30>; padding: 0 <12>; border: 1px solid; border-radius: <8>; font-weight: 400; }
.msk-win button.msk-bt, .mskey-window button { background-color: @page; color: @text; border-color: @line; }
.msk-win button.msk-bt:hover, .mskey-window button:hover { background-color: @hover; }
.mskey-window button { background-color: @card; }
.mskey-window button.primary-btn { font-weight: 600; }
.mskey-window button.primary-btn { background-color: @text; color: @page; border-color: @text; }
.mskey-window button.primary-btn:hover { background-color: @sub; border-color: @sub; }
.msk-win button.msk-keys { FLAT min-height: 0; min-width: 0; padding: <4>; border: none; border-radius: <8>; }
.msk-win button.msk-keys { background-color: transparent; }
.msk-win button.msk-keys:hover { background-color: @hover; }
.msk-win .msk-kbd, .mskey-window .msk-kbd { font-size: <12>; font-weight: 400; min-width: <10>; min-height: <19>; padding: <3> <8> 0; border: 1px solid; border-bottom-width: <3>; border-radius: <6>; }
.msk-win .msk-kbd, .mskey-window .msk-kbd { background-color: @key; color: @text; border-color: @keyline; }
.msk-win .msk-dim { opacity: 0.55; }
.msk-win .msk-seg { margin: <8>; padding: <4>; border-radius: <8>; }
.msk-win .msk-seg { background-color: @page; }
.msk-win button.msk-sg { FLAT min-height: <30>; padding: 0 <4>; border: 1px solid; border-radius: <6>; font-weight: 400; }
.msk-win button.msk-sg { background-color: transparent; color: @text; border-color: transparent; }
.msk-win button.msk-sg:hover { background-color: @hover; }
.msk-win button.msk-sg:checked { font-weight: 600; }
.msk-win button.msk-sg:checked { background-color: @card; border-color: @line; }
.msk-win .msk-try { padding: <16>; }
.msk-win entry.msk-trybox { min-height: <54>; padding: 0 <16>; font-size: <22>; }
.msk-win entry.msk-trybox { background-color: @page; caret-color: @vi; }
.msk-win.msk-en entry.msk-trybox { caret-color: @en; }
.mskey-window scrolledwindow.msk-box { border: 1px solid; border-radius: <12>; }
.mskey-window scrolledwindow.msk-box { background-color: @card; border-color: @line; }
^.mskey-window scrolledwindow.msk-box viewport, .mskey-window scrolledwindow.msk-box textview, .mskey-window scrolledwindow.msk-box textview text, .mskey-window scrolledwindow.msk-box list { background-color: transparent; }
.mskey-window scrolledwindow.msk-box viewport, .mskey-window textview, .mskey-window textview text, .mskey-window list { background-color: transparent; color: @text; }
.mskey-window textview { padding: <8> <12>; }
.mskey-window list { padding: <4>; }
.mskey-window list row { min-height: <36>; padding: 0 <12>; border-radius: <8>; }
.mskey-window list row:selected { background-color: @hover; color: @text; }
.mskey-window entry.msk-one { padding: 0; }
.mskey-window .msk-note { font-size: <12>; font-weight: 600; }
"#;

pub fn hex_colour(red: f64, green: f64, blue: f64) -> String {
    let part = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02X}{:02X}{:02X}", part(red), part(green), part(blue))
}

fn scaled(value: &str, scale: f64) -> String {
    match value.parse::<f64>() {
        Ok(px) => format!("{}px", (px * scale).round().max(if px > 0.0 { 1.0 } else { 0.0 })),
        Err(_) => format!("{value}px"),
    }
}

fn is_colour_rule(line: &str) -> bool {
    line.contains('@') || line.contains('#') || line.contains("rgba(") || line.contains("transparent")
}

fn expand(line: &str, palette: &Palette, scale: f64) -> String {
    let mut out = String::with_capacity(line.len() + 64);
    let mut rest = line;
    while let Some(start) = rest.find(['<', '@']) {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        if rest.as_bytes()[start] == b'<' {
            let end = tail.find('>').unwrap_or(tail.len());
            out.push_str(&scaled(&tail[..end], scale));
            rest = tail.get(end + 1..).unwrap_or("");
        } else {
            let end = tail.find(|ch: char| !ch.is_ascii_alphanumeric()).unwrap_or(tail.len());
            rest = match palette.named(&tail[..end]) {
                Some(colour) => {
                    out.push_str(colour);
                    &tail[end..]
                }
                None => {
                    out.push('@');
                    tail
                }
            };
        }
    }
    out.push_str(rest);
    out
}

pub fn build_css(dark: bool, scale: f64, with_colours: bool) -> String {
    let palette = Palette::of(dark);
    SHEET
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| match (line.strip_prefix('^'), line.strip_prefix('~'), with_colours) {
            (Some(only_plain), _, false) => Some(only_plain),
            (Some(_), _, true) | (_, Some(_), false) => None,
            (_, Some(restyled), true) => Some(restyled),
            (None, None, true) => Some(line),
            (None, None, false) => (!is_colour_rule(line)).then_some(line),
        })
        .map(|line| expand(&line.replace("FLAT", FLAT), palette, scale))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn is_high_contrast_theme(name: &str) -> bool {
    name.to_ascii_lowercase().contains("highcontrast")
}

pub fn relative_luminance(hex: &str) -> f64 {
    let value = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    let channel = |shift: u32| {
        let part = f64::from((value >> shift) & 0xFF) / 255.0;
        if part <= 0.03928 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

pub fn contrast(a: &str, b: &str) -> f64 {
    let (x, y) = (relative_luminance(a), relative_luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_controls_keep_enough_contrast_in_both_themes() {
        for palette in [&LIGHT, &DARK] {
            for surface in [palette.page, palette.nav, palette.card, palette.sel] {
                assert!(contrast(palette.text, surface) >= 7.0, "{} on {surface}", palette.text);
                assert!(contrast(palette.sub, surface) >= 4.5, "{} on {surface}", palette.sub);
            }
            for accent in [palette.vi, palette.en, palette.off] {
                assert!(contrast(accent, palette.card) >= 3.0, "{accent} on {}", palette.card);
            }
            assert!(contrast("#FFFFFF", palette.vi) >= 4.5);
            assert!(contrast(palette.focus, palette.page) >= 3.0);
        }
    }

    #[test]
    fn only_the_dark_vietnamese_navigation_icon_leaves_the_accent() {
        assert_eq!((LIGHT.selected_icon(true), LIGHT.selected_icon(false)), ("#D13438", "#0067B8"));
        assert_eq!((DARK.selected_icon(true), DARK.selected_icon(false)), ("#F2777A", "#2B88D8"));
        assert!(contrast(DARK.selected_icon(true), DARK.sel) >= 4.5);
        for (dark, palette) in [(false, &LIGHT), (true, &DARK)] {
            assert_eq!(palette.vi, "#D13438");
            let css = build_css(dark, 1.0, true);
            assert!(css.contains(".msk-win .msk-cap { background-color: #D13438;"), "{css}");
            assert!(css.contains(".msk-win switch:checked { background-color: #D13438; }"), "{css}");
            assert!(!css.contains("#F2777A"), "{css}");
        }
    }

    #[test]
    fn lengths_follow_the_scale_and_no_side_stripe_is_used() {
        let css = build_css(false, 1.5, true);
        assert!(css.contains(".mskey-window .msk-row { min-height: 48px; padding: 9px 24px; }"), "{css}");
        assert!(css.contains("background-color: #F6F5F3; color: #1F1D1A;"));
        assert!(!css.contains('<') && !css.contains("FLAT") && !css.contains('~') && !css.contains('^'));
        assert_eq!(css.matches('@').count(), 1, "only the colour definition keeps an at sign");
        for banned in ["border-left", "border-right", "border-inline"] {
            assert!(!css.contains(banned), "{banned}");
        }
        assert!(build_css(true, 1.0, true).contains("#1C1B1A"));
    }

    #[test]
    fn a_high_contrast_theme_keeps_its_own_colours() {
        assert!(is_high_contrast_theme("HighContrastInverse"));
        assert!(!is_high_contrast_theme("Adwaita-dark"));
        let css = build_css(false, 1.0, false);
        assert!(!css.contains('#') && !css.contains("rgba("), "{css}");
        assert!(css.contains("min-height: 32px"));
    }

    #[test]
    fn a_theme_colour_becomes_a_hex_colour_for_the_icons() {
        assert_eq!(hex_colour(1.0, 1.0, 1.0), "#FFFFFF");
        assert_eq!(hex_colour(0.0, 0.5, 2.0), "#0080FF");
        assert_eq!(hex_colour(-1.0, 0.0, 0.2), "#000033");
    }

    #[test]
    fn placeholders_use_the_second_text_colour() {
        for (dark, palette) in [(false, &LIGHT), (true, &DARK)] {
            let css = build_css(dark, 1.0, true);
            assert!(css.contains(&format!("@define-color placeholder_text_color {};", palette.sub)), "{css}");
            for surface in [palette.card, palette.page] {
                assert!(contrast(palette.sub, surface) >= 4.5);
            }
        }
    }

    #[test]
    fn the_switch_shows_its_focus_ring_around_the_whole_control() {
        let css = build_css(false, 1.0, true);
        assert!(css.contains(".msk-win switch.msk-kf { box-shadow: 0 0 0 2px #FFFFFF, 0 0 0 4px #0067B8; }"), "{css}");
        let slider = css.lines().find(|line| line.starts_with(".msk-win switch slider { background-image")).unwrap();
        assert!(slider.contains("outline-style: none;"), "{slider}");
    }

    #[test]
    fn a_high_contrast_theme_draws_its_own_switch_and_marks_the_selection() {
        let plain = build_css(false, 1.5, false);
        for restyled in ["switch {", "switch slider", "switch image", "switch.msk-kf"] {
            assert!(!plain.contains(restyled), "{restyled} is still restyled:\n{plain}");
        }
        assert!(plain.contains(".msk-win .msk-cap { border: 1px solid; }"));
        assert!(plain.contains("button.msk-sg:checked { box-shadow: inset 0 0 0 3px currentColor; }"));
        assert!(!build_css(false, 1.5, true).contains("currentColor"));
    }

    #[test]
    fn icons_are_never_enlarged_from_a_small_bitmap() {
        for scale in [1.0, 1.5, 2.0] {
            let css = build_css(true, scale, true);
            assert!(!css.contains("-gtk-icon-transform: scale(1") && !css.contains("-gtk-icon-transform: scale(2"));
            assert!(!css.contains("titlebutton") && !css.contains("combobox arrow"));
        }
    }

    #[test]
    fn the_title_bar_is_forty_pixels_high() {
        let css = build_css(false, 1.0, true);
        assert!(css.contains("min-height: 40px; padding: 0 8px 0 16px;"));
        assert!(css.contains(".msk-win headerbar button { margin-top: 4px; margin-bottom: 4px; }"));
    }

    #[test]
    fn dialog_boxes_keep_their_round_corners() {
        let css = build_css(false, 1.0, true);
        assert!(css.contains(".mskey-window scrolledwindow.msk-box { background-color: #FFFFFF; border-color: #DEDBD5; }"));
        assert!(css.contains(".mskey-window list { background-color: transparent; color: #1F1D1A; }"), "{css}");
        assert!(!css.contains("frame"));
        let themed = build_css(false, 1.0, false);
        assert!(themed.contains(".mskey-window scrolledwindow.msk-box list { background-color: transparent; }"), "{themed}");
        assert!(!css.contains(".mskey-window scrolledwindow.msk-box list { background-color: transparent; }"));
    }
}
