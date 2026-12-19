use mskey_core::{
    CaseTransform, Charset, Config, CustomKeyMap, Engine, EngineAction, InputMethod,
    MacroEntry, convert_text,
};

fn simulate(engine: &mut Engine, input: &str) -> String {
    let mut screen = String::new();
    for ch in input.chars() {
        match ch {
            '\x08' => {
                let act = engine.process_backspace();
                if matches!(act, EngineAction::PassThrough) {
                    screen.pop();
                } else {
                    apply_action(&mut screen, act, None);
                }
            }
            '\x1B' => {
                apply_action(&mut screen, engine.process_escape(), None);
            }
            _ => {
                apply_action(&mut screen, engine.process_key(ch), Some(ch));
            }
        }
    }
    screen
}

fn apply_action(screen: &mut String, action: EngineAction, passthrough_ch: Option<char>) {
    match action {
        EngineAction::PassThrough => {
            if let Some(ch) = passthrough_ch {
                screen.push(ch);
            }
        }
        EngineAction::Replace { backspaces, text } => {
            for _ in 0..backspaces {
                screen.pop();
            }
            screen.push_str(&text);
        }
    }
}

fn type_with(cfg_fn: impl FnOnce(&mut Config), input: &str) -> String {
    let mut cfg = Config::default();
    cfg_fn(&mut cfg);
    let mut engine = Engine::new(cfg);
    simulate(&mut engine, input)
}

#[test]
fn telex_basic_vietnamese_sentences() {
    let out = type_with(|_| {}, "Tieesng Vieejt raast tuyeejt vowfi!");
    assert_eq!(out, "Tiếng Việt rất tuyệt vời!");
}

#[test]
fn telex_free_tone_and_uo_cluster() {
    let out = type_with(
        |_| {},
        "truwowngf truwongf hojc, nguwoif, nguowif, nguoiwf, dduowcj, muoiwfs ",
    );
    assert_eq!(
        out,
        "trường trường học, người, người, người, được, mưới "
    );
    let free = type_with(|_| {}, "hoafng quoosc gia ");
    assert_eq!(free, "hoàng quốc gia ");
}

#[test]
fn telex_d_stroke_and_dd_toggle() {
    assert_eq!(type_with(|_| {}, "ddi ddoong"), "đi đông");
    assert_eq!(type_with(|_| {}, "DDi DDoong DDAA"), "Đi Đông ĐÂ");
    assert_eq!(type_with(|_| {}, "dddi"), "ddi");
}

#[test]
fn telex_gi_and_qu_tone_placement() {
    assert_eq!(
        type_with(|_| {}, "giaf gif gioosng quoosc quaas"),
        "già gì giống quốc quấ"
    );
    assert_eq!(type_with(|_| {}, "giuwax quar quyeets"), "giữa quả quyết");
}

#[test]
fn telex_modern_vs_classic_tone_placement() {
    assert_eq!(
        type_with(|c| c.modern_tone = true, "hoaf tuys uyas"),
        "hoà tuý uýa"
    );
    assert_eq!(
        type_with(|c| c.modern_tone = false, "hoaf tuys oas"),
        "hòa túy óa"
    );
}

#[test]
fn telex_triple_o_and_double_key_revert() {
    assert_eq!(type_with(|_| {}, "booongs xooong "), "boóng xoong ");
    assert_eq!(type_with(|_| {}, "boook seeen "), "book seen ");
    assert_eq!(type_with(|_| {}, "toooi"), "tooi");
    assert_eq!(type_with(|_| {}, "toiss"), "tois");
}

#[test]
fn committing_an_escaped_tone_keeps_the_visible_spelling() {
    assert_eq!(
        type_with(|_| {}, "aass ddiss tieengss ass address "),
        "âs đis tiêngs ass address "
    );
    assert_eq!(
        type_with(|c| c.user_dict_words.push("aass".into()), "aass "),
        "aass "
    );
}

