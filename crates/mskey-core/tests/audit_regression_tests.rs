use mskey_core::{
    Charset, Config, CustomKeyMap, Engine, EngineAction, InputMethod, MacroEntry,
    normalize_tone_style,
};

fn simulate(engine: &mut Engine, input: &str) -> String {
    let mut screen = String::new();
    feed(engine, &mut screen, input);
    screen
}

fn feed(engine: &mut Engine, screen: &mut String, input: &str) {
    for ch in input.chars() {
        match ch {
            '\x08' => match engine.process_backspace() {
                EngineAction::PassThrough => {
                    screen.pop();
                }
                act @ EngineAction::Replace { .. } => apply_action(screen, act, None),
            },
            '\x1B' => apply_action(screen, engine.process_escape(), None),
            _ => apply_action(screen, engine.process_key(ch), Some(ch)),
        }
    }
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

fn telex(input: &str) -> String {
    type_with(|_| {}, input)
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

fn assert_cases(cfg_fn: impl Fn(&mut Config), cases: &[(&str, &str)]) {
    for (typed, expected) in cases {
        assert_eq!(type_with(&cfg_fn, typed), *expected, "{typed:?}");
    }
}

#[test]
fn place_names_with_k_coda_and_uc_stay_composed() {
    assert_cases(
        |_| {},
        &[
            ("DDawk ", "Đăk "),
            ("lawk ", "lăk "),
            ("DDawks ", "Đắk "),
            ("Usc ", "Úc "),
            ("ucs ", "úc "),
        ],
    );
}

#[test]
fn esc_word_for_dictionary_is_forgotten_after_a_later_word() {
    let mut engine = Engine::new(Config::default());
    assert_eq!(simulate(&mut engine, "boo\x1B "), "boo ");
    assert_eq!(engine.last_word_for_dict().as_deref(), Some("boo"));
    simulate(&mut engine, "tooi laf nguyeenx ");
    assert_eq!(engine.last_esc_word(), None);
    assert_eq!(engine.last_word_for_dict().as_deref(), Some("nguyễn"));

    let mut reset = Engine::new(Config::default());
    simulate(&mut reset, "boo\x1B");
    reset.reset_all();
    assert_eq!(reset.last_word_for_dict(), None);
}

#[test]
fn surrounding_text_is_not_reedited_when_it_cannot_match_the_output_charset() {
    for (charset, doc) in [
        (Charset::UnicodeComposite, "xin tiếng"),
        (Charset::VniWindows, "xin tieáng"),
        (Charset::Tcvn3, "xin tiÕng"),
    ] {
        let mut engine = Engine::new(Config {
            charset,
            ..Default::default()
        });
        engine.hydrate_word(doc);
        assert_eq!(engine.current_word(), "", "{charset:?}");
        assert_eq!(engine.process_backspace(), EngineAction::PassThrough, "{charset:?}");
    }
    let mut ascii = Engine::new(Config {
        charset: Charset::UnicodeComposite,
        ..Default::default()
    });
    ascii.hydrate_word("xin tieng");
    assert_eq!(ascii.current_word(), "tieng");
    let mut unicode = Engine::new(Config::default());
    unicode.hydrate_word("xin tiếng");
    assert_eq!(unicode.current_word(), "tiếng");
}

#[test]
fn digit_after_a_composed_vietnamese_word_keeps_the_word() {
    assert_cases(
        |_| {},
        &[
            ("nhosm1 ", "nhóm1 "),
            ("Quaanj1 ", "Quận1 "),
            ("baif2 ", "bài2 "),
            ("thangs12 ", "tháng12 "),
            ("SDDT0987 ", "SĐT0987 "),
            ("tooi2 ", "tôi2 "),
            ("nhosm1\x08 ", "nhóm "),
            ("v2s sha256 foo2 or2 ", "v2s sha256 foo2 or2 "),
            ("os2 IS2 as2 AS400 US1 ", "os2 IS2 as2 AS400 US1 "),
            ("us1 of2 has2 his2 ", "us1 of2 has2 his2 "),
        ],
    );
}

#[test]
fn backspace_steps_the_sentence_capital_back() {
    assert_cases(
        |c| c.auto_capitalize_sentence = true,
        &[
            ("abc.\x08 xin", "abc xin"),
            ("abc. \x08com", "abc.com"),
            ("Hi. \x08\x08o ", "Hio "),
            ("Hi.\x08 there ", "Hi there "),
            ("xin.\x08 chao ", "xin chao "),
            ("xong. \x08org ", "xong.org "),
            ("xong. \x08\x08a", "xonga"),
            ("abc. \x08 xin", "abc. Xin"),
            ("abc\n\x08 xin", "abc xin"),
            ("abc. xin", "abc. Xin"),
        ],
    );
}

#[test]
fn deleting_a_code_trigger_character_turns_vietnamese_back_on() {
    assert_cases(
        |_| {},
        &[
            ("@\x08tieesng ", "tiếng "),
            ("_\x08tieengs vieejt ", "tiếng việt "),
            ("\\\x08tieesng ", "tiếng "),
            ("tooi _\x08laf ", "tôi là "),
            ("xx@y\x08\x08\x08tieesng ", "xtiếng "),
            ("foo@bar.vn tooi ", "foo@bar.vn tôi "),
            ("a_b\x08c tooi ", "a_c tôi "),
            ("foo@bar.\x08\x08tooi tooi ", "foo@batooi tôi "),
        ],
    );
}

#[test]
fn macros_match_code_like_and_accented_shortcuts() {
    let set = |c: &mut Config| {
        c.macro_enabled = true;
        c.macros = macros(&[
            ("sdt1", "0384"),
            ("h2o", "nước"),
            ("cT", "công ty"),
            ("1a", "một a"),
            ("đc", "địa chỉ"),
        ]);
    };
    assert_cases(
        set,
        &[
            ("sdt1 ", "0384 "),
            ("h2o ", "nước "),
            ("cT ", "công ty "),
            ("1a ", "một a "),
            ("ddc ", "địa chỉ "),
            ("DDc ", "Địa chỉ "),
            ("DDC ", "ĐỊA CHỈ "),
            ("sha256 foo@h2o ", "sha256 foo@h2o "),
        ],
    );
}

#[test]
fn macro_case_follows_the_stored_shortcut_and_single_capitals() {
    let set = |c: &mut Config| {
        c.macro_enabled = true;
        c.auto_capitalize_sentence = true;
        c.macros = macros(&[
            ("VN", "Việt Nam"),
            ("HN", "Hà Nội"),
            ("k", "không"),
            ("btw", "by the way"),
        ]);
    };
    assert_cases(
        set,
        &[
            ("VN ", "Việt Nam "),
            ("vn ", "Việt Nam "),
            ("HN ", "Hà Nội "),
            ("k ", "không "),
            ("K ", "Không "),
            ("a. k ", "a. Không "),
            ("btw Btw BTW ", "by the way By the way BY THE WAY "),
        ],
    );
}

#[test]
fn macro_cursor_steps_skip_combining_marks() {
    let mut engine = Engine::new(Config {
        charset: Charset::UnicodeComposite,
        macro_enabled: true,
        macros: macros(&[("t", "Xin{cursor} việt"), ("sig", "trước{cursor} kính gửi")]),
        ..Default::default()
    });
    simulate(&mut engine, "t ");
    assert_eq!(engine.take_pending_cursor_left(), 6);
    simulate(&mut engine, "sig ");
    assert_eq!(engine.take_pending_cursor_left(), 10);
}

#[test]
fn enter_and_tab_do_not_leave_the_previous_word_editable() {
    for delimiter in ['\n', '\t'] {
        let mut engine = Engine::new(Config::default());
        simulate(&mut engine, "xin");
        engine.process_key(delimiter);
        assert_eq!(engine.process_backspace(), EngineAction::PassThrough);
        assert_eq!(engine.process_key('s'), EngineAction::PassThrough);
        assert_eq!(engine.current_word(), "s");

        let mut undo = Engine::new(Config::default());
        simulate(&mut undo, "vieetj");
        undo.process_key(delimiter);
        assert_eq!(undo.toggle_last_committed_word(), EngineAction::PassThrough);
    }
    assert_eq!(telex("xin \x08s"), "xín");
}

#[test]
fn custom_keymap_brackets_are_delimiters_when_remapped() {
    let set = |c: &mut Config| {
        c.input_method = InputMethod::Custom;
        c.custom_keymap = CustomKeyMap {
            quick_o_horn_key: ';',
            quick_u_horn_key: '\'',
            ..CustomKeyMap::default()
        };
    };
    assert_cases(
        set,
        &[
            ("[vieejt] ", "[việt] "),
            ("tieesng[1] ", "tiếng[1] "),
            ("chuwx[ ", "chữ[ "),
            ("; ' ", "ơ ư "),
        ],
    );
    assert_cases(
        |c| c.input_method = InputMethod::Custom,
        &[("[ ] t] ", "ơ ư tư ")],
    );
}

#[test]
fn viqr_punctuation_with_nothing_to_modify_is_a_delimiter() {
    assert_cases(
        |c| c.input_method = InputMethod::Viqr,
        &[
            ("(ba.n) ", "(bạn) "),
            ("ba-lo^ ", "ba-lô "),
            ("(Vie^.t Nam) ", "(Việt Nam) "),
            ("xa^y-du+.ng ", "xây-dựng "),
            ("co^ng-tie^'ng ", "công-tiếng "),
            ("...tie^'ng ", "...tiếng "),
            ("(tie^'ng) ", "(tiếng) "),
            ("tie^'ng ", "tiếng "),
            ("a^^^ ", "a^^ "),
            ("'ba.n ", "'bạn "),
        ],
    );
}

#[test]
fn viqr_backslash_escapes_the_next_mark() {
    assert_cases(
        |c| c.input_method = InputMethod::Viqr,
        &[
            ("ddi\\. ", "đi. "),
            ("dda^u\\? ", "đâu? "),
            ("xa~\\-ho^.i ", "xã-hội "),
            ("sao\\? ", "sao? "),
            ("src\\main ", "src\\main "),
            ("C:\\Users\\tie^'ng ", "C:\\Users\\tie^'ng "),
        ],
    );
    assert_cases(
        |c| {
            c.input_method = InputMethod::Viqr;
            c.auto_capitalize_sentence = true;
        },
        &[
            ("ddi\\. chao ", "đi. Chao "),
            ("ddi.. chao ", "đi. Chao "),
            ("anh?? chao ", "anh? Chao "),
            ("ddi! chao ", "đi! Chao "),
        ],
    );
}

#[test]
fn text_typed_outside_vietnamese_mode_consumes_the_sentence_capital() {
    let cfg = Config {
        auto_capitalize_sentence: true,
        ..Default::default()
    };
    let mut engine = Engine::new(cfg.clone());
    let mut screen = String::new();
    feed(&mut engine, &mut screen, "xin. ");
    engine.set_vietnamese_enabled(false);
    feed(&mut engine, &mut screen, "hello big ");
    engine.set_vietnamese_enabled(true);
    feed(&mut engine, &mut screen, "world ");
    assert_eq!(screen, "xin. hello big world ");

    let mut temporary = Engine::new(cfg);
    let mut temp_screen = String::new();
    feed(&mut temporary, &mut temp_screen, "Hi. ");
    temporary.set_temporary_english(true);
    feed(&mut temporary, &mut temp_screen, "hello ");
    temporary.set_temporary_english(false);
    feed(&mut temporary, &mut temp_screen, "xin ");
    assert_eq!(temp_screen, "Hi. hello xin ");
}

#[test]
fn sentence_capital_applies_to_quick_bracket_vowels() {
    assert_cases(
        |c| c.auto_capitalize_sentence = true,
        &[
            ("xong. [r laij", "xong. Ở lại"),
            ("xong. ]", "xong. Ư"),
            ("abc. [ kia", "abc. Ơ kia"),
            ("xong. w", "xong. Ư"),
            ("xong. [[", "xong. ["),
        ],
    );
}

#[test]
fn www_host_names_keep_all_three_letters() {
    assert_cases(
        |_| {},
        &[
            ("www.google.com ", "www.google.com "),
            ("www.google.com/tooi ", "www.google.com/tooi "),
            ("wwww.google.com/tooi ", "www.google.com/tooi "),
            ("w ww www ", "ư w ww "),
            ("WWW.GOOGLE.COM ", "WWW.GOOGLE.COM "),
            ("xem www.google.com nhes ", "xem www.google.com nhé "),
            ("ww\x08w", "ư"),
        ],
    );
}

#[test]
fn removing_a_tone_survives_the_delimiter() {
    assert_cases(
        |_| {},
        &[
            ("hatsz ", "hat "),
            ("matsz ", "mat "),
            ("hocjz ", "hoc "),
            ("chucsz ", "chuc "),
            ("vieetsz ", "viêt "),
            ("masz ", "ma "),
            ("hatszs ", "hát "),
            ("hertz quartz ", "hertz quartz "),
            ("Hertz ", "Hertz "),
        ],
    );
    assert_cases(
        |c| c.input_method = InputMethod::Vni,
        &[("cat10 ", "cat "), ("vie6t50 ", "viêt ")],
    );
}

#[test]
fn quick_start_consonant_follows_capitals_and_backspace() {
    assert_cases(
        |c| c.quick_start_consonant = true,
        &[
            ("FAF ", "PHÀ "),
            ("JAF ", "GIÀ "),
            ("WA ", "QUA "),
            ("Faf ", "Phà "),
            ("faf ", "phà "),
            ("f\x08m ", "pm "),
            ("f\x08 ", "p "),
        ],
    );
    assert_cases(
        |c| c.quick_end_consonant = true,
        &[("lak\x08 ", "lac "), ("khaks ", "khách "), ("MAG ", "MANG ")],
    );
}

#[test]
fn literal_brackets_end_the_word_instead_of_breaking_it() {
    assert_cases(
        |_| {},
        &[
            ("chuwx]] ", "chữ] "),
            ("baif[[ ", "bài[ "),
            ("tooi]] ", "tôi] "),
            ("vieejt[[1]] ", "việt[1] "),
            ("ddieefu[[ ", "điều[ "),
            ("abc]] ", "abc] "),
            ("[[vieejt ", "[việt "),
            ("[[Tieesng Vieejt]] ", "[Tiếng Việt] "),
            ("[[[ ", "[[ "),
            ("{{vieejt}} ", "{việt} "),
            ("as]] ", "á] "),
            ("chuwx]]\x08s ", "chứ "),
            ("t] t[ ", "tư tơ "),
        ],
    );
}

#[test]
fn english_words_with_a_late_doubled_letter_keep_every_letter() {
    let words = "daddy cocoon mongoose diddle veneer address class add odd keep book good ";
    assert_eq!(telex(words), words);
    assert_cases(|_| {}, &[("ddd ", "dd "), ("tooo ", "too "), ("beee ", "bee ")]);
}

#[test]
fn custom_horn_key_still_types_a_standalone_u_horn() {
    let set = |c: &mut Config| {
        c.input_method = InputMethod::Custom;
        c.custom_keymap = CustomKeyMap {
            breve_a: '8',
            ..CustomKeyMap::default()
        };
    };
    assert_cases(
        set,
        &[
            ("w ", "ư "),
            ("tw ", "tư "),
            ("tuw ", "tư "),
            ("a8n ", "ăn "),
            ("ww ", "w "),
            ("thuowng ", "thương "),
        ],
    );
    assert_cases(|c| c.input_method = InputMethod::Vni, &[("t7 ", "t7 ")]);
}

#[test]
fn marks_land_on_the_right_vowel_without_spell_check() {
    let cases = [
        ("hoawcj ", "hoặc "),
        ("hoacwj ", "hoặc "),
        ("ngoawcj ", "ngoặc "),
        ("choawn ", "choăn "),
        ("khoawn ", "khoăn "),
        ("xoawns ", "xoắn "),
        ("loawts ", "loắt "),
        ("hoawms ", "hoắm "),
        ("khoaof ", "khoào "),
        ("khoeof ", "khoèo "),
        ("ngoeof ", "ngoèo "),
        ("ngoaos ", "ngoáo "),
        ("cuuw ", "cưu "),
        ("tooi muoons ddi ", "tôi muốn đi "),
    ];
    for auto_restore in [true, false] {
        assert_cases(
            |c| {
                c.spelling_check = false;
                c.auto_restore_wrong_word = auto_restore;
            },
            &cases,
        );
    }
    assert_cases(
        |c| {
            c.spelling_check = false;
            c.input_method = InputMethod::Vni;
        },
        &[("luu75 ", "lựu ")],
    );
}

#[test]
fn classic_tone_style_moves_the_tone_when_a_final_consonant_arrives() {
    assert_cases(
        |c| c.modern_tone = false,
        &[
            ("hoasn ", "hoán "),
            ("toafn ", "toàn "),
            ("hoafn ", "hoàn "),
            ("hoafng ", "hoàng "),
            ("thuysnh ", "thuýnh "),
            ("huyfnh ", "huỳnh "),
            ("huysch ", "huých "),
            ("tuyst ", "tuýt "),
            ("suyst ", "suýt "),
            ("khoarng ", "khoảng "),
            ("choejt ", "choẹt "),
            ("hoans ", "hoán "),
            ("hoaf ", "hòa "),
        ],
    );
    assert_cases(
        |c| {
            c.modern_tone = false;
            c.input_method = InputMethod::Vni;
        },
        &[("d9oa2n ", "đoàn "), ("hoa2ng ", "hoàng "), ("toa1n ", "toán ")],
    );
    assert_cases(
        |c| {
            c.modern_tone = false;
            c.input_method = InputMethod::Viqr;
        },
        &[("toa'n ", "toán ")],
    );
}

fn hydrate_then(doc: &str, key: char) -> String {
    let mut engine = Engine::new(Config::default());
    engine.hydrate_word(doc);
    let mut screen = String::from(doc);
    apply_action(&mut screen, engine.process_key(key), Some(key));
    screen
}

#[test]
fn tone_on_the_onset_glide_is_treated_as_the_syllable_tone() {
    assert_eq!(hydrate_then("gía", 'f'), "già");
    assert_eq!(hydrate_then("gìa", 's'), "giá");
    assert_eq!(hydrate_then("gía", 'z'), "gia");
    assert_eq!(hydrate_then("gía", 's'), "gias");
    assert_eq!(hydrate_then("giá", 'f'), "già");
    for modern in [true, false] {
        assert_eq!(normalize_tone_style("gía gìa", modern), "giá già");
        assert_eq!(normalize_tone_style("qủa qúi", modern), "quả quí");
        assert_eq!(normalize_tone_style("qúy qùynh hòan", modern), "quý quỳnh hoàn");
    }
}

#[test]
fn q_without_u_is_not_a_vietnamese_onset() {
    assert_cases(
        |_| {},
        &[
            ("QOS ", "QOS "),
            ("QAs ", "QAs "),
            ("QAR ", "QAR "),
            ("qas ", "qas "),
            ("qos ", "qos "),
            ("QA ", "QA "),
            ("quas ", "quá "),
            ("quys ", "quý "),
            ("quoocs ", "quốc "),
        ],
    );
}

#[test]
fn rime_ueu_is_typeable() {
    assert_cases(|_| {}, &[("ngueeuf ", "nguều "), ("ngoaof ", "ngoào ")]);
}

#[test]
fn custom_keymap_shares_one_circumflex_key() {
    let all = |c: &mut Config| {
        c.input_method = InputMethod::Custom;
        c.custom_keymap = CustomKeyMap {
            circumflex_a: '6',
            circumflex_e: '6',
            circumflex_o: '6',
            ..CustomKeyMap::default()
        };
    };
    assert_cases(
        all,
        &[
            ("ca6n ", "cân "),
            ("ke6n ", "kên "),
            ("co6n ", "côn "),
            ("toi6 ", "tôi "),
            ("a6 e6 o6 ", "â ê ô "),
            ("tie6ngs ", "tiếng "),
            ("kho6ng ", "không "),
            ("a66 ", "a6 "),
        ],
    );
    let two = |c: &mut Config| {
        c.input_method = InputMethod::Custom;
        c.custom_keymap = CustomKeyMap {
            circumflex_a: '6',
            circumflex_e: '6',
            ..CustomKeyMap::default()
        };
    };
    assert_cases(
        two,
        &[
            ("ca6n ", "cân "),
            ("ke6n ", "kên "),
            ("coon ", "côn "),
            ("co6 ", "co6 "),
        ],
    );
}

#[test]
fn abbreviations_starting_with_d_stroke_accept_another_d() {
    assert_cases(
        |_| {},
        &[
            ("DDKKD ", "ĐKKD "),
            ("DDKD ", "ĐKD "),
            ("DDTDD ", "ĐTĐ "),
            ("DDLDD ", "ĐLĐ "),
            ("DDHDDCDD ", "ĐHĐCĐ "),
            ("HDDLDD ", "HĐLĐ "),
            ("DDHQG ", "ĐHQG "),
            ("ddd ", "dd "),
            ("DDD ", "DD "),
            ("ddi dduowngf ", "đi đường "),
        ],
    );
    assert_cases(
        |c| c.input_method = InputMethod::Vni,
        &[("D9TD9 ", "ĐTĐ "), ("D9KKD ", "ĐKKD ")],
    );
}

#[test]
fn letter_quick_key_pressed_twice_stays_a_letter_inside_the_word() {
    let set = |c: &mut Config| {
        c.input_method = InputMethod::Custom;
        c.custom_keymap = CustomKeyMap {
            quick_o_horn_key: 'q',
            ..CustomKeyMap::default()
        };
    };
    assert_cases(
        set,
        &[
            ("qquas ", "quá "),
            ("qquaq ", "quaq "),
            ("q ", "ơ "),
            ("tq ", "tơ "),
            ("qq\x08\x08q ", "ơ "),
            ("[[ ", "[[ "),
            ("chuwx]] ", "chữ] "),
            ("tqq ", "tq "),
        ],
    );
}

#[test]
fn stepping_back_over_a_delimiter_rewinds_the_sentence_capital() {
    let config = || Config {
        auto_capitalize_sentence: true,
        ..Default::default()
    };
    for (before, after, expected) in [
        ("abc.", " xin", "abc xin"),
        ("xong. ", "org ", "xong.org "),
        ("abc. ", " xin", "abc. Xin"),
        ("abc\n", "xin", "abcxin"),
    ] {
        let mut engine = Engine::new(config());
        let mut screen = simulate(&mut engine, before);
        engine.step_back_delimiter();
        screen.pop();
        feed(&mut engine, &mut screen, after);
        assert_eq!(screen, expected, "{before:?} {after:?}");
    }
    let mut engine = Engine::new(config());
    let mut screen = simulate(&mut engine, "abc\n");
    engine.reset_word();
    feed(&mut engine, &mut screen, "xin");
    assert_eq!(screen, "abc\nXin");
}
