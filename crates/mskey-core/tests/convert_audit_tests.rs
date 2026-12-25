use mskey_core::converter_extra::{from_viqr, to_viqr};
use mskey_core::{
    CaseTransform, ConvertEncoding, apply_case_transform, convert_with_encoding,
    detect_convert_encoding,
};

const VI_DIC: &str = include_str!("../data/vi.dic");

const PROSE: &[&str] = &[
    "Công ty Thịnh Long - Hà Nội",
    "Cộng hòa xã hội chủ nghĩa Việt Nam",
    "Độc lập - Tự do - Hạnh phúc",
    "Đơn giá: 5 triệu đồng, chưa gồm thuế.",
    "Hôm nay tôi có đi làm ở nhà máy",
    "Bạn đi ra. Ăn chưa?",
    "Kính gửi quý khách hàng",
    "Trăm năm trong cõi người ta",
];

fn encode(text: &str, to: ConvertEncoding) -> String {
    convert_with_encoding(text, ConvertEncoding::Unicode, to, CaseTransform::None)
}

fn auto_to_unicode(text: &str) -> String {
    convert_with_encoding(
        text,
        detect_convert_encoding(text),
        ConvertEncoding::Unicode,
        CaseTransform::None,
    )
}

#[test]
fn sentence_case_needs_whitespace_after_the_terminator() {
    for (input, expected) in [
        (
            "giá 1.5 triệu đồng tại google.com nhé. xong",
            "Giá 1.5 triệu đồng tại google.com nhé. Xong",
        ),
        ("gonhanh.org tốt", "Gonhanh.org tốt"),
        ("3.5 kg", "3.5 kg"),
        ("v.v. xin", "V.v. Xin"),
        ("xin chào. tôi", "Xin chào. Tôi"),
        ("\"đi đâu?\" anh hỏi", "\"Đi đâu?\" Anh hỏi"),
        ("(xong.) tiếp theo", "(Xong.) Tiếp theo"),
        ("thật à?! ừ... rồi", "Thật à?! Ừ... Rồi"),
        ("dòng một\ndòng HAI", "Dòng một\nDòng hai"),
        ("xong. \"tiếp\" đi", "Xong. \"Tiếp\" đi"),
    ] {
        assert_eq!(
            apply_case_transform(input, CaseTransform::Sentence),
            expected
        );
    }
}

#[test]
fn title_case_ignores_combining_marks_and_digits() {
    let nfd = encode("tiếng việt nam", ConvertEncoding::UnicodeComposite);
    assert_eq!(
        apply_case_transform(&nfd, CaseTransform::Title),
        encode("Tiếng Việt Nam", ConvertEncoding::UnicodeComposite)
    );
    for (input, expected) in [
        ("giải 2nd và 3rd", "Giải 2nd Và 3rd"),
        ("nhạc 90's hay", "Nhạc 90's Hay"),
        ("don't stop", "Don't Stop"),
    ] {
        assert_eq!(apply_case_transform(input, CaseTransform::Title), expected);
    }
}

#[test]
fn wide_punctuation_does_not_hide_a_legacy_charset() {
    for (input, encoding, expected) in [
        (
            "C«ng ty “ThÞnh Long” – Hµ Néi",
            ConvertEncoding::Tcvn3,
            "Công ty “Thịnh Long” – Hà Nội",
        ),
        (
            "Coâng ty “Thònh Long” – Haø Noäi",
            ConvertEncoding::VniWindows,
            "Công ty “Thịnh Long” – Hà Nội",
        ),
        (
            "§¬n gi¸: 5 triÖu…",
            ConvertEncoding::Tcvn3,
            "Đơn giá: 5 triệu…",
        ),
        ("“TiÕng ViÖt”", ConvertEncoding::Tcvn3, "“Tiếng Việt”"),
        ("Tieáng Vieät…", ConvertEncoding::VniWindows, "Tiếng Việt…"),
        ("“Tie^'ng Vie^.t”", ConvertEncoding::Viqr, "“Tiếng Việt”"),
        (
            "Tie^'ng\u{A0}Vie^.t",
            ConvertEncoding::Viqr,
            "Tiếng\u{A0}Việt",
        ),
    ] {
        assert_eq!(detect_convert_encoding(input), encoding, "{input}");
        assert_eq!(auto_to_unicode(input), expected);
    }
}

#[test]
fn ascii_urls_code_and_english_are_not_viqr() {
    for text in [
        "https://example.com/page?id=1",
        "example.com/page?id",
        "foo+bar",
        "data(x)",
        "C:\\data(1)",
        "print(data(1))",
        "a(n) = a(n-1) + 1",
        "la(m)",
        "call data(x) foo+bar address",
        "Read the file. See https://site.com/page?id=1 please. Go to me.",
        "ddos attack",
        "a^2 + b^2",
        "a^n + b^n",
        "so+1",
        "dd/mm/yyyy DD/MM/YYYY",
        "he's sure they've added it, isn't she?",
        "hello world.",
        "me^ a^b c^d e(f)",
        "co^ xa(q bo^v tu+k",
        "",
    ] {
        assert_eq!(
            detect_convert_encoding(text),
            ConvertEncoding::Unicode,
            "{text}"
        );
        assert_eq!(auto_to_unicode(text), text);
    }
}

#[test]
fn latin1_symbols_and_foreign_names_stay_unicode() {
    for text in [
        "© 2026 MS Key",
        "Windows® 11",
        "50 £",
        "«ok»",
        "20µm",
        "½ cup",
        "Müller",
        "5 × 3 = 15",
        "matrix m×n",
        "M×N",
        "naïve",
        "No\u{AD}te",
        "café, señor, você não está",
        "100 m² ở 25°",
    ] {
        assert_eq!(
            detect_convert_encoding(text),
            ConvertEncoding::Unicode,
            "{text}"
        );
        assert_eq!(auto_to_unicode(text), text);
    }
}

