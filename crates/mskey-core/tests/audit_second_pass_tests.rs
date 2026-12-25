use mskey_core::dict::is_english_word;
use mskey_core::{Config, CustomKeyMap, Engine, EngineAction, InputMethod, MacroEntry};

fn simulate(engine: &mut Engine, input: &str) -> String {
    let mut screen = String::new();
    for ch in input.chars() {
        let (action, typed) = match ch {
            '\x08' => match engine.process_backspace() {
                EngineAction::PassThrough => {
                    screen.pop();
                    continue;
                }
                action => (action, None),
            },
            '\x1B' => (engine.process_escape(), None),
            _ => (engine.process_key(ch), Some(ch)),
        };
        match action {
            EngineAction::PassThrough => screen.extend(typed),
            EngineAction::Replace { backspaces, text } => {
                for _ in 0..backspaces {
                    screen.pop();
                }
                screen.push_str(&text);
            }
        }
    }
    screen
}

fn type_with(cfg_fn: impl FnOnce(&mut Config), input: &str) -> String {
    let mut cfg = Config::default();
    cfg_fn(&mut cfg);
    simulate(&mut Engine::new(cfg), input)
}

fn assert_cases(cfg_fn: impl Fn(&mut Config), cases: &[(&str, &str)]) {
    for (typed, expected) in cases {
        assert_eq!(type_with(&cfg_fn, typed), *expected, "{typed:?}");
    }
}

fn macros(pairs: &[(&str, &str)]) -> Vec<MacroEntry> {
    pairs
        .iter()
        .map(|(shortcut, expansion)| MacroEntry {
            shortcut: (*shortcut).into(),
            expansion: (*expansion).into(),
            enabled: true,
        })
        .collect()
}

#[test]
fn stroke_key_right_after_a_distant_stroke_gives_the_plain_abbreviation_back() {
    let cases = [
        ("dvdd ", "dvd "),
        ("dtdd ", "dtd "),
        ("DTDD ", "DTD "),
        ("dgdd ", "dgd "),
        ("DVDD ", "DVD "),
        ("DDKKD ", "ĐKKD "),
        ("DDTDD ", "ĐTĐ "),
        ("HDDLDD ", "HĐLĐ "),
        ("ddd ", "dd "),
    ];
    for auto_restore in [true, false] {
        assert_cases(|c| c.auto_restore_wrong_word = auto_restore, &cases);
    }
    assert_cases(
        |c| c.input_method = InputMethod::Vni,
        &[("DT99 ", "DT9 "), ("D9TD9 ", "ĐTĐ "), ("D9KKD ", "ĐKKD ")],
    );
}

#[test]
fn digit_after_a_composed_word_keeps_the_word_without_code_bypass() {
    let cases = [
        ("nhosm1 ", "nhóm1 "),
        ("tooi2 ", "tôi2 "),
        ("thangs12 ", "tháng12 "),
        ("SDDT0987 ", "SĐT0987 "),
        ("as2 ", "as2 "),
        ("os2 us1 has2 ", "os2 us1 has2 "),
        ("nhosm1\x08 ", "nhóm "),
        ("[3/4] ", "[3/4] "),
    ];
    assert_cases(|c| c.smart_code_bypass = false, &cases);
    assert_cases(
        |c| {
            c.input_method = InputMethod::Custom;
            c.custom_keymap = CustomKeyMap::default();
        },
        &cases,
    );
    assert_cases(
        |c| c.input_method = InputMethod::Vni,
        &[("quyt52 ", "quyt52 "), ("nho1m ", "nhóm ")],
    );
}

#[test]
fn dots_inside_code_like_text_do_not_start_a_sentence() {
    assert_cases(
        |c| c.auto_capitalize_sentence = true,
        &[
            ("a@b.com tooi ", "a@b.com tôi "),
            ("xem a.b@c.vn nhes ", "xem a.b@c.vn nhé "),
            ("file a_b.txt nhes ", "file a_b.txt nhé "),
            ("vaof www.x.com nhes ", "vào www.x.com nhé "),
            ("guiwr a@b.com. tooi ", "gửi a@b.com. Tôi "),
            ("xong. tooi ", "xong. Tôi "),
        ],
    );
}

