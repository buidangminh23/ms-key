const ICONS: [(&str, &str, &str); 12] = [
    (
        "keyboard",
        "input-keyboard-symbolic",
        r#"<rect x="2.5" y="6" width="19" height="12" rx="2.5"/><path d="M6.5 10h.01M10 10h.01M14 10h.01M17.5 10h.01M6.5 14h.01M17.5 14h.01M10 14h4"/>"#,
    ),
    (
        "spelling",
        "tools-check-spelling-symbolic",
        r#"<path d="M3 17.5 7 7l4 10.5M4.6 13.5h4.8M14 17.5v-9M14 12.2c.6-1 1.6-1.6 2.8-1.6 1.9 0 3.2 1.5 3.2 3.5s-1.3 3.5-3.2 3.5c-1.2 0-2.2-.6-2.8-1.6M5 4.5h4"/>"#,
    ),
    ("bolt", "starred-symbolic", r#"<path d="M13 3 5 13.5h6L10 21l9-11.5h-6z"/>"#),
    (
        "command",
        "preferences-desktop-keyboard-shortcuts-symbolic",
        r#"<path d="M9 9h6v6H9zM9 9V7a2 2 0 1 0-2 2zM15 9h2a2 2 0 1 0-2-2zM15 15v2a2 2 0 1 0 2-2zM9 15H7a2 2 0 1 0 2 2z"/>"#,
    ),
    (
        "apps",
        "view-app-grid-symbolic",
        r#"<rect x="4" y="4" width="6.5" height="6.5" rx="1.5"/><rect x="4" y="13.5" width="6.5" height="6.5" rx="1.5"/><rect x="13.5" y="13.5" width="6.5" height="6.5" rx="1.5"/><path d="M16.75 4.5v6M13.75 7.5h6"/>"#,
    ),
    (
        "gear",
        "emblem-system-symbolic",
        r#"<circle cx="12" cy="12" r="3"/><path d="M12 3.2l1.5 2.5 2.9-.6.9 2.8 2.7 1.2-1.1 2.9 1.1 2.9-2.7 1.2-.9 2.8-2.9-.6-1.5 2.5-1.5-2.5-2.9.6-.9-2.8-2.7-1.2L5.1 12 4 9.1l2.7-1.2.9-2.8 2.9.6z"/>"#,
    ),
    (
        "sun",
        "weather-clear-symbolic",
        r#"<circle cx="12" cy="12" r="3.6"/><path d="M12 3.5v2M12 18.5v2M3.5 12h2M18.5 12h2M6 6l1.4 1.4M16.6 16.6 18 18M6 18l1.4-1.4M16.6 7.4 18 6"/>"#,
    ),
    ("moon", "weather-clear-night-symbolic", r#"<path d="M19.5 14.2A7.8 7.8 0 0 1 9.8 4.5a7.8 7.8 0 1 0 9.7 9.7z"/>"#),
    (
        "trash",
        "user-trash-symbolic",
        r#"<path d="M5 7h14M10 7V4.5h4V7M7 7l.8 12.5h8.4L17 7M10.5 10.5v6M13.5 10.5v6"/>"#,
    ),
    ("close", "window-close-symbolic", r#"<path d="M6.5 6.5l11 11M17.5 6.5l-11 11"/>"#),
    ("search", "edit-find-symbolic", r#"<circle cx="10.5" cy="10.5" r="5.5"/><path d="M15 15l5 5"/>"#),
    ("chevron", "pan-down-symbolic", r#"<path d="M6.5 9.5 12 15l5.5-5.5"/>"#),
];

pub fn icon_names() -> impl Iterator<Item = &'static str> {
    ICONS.iter().map(|(name, _, _)| *name)
}

pub fn icon_svg(name: &str, colour: &str) -> Option<String> {
    let (_, _, body) = ICONS.iter().find(|(known, _, _)| *known == name)?;
    Some(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="{colour}" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
    ))
}

pub fn fallback_icon_name(name: &str) -> &'static str {
    ICONS.iter().find(|(known, _, _)| *known == name).map_or("image-missing-symbolic", |(_, themed, _)| *themed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_model::Page;

    #[test]
    fn every_page_has_a_drawn_icon_in_the_asked_colour() {
        for page in Page::ALL {
            let svg = icon_svg(page.icon(), "#D13438").unwrap_or_else(|| panic!("{} has no icon", page.icon()));
            assert!(svg.contains(r##"stroke="#D13438""##) && svg.ends_with("</svg>"));
            assert!(fallback_icon_name(page.icon()).ends_with("-symbolic"));
        }
        assert_eq!(icon_svg("unknown", "#000000"), None);
        assert_eq!(icon_names().count(), 12);
    }
}
