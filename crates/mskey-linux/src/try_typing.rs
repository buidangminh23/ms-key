use mskey_core::{Config, Engine, EngineAction};

use crate::config_store::local_utc_offset_secs;
use crate::keyval::{
    KEY_BACKSPACE, KEY_ESCAPE, KEY_KP_ENTER, KEY_KP_TAB, KEY_RETURN, KEY_TAB, is_navigation_keyval,
    keyval_to_char,
};

pub fn wants_clipboard(cfg: &Config) -> bool {
    cfg.macros.iter().any(|entry| entry.enabled && entry.expansion.contains("{clipboard}"))
}

pub fn try_engine(cfg: Config, clipboard: Option<String>) -> Engine {
    let mut engine = Engine::new(cfg);
    engine.set_clock_offset_secs(i64::from(local_utc_offset_secs()));
    if clipboard.is_some() {
        engine.set_clipboard_text(clipboard);
    }
    engine
}

pub fn try_action(engine: &mut Engine, keyval: u32) -> Option<EngineAction> {
    match keyval {
        KEY_ESCAPE => Some(engine.process_escape()),
        KEY_BACKSPACE => Some(engine.process_backspace()),
        KEY_TAB | KEY_KP_TAB | KEY_RETURN | KEY_KP_ENTER => {
            let delimiter = if matches!(keyval, KEY_TAB | KEY_KP_TAB) { '\t' } else { '\n' };
            let action = engine.process_key(delimiter);
            if action == EngineAction::PassThrough {
                engine.reset_word();
            }
            Some(action)
        }
        _ if is_navigation_keyval(keyval) => {
            engine.reset_word();
            None
        }
        _ => Some(engine.process_key(keyval_to_char(keyval)?)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TryEdit {
    pub text: String,
    pub caret: usize,
}

pub fn apply_replace(shown: &TryEdit, backspaces: usize, insert: &str, cursor_left: usize) -> TryEdit {
    let chars: Vec<char> = shown.text.chars().collect();
    let caret = shown.caret.min(chars.len());
    let start = caret.saturating_sub(backspaces);
    let inserted = insert.chars().count();
    let text: String = chars[..start].iter().copied().chain(insert.chars()).chain(chars[caret..].iter().copied()).collect();
    TryEdit { text, caret: (start + inserted).saturating_sub(cursor_left.min(inserted)) }
}

pub fn is_tab_keyval(keyval: u32) -> bool {
    matches!(keyval, KEY_TAB | KEY_KP_TAB)
}

fn typed_delimiter(keyval: u32) -> Option<char> {
    match keyval {
        KEY_TAB | KEY_KP_TAB => Some('\t'),
        KEY_RETURN | KEY_KP_ENTER => Some('\n'),
        _ => None,
    }
}

pub fn single_line_insert(text: &str, cursor_left: usize, keyval: u32) -> (String, usize) {
    let (kept, cursor_left) = match typed_delimiter(keyval) {
        Some(delimiter) if text.ends_with(delimiter) => {
            (&text[..text.len() - delimiter.len_utf8()], cursor_left.saturating_sub(1))
        }
        _ => (text, cursor_left),
    };
    let shown = kept
        .chars()
        .map(|ch| match ch {
            '\n' => '↵',
            '\t' | '\r' => ' ',
            other => other,
        })
        .collect();
    (shown, cursor_left)
}

pub fn type_key(engine: &mut Engine, shown: &TryEdit, keyval: u32) -> Option<TryEdit> {
    match try_action(engine, keyval)? {
        EngineAction::Replace { backspaces, text } => {
            let (text, cursor_left) = single_line_insert(&text, engine.take_pending_cursor_left(), keyval);
            Some(apply_replace(shown, backspaces, &text, cursor_left))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use mskey_core::MacroEntry;

    use super::*;

    fn engine_with_macro(expansion: &str, tab_only: bool) -> Engine {
        Engine::new(Config {
            macro_enabled: true,
            macro_trigger_tab_only: tab_only,
            macros: vec![MacroEntry { shortcut: "vn".into(), expansion: expansion.into(), enabled: true }],
            ..Config::default()
        })
    }

    fn typed(engine: &mut Engine, keys: &str) -> TryEdit {
        let mut shown = TryEdit { text: String::new(), caret: 0 };
        for ch in keys.chars() {
            shown = type_key(engine, &shown, ch as u32).unwrap_or_else(|| {
                let mut text: Vec<char> = shown.text.chars().collect();
                text.insert(shown.caret, ch);
                TryEdit { text: text.into_iter().collect(), caret: shown.caret + 1 }
            });
        }
        shown
    }

    #[test]
    fn tab_and_enter_expand_macros_in_the_test_field() {
        for (key, tab_only) in [(KEY_RETURN, false), (KEY_TAB, false), (KEY_TAB, true)] {
            let mut engine = engine_with_macro("Việt {cursor}Nam", tab_only);
            for ch in ['v', 'n'] {
                try_action(&mut engine, ch as u32);
            }
            let Some(EngineAction::Replace { text, .. }) = try_action(&mut engine, key) else {
                panic!("the macro did not expand");
            };
            assert!(text.starts_with("Việt Nam"));
            assert!(engine.take_pending_cursor_left() >= 3);
        }
    }

    #[test]
    fn escape_without_an_undo_is_passed_through() {
        let mut engine = Engine::new(Config::default());
        for ch in "ban".chars() {
            try_action(&mut engine, ch as u32);
        }
        assert_eq!(try_action(&mut engine, KEY_ESCAPE), Some(EngineAction::PassThrough));
    }

    #[test]
    fn the_test_field_composes_each_word_once() {
        let mut engine = try_engine(Config::default(), None);
        let shown = typed(&mut engine, "Xin chaof Vieejt Nam");
        assert_eq!(shown, TryEdit { text: "Xin chào Việt Nam".into(), caret: 17 });
        let mut english = try_engine(Config { vietnamese_enabled: false, ..Config::default() }, None);
        assert_eq!(typed(&mut english, "chaof").text, "chaof");
    }

    #[test]
    fn tab_and_enter_never_put_a_control_character_in_the_one_line_field() {
        for key in [KEY_TAB, KEY_RETURN] {
            let mut engine = try_engine(Config::default(), None);
            let mut shown = typed(&mut engine, "windows");
            if let Some(edit) = type_key(&mut engine, &shown, key) {
                shown = edit;
            }
            assert_eq!(shown, TryEdit { text: "windows".into(), caret: 7 });
        }
        let mut engine = engine_with_macro("Số 1\nPhố\tHuế {cursor}đây", false);
        let shown = typed(&mut engine, "vn");
        let edit = type_key(&mut engine, &shown, KEY_RETURN).expect("the macro expands");
        assert_eq!(edit.text, "Số 1↵Phố Huế đây");
        assert_eq!(edit.caret, "Số 1↵Phố Huế ".chars().count());
        assert!(is_tab_keyval(KEY_TAB) && is_tab_keyval(KEY_KP_TAB) && !is_tab_keyval(KEY_RETURN));
        assert_eq!(single_line_insert("a\n", 0, 'x' as u32), ("a↵".to_string(), 0));
    }

    #[test]
    fn a_replacement_keeps_the_text_after_the_caret() {
        let shown = TryEdit { text: "vie nam".into(), caret: 3 };
        assert_eq!(apply_replace(&shown, 1, "ệt", 0), TryEdit { text: "việt nam".into(), caret: 4 });
        assert_eq!(apply_replace(&shown, 9, "a b", 2), TryEdit { text: "a b nam".into(), caret: 1 });
    }
}
