use mskey_core::{
    CaseTransform, Charset, Config, ConvertEncoding, CustomKeyMap, Engine,
    EngineAction, InputMethod, MacroEntry, SwitchPreset, convert_text, convert_with_encoding,
    detect_convert_encoding, normalize_tone_style, strip_vietnamese_diacritics, update,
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

#[test]
fn uo_open_and_closed_syllables_and_gieng() {
    assert_eq!(type_with(|_| {}, "thuowr "), "thuở ");
    assert_eq!(type_with(|_| {}, "thuorw "), "thuở ");
    assert_eq!(type_with(|_| {}, "huow "), "huơ ");
    assert_eq!(type_with(|_| {}, "tuowi "), "tươi ");
    assert_eq!(type_with(|_| {}, "thuowng "), "thương ");
    assert_eq!(type_with(|_| {}, "gieeng gieengf gieengs gieecs "), "giêng giềng giếng giếc ");
    assert_eq!(type_with(|_| {}, "quyts quytj "), "quýt quỵt ");
    assert_eq!(type_with(|c| c.input_method = InputMethod::Vni, "quyt5 quyt2 quyt52 "), "quỵt quyt2 quyt52 ");
}

#[test]
fn user_dict_and_ethnic_words_preserved_on_auto_restore() {
    let dak_lak = type_with(|_| {}, "DDawsk Lawsk ");
    assert_eq!(dak_lak, "Đắk Lắk ");
    let custom = type_with(
        |c| {
            c.spelling_check = false;
            c.user_dict_words = vec!["brô".into(), "krông".into()];
        },
        "broo kroong ",
    );
    assert_eq!(custom, "brô krông ");
}

#[test]
fn backspace_syncs_raw_and_multi_unit_charsets() {
    assert_eq!(type_with(|_| {}, "haf\x08ello "), "hello ");
    assert_eq!(type_with(|_| {}, "how\x08ello "), "hello ");
    assert_eq!(type_with(|_| {}, "cas\x08ane "), "cane ");
    assert_eq!(type_with(|c| c.modern_tone = false, "toasn\x08 "), "tóa ");

    let vni_cfg = Config {
        charset: Charset::VniWindows,
        ..Config::default()
    };
    let mut engine = Engine::new(vni_cfg);
    let screen = simulate(&mut engine, "has\x08o ");
    assert_eq!(screen, "ho ");

    let nfd_cfg = Config {
        charset: Charset::UnicodeComposite,
        ..Config::default()
    };
    let mut nfd_engine = Engine::new(nfd_cfg);
    let nfd_screen = simulate(&mut nfd_engine, "bas\x08a ");
    assert_eq!(nfd_screen, "ba ");
}

#[test]
fn quick_telex_start_and_end_consonants() {
    let qt = type_with(
        |c| c.quick_telex = true,
        "ccao ggaf kko nnayf ppoox qqa ttao ",
    );
    assert_eq!(qt, "chao già kho ngày phỗ qua thao ");

    let qs = type_with(|c| c.quick_start_consonant = true, "faf jaf waf free ");
    assert_eq!(qs, "phà già quà free ");

    let qe = type_with(
        |c| c.quick_end_consonant = true,
        "tieegs tihs khaks book ",
    );
    assert_eq!(qe, "tiếng tính khách book ");
}

#[test]
fn revert_guards_and_custom_keymap_options() {
    assert_eq!(type_with(|c| c.input_method = InputMethod::Vni, "a666 a888 o777 "), "a66 a88 o77 ");
    assert_eq!(type_with(|c| c.input_method = InputMethod::Viqr, "a^^^ "), "a^^ ");
    let custom = type_with(
        |c| {
            c.input_method = InputMethod::Custom;
            c.quick_w_to_u_horn = true;
            c.quick_brackets = true;
            c.custom_keymap = CustomKeyMap {
                horn_o: ']',
                horn_u: 'w',
                quick_u_horn: 'v',
                quick_o_horn_key: ';',
                quick_u_horn_key: '\'',
                ..CustomKeyMap::default()
            };
        },
        "v ; ' tuw to] ",
    );
    assert_eq!(custom, "ư ơ ư tư tơ ");
}

#[test]
fn sentence_autocap_ignores_urls_and_requires_whitespace() {
    let out = type_with(
        |c| c.auto_capitalize_sentence = true,
        "xem gonhanh.org nhes. tooi vui! ok",
    );
    assert_eq!(out, "xem gonhanh.org nhé. Tôi vui! Ok");
}

#[test]
fn macro_raw_match_dynamic_tokens_and_serialization() {
    let cfg = Config {
        macros: Config::parse_macro_text("# cmt\nddn:Đà Nẵng\ndt:{date}\nday:{time}\\nOk\n"),
        ..Config::default()
    };
    let mut engine = Engine::new(cfg.clone());
    engine.set_clock_offset_secs(7 * 3_600);
    assert_eq!(simulate(&mut engine, "ddn "), "Đà Nẵng ");
    let dt_out = simulate(&mut engine, "dt ");
    assert_eq!(dt_out.trim().len(), 10);
    assert!(dt_out.contains('/'));
    let multiline = simulate(&mut engine, "day ");
    assert!(multiline.contains('\n') && multiline.ends_with("Ok "));
    let exported = cfg.format_macro_text();
    assert!(exported.contains("day:{time}\\nOk"));
}

#[test]
fn encoding_detect_viqr_strip_title_and_evkey_import() {
    assert_eq!(strip_vietnamese_diacritics("Tiếng Việt Đắk Lắk"), "Tieng Viet Dak Lak");
    assert_eq!(
        convert_text("don't stop o'clock", Charset::Unicode, Charset::Unicode, CaseTransform::Title),
        "Don't Stop O'clock"
    );
    assert_eq!(
        convert_text("Tiếng Việt", Charset::Unicode, Charset::Unicode, CaseTransform::StripDiacritics),
        "Tieng Viet"
    );

    let viqr = convert_with_encoding(
        "Tiếng Việt Đắk",
        ConvertEncoding::Unicode,
        ConvertEncoding::Viqr,
        CaseTransform::None,
    );
    assert_eq!(viqr, "Tie^'ng Vie^.t DDa('k");
    let back = convert_with_encoding(&viqr, ConvertEncoding::Viqr, ConvertEncoding::Unicode, CaseTransform::None);
    assert_eq!(back, "Tiếng Việt Đắk");
    assert_eq!(detect_convert_encoding(&viqr), ConvertEncoding::Viqr);

    let tcvn = convert_text("Tiếng Việt", Charset::Unicode, Charset::Tcvn3, CaseTransform::None);
    let vni = convert_text("Tiếng Việt", Charset::Unicode, Charset::VniWindows, CaseTransform::None);
    let nfd = convert_text("Tiếng Việt", Charset::Unicode, Charset::UnicodeComposite, CaseTransform::None);
    assert_eq!(detect_convert_encoding(&tcvn), ConvertEncoding::Tcvn3);
    assert_eq!(detect_convert_encoding(&vni), ConvertEncoding::VniWindows);
    assert_eq!(detect_convert_encoding(&nfd), ConvertEncoding::UnicodeComposite);
    assert_eq!(detect_convert_encoding("Con mèo"), ConvertEncoding::Unicode);

    let ini = "setting{\nQTelex=1\nSStartConsonant=1\nSEndConsonant=1\nSKey=4\nShowOSD=1\n}\n[macro]\nddn:Đà Nẵng\\nVN\non_vn{\n*chrome*\n}\n";
    let imported = Config::import_evkey_tree(ini);
    assert!(imported.quick_telex && imported.quick_start_consonant && imported.quick_end_consonant);
    assert_eq!(imported.switch_preset, SwitchPreset::ShiftShift);
    assert!(imported.show_switch_osd);
    assert!(!imported.to_json_pretty().expect("serialize").contains("chrome"));
    assert_eq!(imported.macros.len(), 1);
    assert_eq!(imported.macros[0].expansion, "Đà Nẵng\nVN");
}

#[test]
fn smart_code_bypass_handles_code_urls_paths_and_emails() {
    let cfg = Config {
        smart_code_bypass: true,
        quick_w_to_u_horn: true,
        ..Default::default()
    };
    let mut engine = Engine::new(cfg.clone());

    assert_eq!(simulate(&mut engine, "getElementById "), "getElementById ");
    assert_eq!(simulate(&mut engine, "addEventListener "), "addEventListener ");
    assert_eq!(simulate(&mut engine, "iOS "), "iOS ");
    assert_eq!(simulate(&mut engine, "Tooi "), "Tôi ");
    assert_eq!(simulate(&mut engine, "if_else max_size is_valid as_str or_else "), "if_else max_size is_valid as_str or_else ");
    assert_eq!(simulate(&mut engine, "too_many __init__ "), "too_many __init__ ");
    assert_eq!(simulate(&mut engine, "v2s sha256 foo2 "), "v2s sha256 foo2 ");
    assert_eq!(simulate(&mut engine, "https://example.com/tooi "), "https://example.com/tooi ");
    assert_eq!(simulate(&mut engine, "wwww.google.com/tooi "), "www.google.com/tooi ");
    assert_eq!(simulate(&mut engine, "foo@bar.vn "), "foo@bar.vn ");
    assert_eq!(simulate(&mut engine, "C:\\Users\\tooi\\file "), "C:\\Users\\tooi\\file ");
    assert_eq!(simulate(&mut engine, "./src/tooi ../docs/vi ~/tooi "), "./src/tooi ../docs/vi ~/tooi ");
    assert_eq!(simulate(&mut engine, "tooi "), "tôi ");

    let simple_cfg = Config {
        quick_w_to_u_horn: false,
        smart_code_bypass: true,
        ..Default::default()
    };
    let mut simple_engine = Engine::new(simple_cfg);
    assert_eq!(simulate(&mut simple_engine, "www.google.com/tooi "), "www.google.com/tooi ");

    let vni_cfg = Config {
        input_method: InputMethod::Vni,
        smart_code_bypass: true,
        ..Default::default()
    };
    let mut vni = Engine::new(vni_cfg);
    assert_eq!(simulate(&mut vni, "quyt5 "), "quỵt ");
    assert_eq!(simulate(&mut vni, "quyt1 "), "quýt ");
}

#[test]
fn temporary_english_undo_last_word_and_hydrate_reedit() {
    let mut engine = Engine::new(Config::default());
    assert_eq!(simulate(&mut engine, "vieetj "), "việt ");
    engine.set_temporary_english(true);
    assert!(engine.config().vietnamese_enabled);
    assert!(engine.is_temporary_english());
    assert_eq!(simulate(&mut engine, "vieetj "), "vieetj ");
    engine.set_temporary_english(false);
    assert_eq!(simulate(&mut engine, "vieetj "), "việt ");

    let mut screen = String::from("việt ");
    let act1 = engine.toggle_last_committed_word();
    apply_action(&mut screen, act1, None);
    assert_eq!(screen, "vieetj ");
    let act2 = engine.toggle_last_committed_word();
    apply_action(&mut screen, act2, None);
    assert_eq!(screen, "việt ");

    let mut reedit = Engine::new(Config::default());
    reedit.hydrate_word("xin tiếng");
    assert_eq!(reedit.current_word(), "tiếng");
    let mut reedit_screen = String::from("xin tiếng");
    apply_action(&mut reedit_screen, reedit.process_key('f'), Some('f'));
    assert_eq!(reedit_screen, "xin tiềng");
}

#[test]
fn macro_cursor_clipboard_dates_tab_only_and_esc_user_dict() {
    let cfg = Config {
        macros: Config::parse_macro_text(
            "tag:<b>{cursor}</b>\ncb:Hi {clipboard}\ndt:{year}-{month}-{day} {date:YYYYMMDD} {weekday}\n",
        ),
        macro_trigger_tab_only: true,
        ..Default::default()
    };
    let mut engine = Engine::new(cfg.clone());
    engine.set_clock_offset_secs(0);
    engine.set_clipboard_text(Some("{date} $| raw".to_string()));

    assert_eq!(simulate(&mut engine, "tag "), "tag ");
    assert_eq!(engine.take_pending_cursor_left(), 0);

    let tab_tag = simulate(&mut engine, "tag\t");
    assert_eq!(tab_tag, "<b></b>");
    assert_eq!(engine.take_pending_cursor_left(), 4);

    let cb_out = simulate(&mut engine, "cb\t");
    assert_eq!(cb_out, "Hi {date} $| raw");
    assert_eq!(engine.take_pending_cursor_left(), 0);

    let dt_out = simulate(&mut engine, "dt\t");
    let dt_parts: Vec<&str> = dt_out.split_whitespace().collect();
    assert!(dt_parts.len() >= 3);
    assert_eq!(dt_parts[0].replace('-', ""), dt_parts[1]);
    assert!(dt_out.contains("Thứ ") || dt_out.contains("Chủ Nhật"));

    let mut esc_cfg = Config {
        auto_restore_wrong_word: true,
        ..Default::default()
    };
    let mut esc_engine = Engine::new(esc_cfg.clone());
    let s = simulate(&mut esc_engine, "boo\x1B ");
    assert_eq!(s, "boo ");
    assert_eq!(esc_engine.last_esc_word(), Some("boo"));
    assert_eq!(esc_engine.last_word_for_dict().as_deref(), Some("boo"));

    esc_cfg.user_dict_words = Config::parse_user_dict_text(&format!(
        "{}\n{}",
        esc_cfg.format_user_dict_text(),
        "boo"
    ));
    let mut dict_engine = Engine::new(esc_cfg);
    assert_eq!(simulate(&mut dict_engine, "boo "), "boo ");
}

#[test]
fn tone_normalization_profiles_and_update_helpers() {
    assert_eq!(normalize_tone_style("hòa khóa thúy English", true), "hoà khoá thuý English");
    assert_eq!(normalize_tone_style("hoà khoá thuý English", false), "hòa khóa thúy English");
    assert_eq!(
        convert_text("hòa", Charset::Unicode, Charset::Unicode, CaseTransform::NormalizeModernTone),
        "hoà"
    );

    let mut cfg = Config::default();

    assert!(cfg.apply_profile("Lập trình"));
    assert!(cfg.smart_code_bypass);
    assert!(cfg.macro_trigger_tab_only);
    cfg.modern_tone = false;
    cfg.save_current_as_profile("CustomTest");
    assert!(cfg.apply_profile("Soạn thảo"));
    assert!(cfg.auto_capitalize_sentence);
    assert!(cfg.apply_profile("CustomTest"));
    assert!(!cfg.modern_tone);
    assert!(update::is_newer_version("0.1.2", "v0.1.3"));
}

#[test]
fn oaw_oao_oeo_cuuw_tone_before_mod_and_english_collisions() {
    assert_eq!(
        type_with(
            |_| {},
            "hoawcj hoacwj bawn khoawn loawngf ngoawngf ngoaos ngoeof cuuw "
        ),
        "hoặc hoặc băn khoăn loằng ngoằng ngoáo ngoèo cưu "
    );
    assert_eq!(
        type_with(
            |_| {},
            "benhje benhfe chuanra huansa tuanfa luatja chechse ghenhfe "
        ),
        "bệnh bềnh chuẩn huấn tuần luật chếch ghềnh "
    );
    assert_eq!(type_with(|_| {}, "DDawks Lawks "), "Đắk Lắk ");
    assert_eq!(
        type_with(
            |_| {},
            "was won worst defend reset theme these there here hero visa virus sofa chose lose dose boxes xerox congo mono honor verse cheers refer refers veers texts nextjs "
        ),
        "was won worst defend reset theme these there here hẻo vía virus soà choé loé dose boxes xerox congo mono honor verse cheers refer refers veers texts nextjs "
    );
}

#[test]
fn u_horn_w_ee_circumflex_revert_and_english_guards() {
    assert_eq!(
        type_with(
            |_| {},
            "thuwor thuowr thuorw huwo huow khuwo khuow dduwocjw dduowcj dduocjw nuwocsw nuwocws nguwoif nguowif nguoifw nguwowif nguwoifw giuwax giuaxw giuwx giuxw huowu huwou huouw ruowuj ruwouj ruoujw cuuws cuwus cuusw luuw luwu quawmf quawts "
        ),
        "thuở thuở thuở huơ huơ khuơ khuơ được được được nước nước người người người người người giữa giữa giữ giữ hươu hươu hươu rượu rượu rượu cứu cứu cứu lưu lưu quằm quắt "
    );

    assert_eq!(
        type_with(
            |_| {},
            "tieesng tieseng tiengse tieejt vieejt viejte gieengs giengse quyeets quyetes quyetse nguyeenx nguyexne nguyenxe yeeu yeue hieeur hieure gheenhf ghenhfe ngheenh nghenhe ddeem ddeme demde "
        ),
        "tiếng tiếng tiếng tiệt việt việt giếng giếng quyết quyết quyết nguyễn nguyễn nguyễn yêu yêu hiểu hiểu ghềnh ghềnh nghênh nghênh đêm đêm đêm "
    );

    assert_eq!(
        type_with(
            |_| {},
            "beee\x08e beee\x08\x08ee tuww\x08w sww\x08w ddd\x08d cooo\x08o toiss\x08s beee\x08t tuww\x08i sww tuww coww boook ddeee "
        ),
        "bê bê tư sư đ cô tói bet tui sw tuw cow book đee "
    );

    assert_eq!(
        type_with(
            |_| {},
            "pw kw didn't hadn't doesn't wasn't foos jaws wasm github vercel nextjs svelte typescript javascript regex mutex tokio serde tweet tweets tweeting attendee attendees vars cors "
        ),
        "pw kw didn't hadn't doesn't wasn't foos jaws wasm github vercel nextjs svelte typescript javascript regex mutex tokio serde tweet tweets tweeting attendee attendees vars cors "
    );

    assert_eq!(
        type_with(
            |_| {},
            "two who why what when where which while white switch sweet swim swap swift dwarf dwell twin twice twist tween between window windows follow followed following browser browsers network networks software hardware workflow workspace framework frameworks password passwords download downloads forward backward keyword keywords new views reviews engineer engineers feedback weekend delete select "
        ),
        "two who why what when where which while white switch sweet swim swap swift dwarf dwell twin twice twist tween between window windows follow followed following browser browsers network networks software hardware workflow workspace framework frameworks password passwords download downloads forward backward keyword keywords new views reviews engineer engineers feedback weekend delete select "
    );

    assert_eq!(type_with(|_| {}, "new"), "new");
    assert_eq!(type_with(|_| {}, "view"), "view");
    assert_eq!(type_with(|_| {}, "review"), "review");
    assert_eq!(type_with(|_| {}, "kw"), "kw");
    assert_eq!(type_with(|_| {}, "pw"), "pw");
    assert_eq!(type_with(|_| {}, "quw"), "quw");
    assert_eq!(type_with(|_| {}, "ghw"), "ghw");
    assert_eq!(type_with(|_| {}, "nghw"), "nghw");
}

#[test]
fn legacy_config_turns_switch_popup_off_once() {
    let legacy = r#"{"vietnamese_enabled":true,"show_switch_osd":true,"show_caret_osd":true}"#;
    let migrated = Config::from_json_str(legacy).expect("parse legacy config");
    assert!(!migrated.show_switch_osd);
    assert!(!migrated.show_caret_osd);
    assert_eq!(migrated.config_version, 1);

    let mut chosen = migrated.clone();
    chosen.show_switch_osd = true;
    chosen.show_caret_osd = true;
    let saved = chosen.to_json_pretty().expect("serialize config");
    assert!(saved.contains("\"config_version\": 1"));
    let reloaded = Config::from_json_str(&saved).expect("reload config");
    assert!(reloaded.show_switch_osd);
    assert!(reloaded.show_caret_osd);

    let fresh = Config::from_json_str(&Config::default().to_json_pretty().unwrap()).unwrap();
    assert_eq!(fresh, Config::default());
    assert!(!fresh.show_switch_osd);
}

#[test]
fn keys_typed_outside_vietnamese_mode_forget_the_previous_word() {
    let mut engine = Engine::new(Config::default());
    let mut screen = String::new();
    feed(&mut engine, &mut screen, "vieetj ");
    engine.set_vietnamese_enabled(false);
    feed(&mut engine, &mut screen, "abc");
    engine.set_vietnamese_enabled(true);
    feed(&mut engine, &mut screen, "\x08s");
    assert_eq!(screen, "việt abs");
    assert_eq!(engine.current_word(), "s");

    let mut held = Engine::new(Config::default());
    let mut held_screen = String::new();
    feed(&mut held, &mut held_screen, "vieetj ");
    held.set_temporary_english(true);
    feed(&mut held, &mut held_screen, "abc");
    held.set_temporary_english(false);
    feed(&mut held, &mut held_screen, "\x08s");
    assert_eq!(held_screen, "việt abs");

    let mut synced = Engine::new(Config::default());
    let mut synced_screen = String::new();
    feed(&mut synced, &mut synced_screen, "vieetj ");
    let on = synced.config().clone();
    synced.update_config(Config {
        vietnamese_enabled: false,
        ..on.clone()
    });
    feed(&mut synced, &mut synced_screen, "abc");
    synced.update_config(on);
    feed(&mut synced, &mut synced_screen, "\x08s");
    assert_eq!(synced_screen, "việt abs");

    for temporary in [false, true] {
        let mut bypassed = Engine::new(Config::default());
        let mut bypassed_screen = String::new();
        feed(&mut bypassed, &mut bypassed_screen, "vieetj ");
        if temporary {
            bypassed.set_temporary_english(true);
            bypassed.set_temporary_english(false);
        } else {
            bypassed.set_vietnamese_enabled(false);
            bypassed.set_vietnamese_enabled(true);
        }
        bypassed_screen.push_str("abc");
        feed(&mut bypassed, &mut bypassed_screen, "\x08s");
        assert_eq!(bypassed_screen, "việt abs", "temporary {temporary}");
    }
}

#[test]
fn undo_toggle_on_the_active_word_always_rewrites_the_screen() {
    let mut engine = Engine::new(Config::default());
    let mut screen = String::new();
    feed(&mut engine, &mut screen, "pass");
    assert_eq!(screen, "pas");
    assert_eq!(engine.raw_word(), "pass");

    let to_raw = engine.toggle_last_committed_word();
    assert_eq!(
        to_raw,
        EngineAction::Replace {
            backspaces: 0,
            text: "s".into()
        }
    );
    apply_action(&mut screen, to_raw, None);
    assert_eq!(screen, "pass");
    assert_eq!(engine.current_word(), "pass");

    let back = engine.toggle_last_committed_word();
    apply_action(&mut screen, back, None);
    assert_eq!(screen, "pas");
    assert_eq!(engine.current_word(), "pas");

    let mut plain = Engine::new(Config::default());
    let mut plain_screen = String::new();
    feed(&mut plain, &mut plain_screen, "pa");
    assert_eq!(plain.toggle_last_committed_word(), EngineAction::PassThrough);
}

#[test]
fn undo_toggle_twice_keeps_backspace_in_step_with_the_raw_keys() {
    let untouched = type_with(|_| {}, "vieetj\x08\x08k ");
    assert_eq!(untouched, "vik ");

    let mut engine = Engine::new(Config::default());
    let mut screen = String::new();
    feed(&mut engine, &mut screen, "vieetj");
    let to_raw = engine.toggle_last_committed_word();
    apply_action(&mut screen, to_raw, None);
    assert_eq!(screen, "vieetj");
    let back = engine.toggle_last_committed_word();
    apply_action(&mut screen, back, None);
    assert_eq!(screen, "việt");
    feed(&mut engine, &mut screen, "\x08\x08");
    assert_eq!(engine.raw_word(), "vi");
    feed(&mut engine, &mut screen, "k ");
    assert_eq!(screen, untouched);
}

#[test]
fn tcvn3_keeps_plain_capitals_and_lowers_only_accented_ones() {
    let to_tcvn3 = |s: &str| convert_text(s, Charset::Unicode, Charset::Tcvn3, CaseTransform::None);
    assert_eq!(to_tcvn3("ANH EM"), "ANH EM");
    assert_eq!(to_tcvn3("AEIOUY aeiouy Anh Yeu"), "AEIOUY aeiouy Anh Yeu");
    assert_eq!(to_tcvn3("Á È Ỷ"), to_tcvn3("á è ỷ"));
    assert_ne!(to_tcvn3("ĐĂÂÊÔƠƯ"), to_tcvn3("đăâêôơư"));
    assert_eq!(
        to_tcvn3("VIỆT NAM"),
        format!("VI{}T NAM", to_tcvn3("ệ"))
    );
    let shout = "ANH YÊU EM";
    let back = convert_text(&to_tcvn3(shout), Charset::Tcvn3, Charset::Unicode, CaseTransform::None);
    assert_eq!(back, "ANH YÊU EM");
}

#[test]
fn composite_text_is_detected_after_a_leading_wide_letter() {
    for sample in ["Đường ước", "ước mơ", "Ưu tiên số một", "Đắk Lắk"] {
        let nfd = convert_text(sample, Charset::Unicode, Charset::UnicodeComposite, CaseTransform::None);
        assert_ne!(nfd, sample);
        assert_eq!(detect_convert_encoding(&nfd), ConvertEncoding::UnicodeComposite, "{sample}");
        assert_eq!(detect_convert_encoding(sample), ConvertEncoding::Unicode, "{sample}");
        assert_eq!(
            convert_with_encoding(&nfd, detect_convert_encoding(&nfd), ConvertEncoding::Unicode, CaseTransform::None),
            sample
        );
    }
}

#[test]
fn macro_text_round_trips_any_expansion_and_still_reads_older_files() {
    let expansions = [
        r"C:\new\notes",
        r"\\server\share\",
        "Trân trọng, ",
        "   ",
        "\tindented\t",
        "line one\nline two\r\nline three\n",
        "lone return\r",
        r"literal \n, \e, \r and \\",
        "trailing nbsp\u{a0}",
        "",
        " leading space",
        "a:b:c",
        "# not a comment",
    ];
    let cfg = Config {
        macros: expansions
            .iter()
            .enumerate()
            .map(|(i, expansion)| MacroEntry {
                shortcut: format!("m{i}"),
                expansion: (*expansion).into(),
                enabled: true,
            })
            .collect(),
        ..Config::default()
    };
    let text = cfg.format_macro_text();
    assert_eq!(text.lines().count(), expansions.len() + 1);
    assert!(text.lines().any(|line| line == r"m0:C:\\new\\notes"));
    assert_eq!(Config::parse_macro_text(&text), cfg.macros);
    let notepad_copy = format!("\u{feff}{}", text.replace('\n', "\r\n"));
    assert_eq!(Config::parse_macro_text(&notepad_copy), cfg.macros);
    let reexported = Config {
        macros: Config::parse_macro_text(&text),
        ..Config::default()
    };
    assert_eq!(reexported.format_macro_text(), text);

    let older = [
        "# MS Key Macros",
        r"path:C:\Users\me",
        r"unc:\\server\share",
        r"nl:a\nb",
        r"end:tail\e ",
        "",
    ]
    .join("\n");
    let parsed = Config::parse_macro_text(&older);
    let read: Vec<(&str, &str)> = parsed
        .iter()
        .map(|m| (m.shortcut.as_str(), m.expansion.as_str()))
        .collect();
    assert_eq!(
        read,
        [
            ("path", r"C:\Users\me"),
            ("unc", r"\\server\share"),
            ("nl", "a\nb"),
            ("end", r"tail\e"),
        ]
    );
    let bare = Config::parse_macro_text(&format!("\u{feff}{}\n", r"unc:\\server\share"));
    assert_eq!(bare[0].shortcut, "unc");
    assert_eq!(bare[0].expansion, r"\\server\share");
}

#[test]
fn custom_date_format_keeps_single_letters_between_tokens() {
    let cfg = Config {
        macros: Config::parse_macro_text(
            "iso:{date:YYYY-MM-DDTHH:mm:ssZ}\ngio:{date:HHhmm}\njp:{date:YYYY年MM月DD日}\nword:{date:hmm common DDth}\n",
        ),
        ..Config::default()
    };
    let mut engine = Engine::new(cfg);
    engine.set_clock_offset_secs(7 * 3_600);
    let shape = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_ascii_digit() { '9' } else { c })
            .collect()
    };

    let iso = simulate(&mut engine, "iso ");
    assert_eq!(shape(iso.trim_end()), "9999-99-99T99:99:99Z", "{iso}");

    let gio = simulate(&mut engine, "gio ");
    assert_eq!(shape(gio.trim_end()), "99h99", "{gio}");

    let jp = simulate(&mut engine, "jp ");
    assert_eq!(shape(jp.trim_end()), "9999年99月99日", "{jp}");

    let word = simulate(&mut engine, "word ");
    assert_eq!(word.trim_end(), "hmm common DDth", "{word}");
}