#[test]
fn correcting_a_suffix_preserves_the_visible_escape_at_commit() {
    for (typed, expected) in [
        ("dessskf\x08\x08\x08kflow", "deskflow"),
        ("dessktop\x08p", "desktop"),
        ("dissplay", "display"),
        ("deffine", "define"),
        ("derrive", "derive"),
        ("texxt", "text"),
        ("ejject", "eject"),
        ("asns", "ans"),
        ("aass", "âs"),
        ("ddiss", "đis"),
        ("tieengss", "tiêngs"),
        ("ddeee", "đee"),
    ] {
        for edit in ["", "k\x08", "kl\x08\x08", " \x08", ",\x08k\x08"] {
            for boundary in [' ', ',', '.', '!', '\t', '\n'] {
                let input = format!("{typed}{edit}{boundary}");
                assert_eq!(
                    type_with(|_| {}, &input),
                    format!("{expected}{boundary}"),
                    "{input:?}"
                );
            }
        }
    }
}

#[test]
fn editing_a_suffix_and_reopening_a_word_keep_the_same_spelling() {
    for onset in ["", "d", "c", "n", "t", "s", "g", "b", "l", "m", "h"] {
        for vowel in ["a", "e", "o", "u", "i", "y", "aa", "ee", "oo", "ow", "uw"] {
            for tone in ['s', 'f', 'r', 'x', 'j'] {
                for suffix in ["", "k", "play", "ki", "ff", "ng", "flow", "t"] {
                    let keys = format!("{onset}{vowel}{tone}{tone}{suffix}");
                    let expected = type_with(|_| {}, &format!("{keys} "));
                    for edit in ["k\x08", " \x08"] {
                        let input = format!("{keys}{edit} ");
                        assert_eq!(type_with(|_| {}, &input), expected, "{input:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn deleting_the_escaped_letter_removes_the_cancelled_tone_key() {
    for (typed, expected) in [
        ("dess\x08skflow ", "deskflow "),
        ("dessk \x08\x08\x08skflow ", "deskflow "),
        ("dess\x08ss ", "des "),
        ("dass\x08ct ", "dact "),
        ("desns\x08k ", "denk "),
        ("desns\x08\x08skflow ", "deskflow "),
        ("desff\x08skflow ", "deskflow "),
        ("qusas\x08k ", "quak "),
        ("maasff\x08k ", "maak "),
        ("ddeee\x08k ", "ddek "),
        ("dduww\x08k ", "dduk "),
        ("toiss\x08s ", "tói "),
        ("sass\x08k ", "sak "),
    ] {
        assert_eq!(type_with(|_| {}, typed), expected, "{typed:?}");
    }
}

#[test]
fn removing_an_escape_preserves_the_keys_for_remaining_shortcuts() {
    for (typed, visible, raw) in [
        ("ccass\x08", "cha", "cca"),
        ("qusas\x08", "qua", "qua"),
        ("maasff\x08", "mâ", "maa"),
        ("sess\x08", "se", "se"),
    ] {
        let mut engine = Engine::new(Config {
            quick_telex: true,
            ..Config::default()
        });
        assert_eq!(simulate(&mut engine, typed), visible);
        assert_eq!(engine.raw_word(), raw, "{typed:?}");
    }
}

#[test]
fn toggling_raw_text_keeps_the_escape_only_in_the_composed_spelling() {
    for boundary in ["", " "] {
        for restore in [false, true] {
            let mut engine = Engine::new(Config::default());
            let mut screen = simulate(&mut engine, &format!("desskflow{boundary}"));
            apply_action(&mut screen, engine.toggle_last_committed_word(), None);
            assert_eq!(screen, format!("desskflow{boundary}"));
            if restore {
                apply_action(&mut screen, engine.toggle_last_committed_word(), None);
            }
            if !boundary.is_empty() {
                assert_eq!(engine.process_backspace(), EngineAction::PassThrough);
                screen.pop();
            }
            apply_action(&mut screen, engine.process_key('k'), Some('k'));
            assert_eq!(engine.process_backspace(), EngineAction::PassThrough);
            screen.pop();
            apply_action(&mut screen, engine.process_key(' '), Some(' '));
            assert_eq!(screen, if restore { "deskflow " } else { "desskflow " });
        }
    }
}

#[test]
fn reopening_a_word_keeps_its_literal_keys_even_if_raw_and_display_match() {
    for (typed, expected) in [
        ("ddd \x08d", "ddd"),
        ("ww \x08w", "ww"),
        ("[[ \x08[", "[["),
        ("]] \x08]", "]]"),
        ("beee \x08\x08e", "bê"),
    ] {
        assert_eq!(type_with(|_| {}, typed), expected, "{typed:?}");
    }
}

#[test]
fn correcting_escaped_keys_works_across_input_methods() {
    for (method, keys, expected) in [
        (InputMethod::Telex, "DEFFINE", "DEFINE"),
        (InputMethod::SimpleTelex, "texxt", "text"),
        (InputMethod::Vni, "a611", "â1"),
        (InputMethod::Viqr, "a^''", "â'"),
        (InputMethod::Custom, "de11k", "de1k"),
    ] {
        for edit in ["k\x08", " \x08", " \x08k\x08"] {
            let input = format!("{keys}{edit} ");
            let result = type_with(
                |config| {
                    config.input_method = method;
                    config.custom_keymap.acute = '1';
                },
                &input,
            );
            assert_eq!(result, format!("{expected} "), "{method:?} {input:?}");
        }
    }
    assert_eq!(
        type_with(|c| c.input_method = InputMethod::Vni, "a611 \x08\x082 "),
        "ầ "
    );
}

#[test]
fn corrected_escapes_still_respect_dictionaries_and_manual_restore() {
    for word in [
        "ass", "less", "class", "miss", "session", "address", "assistant", "dessert", "effect",
        "offline", "error", "pass", "mass", "access",
    ] {
        let input = format!("{word}k\x08 \x08 ");
        assert_eq!(type_with(|_| {}, &input), format!("{word} "), "{word}");
    }
    assert_eq!(
        type_with(|c| c.user_dict_words.push("aass".into()), "aassk\x08 "),
        "aass "
    );
    assert_eq!(type_with(|_| {}, "desskflowt\x08\x1b "), "desskflow ");
    assert_eq!(type_with(|_| {}, "desskflowt\x08 tieesng vieejt "), "deskflow tiếng việt ");
}

#[test]
fn telex_w_and_bracket_shortcuts() {
    assert_eq!(type_with(|_| {}, "w ww "), "ư w ");
    assert_eq!(type_with(|_| {}, "[ ] [[ ]] "), "ơ ư [ ] ");
    assert_eq!(type_with(|_| {}, "[[hello] "), "[hello] ");
    assert_eq!(
        type_with(
            |c| {
                c.quick_w_to_u_horn = false;
                c.quick_brackets = false;
            },
            "w [ ]"
        ),
        "w [ ]"
    );
}

#[test]
fn telex_esc_restore() {
    assert_eq!(type_with(|_| {}, "tieesng\x1B"), "tieesng");
    assert_eq!(type_with(|_| {}, "hello\x1B"), "hello");
}

#[test]
fn telex_backspace_and_word_boundary() {
    assert_eq!(type_with(|_| {}, "tieesn\x08ng"), "tiếng");
    assert_eq!(type_with(|_| {}, "con mefo\x08ss"), "con mes");
    assert_eq!(type_with(|_| {}, "con mefo\x08sss"), "con mess");
    assert_eq!(type_with(|_| {}, "con mefo\x08s"), "con mé");
    assert_eq!(type_with(|_| {}, "meo \x08\x08\x08\x08cho"), "cho");
    assert_eq!(type_with(|_| {}, "meo  \x08f"), "meo f");
}

#[test]
fn vni_input_method() {
    let out = type_with(
        |c| c.input_method = InputMethod::Vni,
        "Tie6ng1 Vie6t5 d9e6m nay ra6t1 d9e5p!",
    );
    assert_eq!(out, "Tiếng Việt đêm nay rất đẹp!");
    let uo = type_with(
        |c| c.input_method = InputMethod::Vni,
        "truong72 nguoi72 boong1 ",
    );
    assert_eq!(uo, "trường người boóng ");
}

#[test]
fn viqr_input_method() {
    let out = type_with(
        |c| c.input_method = InputMethod::Viqr,
        "Tie^'ng Vie^.t dde^m nay ra^'t dde.p!",
    );
    assert_eq!(out, "Tiếng Việt đêm nay rất đẹp!");
}

#[test]
fn dictionary_spellings_accept_inline_and_deferred_vowel_modifiers() {
    let telex = (
        "Nguown Nguonw palawng palangw nguowngx nguowif truowngf",
        "Nguown",
        "palawng",
    );
    let cases = [
        (InputMethod::Telex, telex),
        (InputMethod::SimpleTelex, telex),
        (
            InputMethod::Vni,
            (
                "Nguo7n Nguon7 pala8ng palang8 nguo7ng4 nguoi72 truong72",
                "Nguo7n",
                "pala8ng",
            ),
        ),
        (
            InputMethod::Viqr,
            (
                "Nguo+n Nguon+ pala(ng palang( nguo+ng~ nguoi+` truong+`",
                "Nguo+n",
                "pala(ng",
            ),
        ),
    ];
    for (method, (keys, name, loanword)) in cases {
        let config = Config {
            input_method: method,
            ..Config::default()
        };
        let mut engine = Engine::new(config.clone());
        let expected = "Nguơn Nguơn palăng palăng ngưỡng người trường";
        assert_eq!(simulate(&mut engine, keys), expected, "{method:?}");
        for (raw, composed) in [(name, "Nguơn"), (loanword, "palăng")] {
            assert_eq!(simulate(&mut Engine::new(config.clone()), raw), composed);
            assert_eq!(
                simulate(&mut Engine::new(config.clone()), &format!("{raw}\x1b")),
                raw
            );
            let backspace_and_retype = format!("{raw}\x08{} ", raw.chars().last().unwrap());
            assert_eq!(
                simulate(&mut Engine::new(config.clone()), &backspace_and_retype),
                format!("{composed} ")
            );
        }
    }
}

#[test]
fn simple_telex_no_w_standalone_or_brackets() {
    let out = type_with(
        |c| c.input_method = InputMethod::SimpleTelex,
        "tieesng vieejt [w] ",
    );
    assert_eq!(out, "tiếng việt [w] ");
}

#[test]
fn custom_keymap_input_method() {
    let out = type_with(
        |c| {
            c.input_method = InputMethod::Custom;
            c.custom_keymap = CustomKeyMap {
                acute: '1',
                grave: '2',
                circumflex_a: 'a',
                circumflex_e: 'e',
                d_stroke: 'd',
                ..CustomKeyMap::default()
            };
        },
        "tiee1ng ddee2m ",
    );
    assert_eq!(out, "tiếng đềm ");
}

#[test]
fn english_word_auto_restore() {
    let words = "window keep export push server word text their looks async await software format world cheese session less address ";
    let out = type_with(|c| c.auto_restore_wrong_word = true, words);
    assert_eq!(out, words);
}

#[test]
fn macro_expansion_enabled_and_when_english() {
    let out = type_with(
        |c| {
            c.macros = vec![MacroEntry {
                shortcut: "ms".into(),
                expansion: "MS Key".into(),
                enabled: true,
            }];
            c.macro_enabled = true;
        },
        "ms ",
    );
    assert_eq!(out, "MS Key ");

    let en = type_with(
        |c| {
            c.vietnamese_enabled = false;
            c.macro_enabled = true;
            c.macro_when_english = true;
            c.macros = vec![MacroEntry {
                shortcut: "vn".into(),
                expansion: "Việt Nam".into(),
                enabled: true,
            }];
        },
        "vn ",
    );
    assert_eq!(en, "Việt Nam ");
}

#[test]
fn auto_capitalize_after_sentence_end() {
    let out = type_with(
        |c| c.auto_capitalize_sentence = true,
        "chao. tieesng vieejt! mooix ngayf? vui ",
    );
    assert_eq!(out, "chao. Tiếng việt! Mỗi ngày? Vui ");
}

#[test]
fn evkey_tree_import_and_clipboard_converters() {
    let tree = "\
setting{
  Codec=4
  Type=1
  SModern=1
  SCheck=1
  SConso=1
}
on_vn{
  code.exe
}
off_vn{
  terminal.exe
}
blacklist{
  game.exe
}
";
    let cfg = Config::import_evkey_tree(tree);
    let json = cfg.to_json_pretty().expect("serialize imported config");
    assert!(!json.contains("code.exe"));
    assert!(!json.contains("app_rules"));
    assert!(cfg.modern_tone);
    assert!(cfg.spelling_check);

    let sample_tcvn = "tiếng việt đẹp ăn ở ươm ĐĂÂÊÔƠƯ";
    let tcvn3 = convert_text(sample_tcvn, Charset::Unicode, Charset::Tcvn3, CaseTransform::None);
    let back_tcvn3 = convert_text(&tcvn3, Charset::Tcvn3, Charset::Unicode, CaseTransform::None);
    assert_eq!(back_tcvn3, sample_tcvn);

    let sample = "Tiếng Việt Đẹp Ăn Ở Ươm";
    let vni = convert_text(sample, Charset::Unicode, Charset::VniWindows, CaseTransform::None);
    let back_vni = convert_text(&vni, Charset::VniWindows, Charset::Unicode, CaseTransform::None);
    assert_eq!(back_vni, sample);

    let nfd = convert_text(sample, Charset::Unicode, Charset::UnicodeComposite, CaseTransform::None);
    assert_ne!(nfd, sample);
    let nfc = convert_text(&nfd, Charset::UnicodeComposite, Charset::Unicode, CaseTransform::None);
    assert_eq!(nfc, sample);

    let titled = convert_text(
        "tiếng việt nam",
        Charset::Unicode,
        Charset::Unicode,
        CaseTransform::Title,
    );
    assert_eq!(titled, "Tiếng Việt Nam");
}

#[test]
fn standalone_marked_letters_survive_auto_restore() {
    assert_eq!(type_with(|_| {}, "dd "), "đ ");
    assert_eq!(type_with(|_| {}, "DD "), "Đ ");
    assert_eq!(type_with(|_| {}, "aa "), "â ");
    assert_eq!(type_with(|_| {}, "ee "), "ê ");
    assert_eq!(type_with(|_| {}, "oo "), "ô ");
    assert_eq!(type_with(|_| {}, "aw "), "ă ");
    assert_eq!(type_with(|_| {}, "ow "), "ơ ");
    assert_eq!(type_with(|_| {}, "uw "), "ư ");
    assert_eq!(type_with(|_| {}, "500k dd "), "500k đ ");
    assert_eq!(
        type_with(|c| c.input_method = InputMethod::Vni, "d9 a6 "),
        "đ â "
    );
}

#[test]
fn english_short_words_still_restore() {
    assert_eq!(type_with(|_| {}, "add odd ass "), "add odd ass ");
    assert_eq!(type_with(|_| {}, "ass "), "ass ");
    assert_eq!(type_with(|_| {}, "dddi "), "ddi ");
}