#[test]
fn macros_do_not_expand_inside_dotted_or_joined_tokens() {
    let set = |c: &mut Config| {
        c.macro_enabled = true;
        c.macro_when_english = true;
        c.macros = macros(&[("vn", "Việt Nam")]);
    };
    assert_cases(
        set,
        &[
            ("google.vn ", "google.vn "),
            ("a.vn ", "a.vn "),
            ("x/vn ", "x/vn "),
            ("12:vn ", "12:vn "),
            ("vn ", "Việt Nam "),
            ("(vn) ", "(Việt Nam) "),
            ("tooi, vn ", "tôi, Việt Nam "),
            ("xong. vn ", "xong. Việt Nam "),
            ("vn.vn ", "Việt Nam.vn "),
        ],
    );
    assert_cases(
        |c| {
            set(c);
            c.vietnamese_enabled = false;
        },
        &[
            ("a.b@c.vn, ", "a.b@c.vn, "),
            ("a_vn ", "a_vn "),
            ("foo@vn ", "foo@vn "),
            ("vn ", "Việt Nam "),
        ],
    );
}

#[test]
fn macro_shortcuts_that_differ_only_in_case_both_expand() {
    let set = |c: &mut Config| {
        c.macro_enabled = true;
        c.macros = macros(&[("đn", "đăng nhập"), ("Đn", "Đà Nẵng"), ("hn", "Hà Nội")]);
    };
    assert_cases(
        set,
        &[
            ("ddn ", "đăng nhập "),
            ("DDn ", "Đà Nẵng "),
            ("DDN ", "ĐĂNG NHẬP "),
            ("hn Hn ", "Hà Nội Hà Nội "),
        ],
    );
}

#[test]
fn english_word_list_has_no_fragments_that_shadow_vietnamese() {
    for junk in ["usc", "ww", "www"] {
        assert!(!is_english_word(junk), "{junk}");
    }
    assert!(is_english_word("dodder"));
    assert_cases(
        |_| {},
        &[("usc ", "úc "), ("dodder ", "dodder "), ("w ww www ", "ư w ww ")],
    );
}

#[test]
fn letters_typed_after_esc_replace_the_word_kept_for_the_dictionary() {
    let mut engine = Engine::new(Config::default());
    assert_eq!(simulate(&mut engine, "boo\x1Bk "), "book ");
    assert_eq!(engine.last_esc_word(), None);
    assert_eq!(engine.last_word_for_dict().as_deref(), Some("book"));

    let mut kept = Engine::new(Config::default());
    assert_eq!(simulate(&mut kept, "boo\x1B "), "boo ");
    assert_eq!(kept.last_esc_word(), Some("boo"));
}

#[test]
fn the_clipboard_is_needed_only_when_the_matching_macro_uses_it() {
    let entry = |shortcut: &str, expansion: &str, enabled| MacroEntry {
        shortcut: shortcut.into(),
        expansion: expansion.into(),
        enabled,
    };
    let config = Config {
        macro_enabled: true,
        macros: vec![
            entry("cb", "[{clipboard}]", true),
            entry("Cb", "plain", true),
            entry("as", "<{clipboard}>", true),
            entry("off", "{clipboard}", false),
        ],
        ..Config::default()
    };
    let mut engine = Engine::new(config.clone());
    assert!(!engine.macro_needs_clipboard(' '));
    for (word, needed) in [("cb", true), ("CB", true), ("Cb", false), ("as", true), ("off", false), ("ban", false)] {
        engine.reset_all();
        simulate(&mut engine, word);
        assert_eq!(engine.macro_needs_clipboard(' '), needed, "{word}");
        assert_eq!(engine.macro_needs_clipboard('\n'), needed, "{word}");
        assert!(!engine.macro_needs_clipboard('a'), "{word}");
    }
    let mut tab_only = Engine::new(Config { macro_trigger_tab_only: true, ..config });
    simulate(&mut tab_only, "cb");
    assert!(!tab_only.macro_needs_clipboard(' '));
    assert!(tab_only.macro_needs_clipboard('\t'));
}
