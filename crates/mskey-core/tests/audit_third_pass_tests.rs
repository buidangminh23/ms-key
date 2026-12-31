use mskey_core::{Config, CustomKeyMap, Engine, EngineAction, InputMethod};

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

#[test]
fn viqr_backslash_before_a_plain_key_gives_the_typed_keys_back() {
    let viqr = |c: &mut Config| c.input_method = InputMethod::Viqr;
    assert_cases(
        viqr,
        &[
            ("do^\\main ", "do^\\main "),
            ("tie^'ng\\main ", "tie^'ng\\main "),
            ("do^\\Main ", "do^\\Main "),
            ("do^\\1 ", "do^\\1 "),
            ("do^\\ main ", "do^\\ main "),
            ("do^\\\\main ", "do^\\\\main "),
            ("C:\\do^\\main ", "C:\\do^\\main "),
            ("src\\main ", "src\\main "),
            ("do^\\main tie^'ng ", "do^\\main tiếng "),
            ("do^\\. ", "dô. "),
            ("ddi\\. ", "đi. "),
            ("dda^u\\? ", "đâu? "),
            ("xa~\\-ho^.i ", "xã-hội "),
            ("do^\\\x08 ", "dô "),
            ("do^\\m\x08\x08 ", "do^ "),
        ],
    );
    assert_cases(
        |c| {
            viqr(c);
            c.smart_code_bypass = false;
        },
        &[("do^\\main ", "dô\\main "), ("ddi\\. ", "đi. ")],
    );
    let mut engine = Engine::new(Config { input_method: InputMethod::Viqr, ..Config::default() });
    simulate(&mut engine, "do^\\");
    assert_eq!(
        engine.process_key('m'),
        EngineAction::Replace { backspaces: 3, text: "do^\\m".into() }
    );
}

#[test]
fn viqr_backslash_before_enter_or_tab_gives_the_typed_keys_back() {
    let viqr = || Config { input_method: InputMethod::Viqr, ..Config::default() };
    for delimiter in ['\n', '\t', ' '] {
        let mut engine = Engine::new(viqr());
        assert_eq!(simulate(&mut engine, "do^\\"), "dô\\");
        assert_eq!(
            engine.process_delimiter(delimiter),
            EngineAction::Replace { backspaces: 3, text: format!("do^\\{delimiter}") }
        );
        assert_eq!(simulate(&mut engine, "tie^'ng "), "tiếng ");

        let mut engine = Engine::new(viqr());
        simulate(&mut engine, "src\\");
        assert_eq!(engine.process_delimiter(delimiter), EngineAction::PassThrough);

        let mut engine = Engine::new(Config { smart_code_bypass: false, ..viqr() });
        simulate(&mut engine, "do^\\");
        assert_eq!(engine.process_delimiter(delimiter), EngineAction::PassThrough);
    }
    let mut engine = Engine::new(viqr());
    simulate(&mut engine, "do^\\");
    assert_eq!(
        engine.process_delimiter('.'),
        EngineAction::Replace { backspaces: 1, text: ".".into() }
    );
}

#[test]
fn restored_double_d_stays_literal_until_one_d_is_deleted() {
    for method in [InputMethod::Telex, InputMethod::SimpleTelex] {
        assert_cases(
            |c| c.input_method = method,
            &[
                ("dd@\x08d ", "ddd "),
                ("DD_\x08D ", "DDD "),
                ("dd@\x08\x08d ", "đ "),
                ("ddd\x08d ", "đ "),
                ("dd@\x08d dd ddd hdd ", "ddd đ dd hđ "),
            ],
        );
        let mut engine = Engine::new(Config { input_method: method, ..Config::default() });
        engine.hydrate_word("dd");
        assert_eq!(engine.process_key('d'), EngineAction::PassThrough);
        assert_eq!(engine.current_word(), "ddd");
    }
}