#[test]
fn custom_date_format_replaces_tokens_but_not_letters_inside_words() {
    let cfg = Config {
        macros: Config::parse_macro_text(
            "vn:{date:DD tháng MM năm YYYY}\nen:{date:Month M, day D at H:m:s}\ntg:{date:YYYYMMDD-HHmmss}\nlit:{date:Ms MD Hm sms YYY ddd}\n",
        ),
        ..Config::default()
    };
    let mut engine = Engine::new(cfg);
    engine.set_clock_offset_secs(7 * 3_600);
    let digits = |s: &str, n: usize| s.len() == n && s.chars().all(|c| c.is_ascii_digit());
    let number = |s: &str| !s.is_empty() && s.len() <= 2 && s.chars().all(|c| c.is_ascii_digit());

    let vn = simulate(&mut engine, "vn ");
    let vn_parts: Vec<&str> = vn.trim_end().split(' ').collect();
    assert_eq!(vn_parts.len(), 5, "{vn}");
    assert_eq!((vn_parts[1], vn_parts[3]), ("tháng", "năm"), "{vn}");
    assert!(digits(vn_parts[0], 2) && digits(vn_parts[2], 2) && digits(vn_parts[4], 4), "{vn}");

    let en = simulate(&mut engine, "en ");
    let en_rest = en.trim_end().strip_prefix("Month ").unwrap_or_else(|| panic!("{en}"));
    let (month, en_rest) = en_rest.split_once(", day ").unwrap_or_else(|| panic!("{en}"));
    let (day, clock) = en_rest.split_once(" at ").unwrap_or_else(|| panic!("{en}"));
    let clock_parts: Vec<&str> = clock.split(':').collect();
    assert!(number(month) && number(day), "{en}");
    assert!(clock_parts.len() == 3 && clock_parts.iter().all(|p| number(p)), "{en}");

    let tg = simulate(&mut engine, "tg ");
    let (date, time) = tg.trim_end().split_once('-').unwrap_or_else(|| panic!("{tg}"));
    assert!(digits(date, 8) && digits(time, 6), "{tg}");
    assert_eq!(&date[..4], vn_parts[4]);

    let lit = simulate(&mut engine, "lit ");
    let weekday = lit.trim_end().strip_prefix("Ms MD Hm sms YYY ").unwrap_or_else(|| panic!("{lit}"));
    assert!(weekday.starts_with("Thứ ") || weekday == "Chủ Nhật", "{lit}");
}