#[test]
fn short_unicode_vietnamese_is_never_read_as_a_legacy_charset() {
    for text in [
        "Công ty",
        "hôm nay",
        "hôm nay có",
        "có",
        "cá",
        "bé",
        "hè",
        "Bé Lan có xe",
        "Hoàng",
        "hoàn thành",
        "toán",
        "bò",
        "tôi có cá",
        "còn bé",
        "Công ty © 2026",
    ] {
        assert_eq!(auto_to_unicode(text), text);
    }
    for word in VI_DIC.lines().skip(1).map(str::trim) {
        assert_eq!(
            detect_convert_encoding(word),
            ConvertEncoding::Unicode,
            "{word}"
        );
    }
}

#[test]
fn unicode_pairs_of_latin1_words_are_never_read_as_a_legacy_charset() {
    let words: Vec<&str> = VI_DIC
        .lines()
        .skip(1)
        .map(str::trim)
        .filter(|word| !word.is_ascii() && word.chars().all(|c| c <= '\u{FF}'))
        .step_by(3)
        .collect();
    assert!(words.len() > 100);
    for first in &words {
        for second in &words {
            let text = format!("{first} {second}");
            assert_eq!(
                detect_convert_encoding(&text),
                ConvertEncoding::Unicode,
                "{text}"
            );
        }
    }
}

#[test]
fn short_legacy_phrases_with_charset_neutral_words_are_detected() {
    for (encoding, phrases) in [
        (
            ConvertEncoding::VniWindows,
            &[
                ("Kính göûi", "Kính gửi"),
                ("Xí nghieäp", "Xí nghiệp"),
                ("taøi chính", "tài chính"),
                ("chính phuû", "chính phủ"),
                ("kính môøi", "kính mời"),
                ("gia ñình mình", "gia đình mình"),
                ("tình hình môùi", "tình hình mới"),
                ("haønh chính", "hành chính"),
                ("maùy tính", "máy tính"),
                ("khí haäu", "khí hậu"),
                ("Thaønh phoá Hoà Chí Minh", "Thành phố Hồ Chí Minh"),
            ][..],
        ),
        (
            ConvertEncoding::Tcvn3,
            &[
                ("cã thÓ", "có thể"),
                ("chi phÝ", "chi phí"),
                ("t×m kiÕm", "tìm kiếm"),
                ("®Ò ra", "đề ra"),
                ("tõ ®ã", "từ đó"),
                ("do ®ã", "do đó"),
                ("sau ®ã", "sau đó"),
                ("khi ®ã", "khi đó"),
                ("lóc ®ã", "lúc đó"),
                ("®Õn giê", "đến giờ"),
                ("tõ ®Õn", "từ đến"),
                ("®ã", "đó"),
                ("®Ò", "đề"),
                ("®Õn", "đến"),
                ("®óng", "đúng"),
            ][..],
        ),
    ] {
        for &(legacy, expected) in phrases {
            assert_eq!(detect_convert_encoding(legacy), encoding, "{legacy}");
            assert_eq!(auto_to_unicode(legacy), expected);
        }
    }
}

#[test]
fn legacy_prose_is_still_detected_and_restored() {
    for text in PROSE {
        for encoding in [
            ConvertEncoding::Tcvn3,
            ConvertEncoding::VniWindows,
            ConvertEncoding::Viqr,
            ConvertEncoding::UnicodeComposite,
        ] {
            let encoded = encode(text, encoding);
            assert_eq!(detect_convert_encoding(&encoded), encoding, "{encoded}");
            assert_eq!(
                auto_to_unicode(&encoded).to_lowercase(),
                text.to_lowercase()
            );
        }
    }
}

#[test]
fn viqr_round_trips_literal_punctuation() {
    assert_eq!(
        to_viqr("Bạn đi ra. Ăn chưa?"),
        "Ba.n ddi ra\\. A(n chu+a\\?"
    );
    for text in [
        "Anh ăn chưa?",
        "Tôi đi ra.",
        "Bạn a.",
        "address book",
        "Đi ra. Ở nhà ta? address",
        "C:\\\\x a(b)",
        "C:\\data\\(1)\\",
        "a\\.",
        "sao?",
        "a^b u+v o+ e^ i^ a+",
        "ă( ắ( á' á^ ơ+ ê? â'",
        "ddd dddd dDdD dđ ddđ đd đdd đđ",
        "\\d \\dd d\\d",
        "he's 'quoted' `code`",
    ] {
        assert_eq!(from_viqr(&to_viqr(text)), text, "{}", to_viqr(text));
    }
}

#[test]
fn viqr_round_trips_every_short_string_over_the_special_alphabet() {
    let alphabet = [
        'a', 'ă', 'á', 'o', 'ơ', 'i', 'd', 'D', 'đ', '\\', '.', '?', '(', '+', '^', '\'', ' ',
    ];
    let mut layer = vec![String::new()];
    for _ in 0..4 {
        layer = layer
            .iter()
            .flat_map(|prefix| alphabet.iter().map(move |ch| format!("{prefix}{ch}")))
            .collect();
        for text in &layer {
            assert_eq!(&from_viqr(&to_viqr(text)), text, "{}", to_viqr(text));
        }
    }
}

#[test]
fn viqr_input_keeps_ordinary_backslashes() {
    assert_eq!(from_viqr("C:\\data"), "C:\\data");
    assert_eq!(from_viqr("Vie^.t\\."), "Việt.");
}