#[test]
fn telex_stroke_from_a_distance_needs_a_vowel_in_the_word() {
    let cases = [
        ("DVD ", "DVD "),
        ("dvd ", "dvd "),
        ("Dvd ", "Dvd "),
        ("DTD ", "DTD "),
        ("dnd ", "dnd "),
        ("DVDs ", "DVDs "),
        ("dvd\x08d ", "dvd "),
        ("HDD ", "HĐ "),
        ("hdd ", "hđ "),
        ("KDD ", "KĐ "),
        ("DDKKD ", "ĐKKD "),
        ("HDDLDD ", "HĐLĐ "),
        ("SDDT ", "SĐT "),
        ("DDTDD ", "ĐTĐ "),
        ("DDVD ", "ĐVD "),
        ("dvdd ", "dvđ "),
        ("DVDD ", "DVĐ "),
        ("DTDD ", "DTĐ "),
        ("DVDDD ", "DVDD "),
        ("dd ", "đ "),
        ("ddd ", "dd "),
        ("doand ", "đoan "),
        ("dangd ", "đang "),
        ("dduwowngf ", "đường "),
    ];
    for auto_restore in [true, false] {
        assert_cases(|c| c.auto_restore_wrong_word = auto_restore, &cases);
    }
    assert_cases(|c| c.input_method = InputMethod::SimpleTelex, &cases[..17]);
    assert_cases(
        |c| c.input_method = InputMethod::Viqr,
        &[("DVD ", "DVD "), ("dvd ", "dvd "), ("HDD ", "HĐ "), ("DDKKD ", "ĐKKD ")],
    );
    assert_cases(
        |c| c.input_method = InputMethod::Vni,
        &[("DT9 ", "ĐT "), ("DT99 ", "DT9 "), ("D9KKD ", "ĐKKD "), ("doan9 ", "đoan ")],
    );
}

#[test]
fn vni_doubled_tone_digit_stays_when_the_toned_word_is_not_vietnamese() {
    let vni = |c: &mut Config| c.input_method = InputMethod::Vni;
    assert_cases(
        vni,
        &[
            ("win11 ", "win11 "),
            ("Win11 ", "Win11 "),
            ("WIN11 ", "WIN11 "),
            ("win111 ", "win111 "),
            ("win11\x08 ", "win1 "),
            ("ban win11 nhe1 ", "ban win11 nhé "),
            ("ma11 ", "ma1 "),
            ("ma1 ", "má "),
            ("ban22 ", "ban2 "),
            ("ho11 ", "ho1 "),
            ("a11 ", "a1 "),
            ("ma111 ", "ma11 "),
            ("test22 ", "test22 "),
            ("win1 ", "win1 "),
        ],
    );
    assert_cases(
        |c| {
            vni(c);
            c.auto_restore_wrong_word = false;
        },
        &[("win1 ", "wín "), ("win11 ", "win1 "), ("ma11 ", "ma1 ")],
    );
    let mut engine = Engine::new(Config { input_method: InputMethod::Vni, ..Config::default() });
    simulate(&mut engine, "win11");
    assert_eq!(engine.current_word(), "win11");
    assert_eq!(engine.raw_word(), "win11");
}

#[test]
fn digit_after_a_composed_word_freezes_it_without_code_bypass_and_in_custom() {
    let cases = [
        ("nhosm1 ", "nhóm1 "),
        ("nhosm1a ", "nhóm1a "),
        ("tooi2s ", "tôi2s "),
        ("nhosm12 ", "nhóm12 "),
        ("thangs12a ", "tháng12a "),
        ("SDDT0987 ", "SĐT0987 "),
        ("nhosm1\x08 ", "nhóm "),
        ("nhosm1\x08s ", "nhoms "),
        ("nhosm12\x08 ", "nhóm1 "),
        ("nhosm12\x08a ", "nhóm1a "),
        ("nhosm1a\x08b ", "nhóm1b "),
        ("nhosm1ab\x08c ", "nhóm1ac "),
        ("tooi2s\x08s ", "tôi2s "),
        ("nhosm1 \x08a ", "nhóm1a "),
        ("nhosm1a \x08\x08b ", "nhóm1b "),
        ("as2 ", "as2 "),
        ("foo2 ", "foo2 "),
        ("v2s ", "v2s "),
        ("[3/4] ", "[3/4] "),
        ("]1 ", "]1 "),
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
        |c| {
            c.input_method = InputMethod::Custom;
            c.custom_keymap = CustomKeyMap::default();
            c.smart_code_bypass = false;
        },
        &cases,
    );
    assert_cases(|_| {}, &cases);
}
