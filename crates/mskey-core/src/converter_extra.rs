use std::cmp::Ordering;

use crate::config::Charset;
use crate::converter::{
    TCVN3_LOWER, VNI_TABLE, apply_case_transform, convert_text, from_tcvn3, from_vni,
    normalize_nfd_to_nfc,
};
use crate::dict;
use crate::tables::{BaseVowel, Tone, base_family, decode_vowel, encode_vowel, strip_vowel_diacritic, VowelFamily};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertEncoding {
    Unicode,
    Tcvn3,
    VniWindows,
    UnicodeComposite,
    Viqr,
}

impl From<Charset> for ConvertEncoding {
    fn from(value: Charset) -> Self {
        match value {
            Charset::Unicode => Self::Unicode,
            Charset::Tcvn3 => Self::Tcvn3,
            Charset::VniWindows => Self::VniWindows,
            Charset::UnicodeComposite => Self::UnicodeComposite,
        }
    }
}

impl ConvertEncoding {
    pub fn to_charset(self) -> Option<Charset> {
        match self {
            Self::Unicode => Some(Charset::Unicode),
            Self::Tcvn3 => Some(Charset::Tcvn3),
            Self::VniWindows => Some(Charset::VniWindows),
            Self::UnicodeComposite => Some(Charset::UnicodeComposite),
            Self::Viqr => None,
        }
    }
}

pub fn strip_vietnamese_diacritics(input: &str) -> String {
    let nfc = normalize_nfd_to_nfc(input);
    let mut out = String::with_capacity(nfc.len());
    for ch in nfc.chars() {
        match ch {
            'đ' => out.push('d'),
            'Đ' => out.push('D'),
            '\u{0300}'..='\u{036F}' => {}
            _ => {
                if let Some((base, _, upper)) = decode_vowel(ch) {
                    out.push(encode_vowel(strip_vowel_diacritic(base), Tone::None, upper));
                } else {
                    out.push(ch);
                }
            }
        }
    }
    out
}

pub fn detect_charset(input: &str) -> Charset {
    match detect_convert_encoding(input) {
        ConvertEncoding::Tcvn3 => Charset::Tcvn3,
        ConvertEncoding::VniWindows => Charset::VniWindows,
        ConvertEncoding::UnicodeComposite => Charset::UnicodeComposite,
        ConvertEncoding::Unicode | ConvertEncoding::Viqr => Charset::Unicode,
    }
}

pub fn detect_convert_encoding(input: &str) -> ConvertEncoding {
    let mut has_non_ascii_latin1 = false;
    let mut has_non_ascii_letter = false;
    let mut has_wide_letter = false;
    for ch in input.chars() {
        if is_combining_vi_mark(ch) {
            return ConvertEncoding::UnicodeComposite;
        }
        if ch.is_ascii() {
            continue;
        }
        let is_letter = ch.is_alphabetic();
        has_non_ascii_letter |= is_letter;
        if (ch as u32) > 0x00FF {
            has_wide_letter |= is_letter;
        } else {
            has_non_ascii_latin1 = true;
        }
    }
    if has_wide_letter {
        return ConvertEncoding::Unicode;
    }
    if has_non_ascii_latin1 {
        let detected = detect_latin1_encoding(input);
        if detected != ConvertEncoding::Unicode || has_non_ascii_letter {
            return detected;
        }
    }
    if looks_like_viqr(input) {
        ConvertEncoding::Viqr
    } else {
        ConvertEncoding::Unicode
    }
}

pub fn convert_with_encoding(
    input: &str,
    from: ConvertEncoding,
    to: ConvertEncoding,
    case_mode: crate::converter::CaseTransform,
) -> String {
    let unicode = match from {
        ConvertEncoding::Viqr => from_viqr(input),
        ConvertEncoding::Unicode => input.to_string(),
        ConvertEncoding::UnicodeComposite => normalize_nfd_to_nfc(input),
        ConvertEncoding::Tcvn3 => from_tcvn3(input),
        ConvertEncoding::VniWindows => from_vni(input),
    };
    let cased = apply_case_transform(&unicode, case_mode);
    match to.to_charset() {
        Some(cs) => convert_text(&cased, Charset::Unicode, cs, crate::converter::CaseTransform::None),
        None => to_viqr(&cased),
    }
}

pub fn to_viqr(unicode: &str) -> String {
    let mut out = String::with_capacity(unicode.len());
    let mut open_vowel: Option<(BaseVowel, Tone)> = None;
    let mut after_plain_d = false;
    let mut chars = unicode.chars().peekable();
    while let Some(ch) = chars.next() {
        let previous_vowel = open_vowel.take();
        let follows_plain_d = std::mem::take(&mut after_plain_d);
        match ch {
            'đ' => out.push_str("dd"),
            'Đ' => out.push_str("DD"),
            '\\' => out.push_str("\\\\"),
            'd' | 'D' => {
                if follows_plain_d || matches!(chars.peek(), Some('đ' | 'Đ')) {
                    out.push('\\');
                } else {
                    after_plain_d = true;
                }
                out.push(ch);
            }
            _ => {
                if let Some((base, tone, upper)) = decode_vowel(ch) {
                    out.push(encode_vowel(strip_vowel_diacritic(base), Tone::None, upper));
                    if let Some(m) = viqr_modifier_char(base) {
                        out.push(m);
                    }
                    if let Some(t) = viqr_tone_char(tone) {
                        out.push(t);
                    }
                    open_vowel = Some((base, tone));
                } else {
                    if previous_vowel.is_some_and(|(base, tone)| viqr_would_absorb(base, tone, ch)) {
                        out.push('\\');
                    }
                    out.push(ch);
                }
            }
        }
    }
    out
}

fn viqr_would_absorb(base: BaseVowel, tone: Tone, ch: char) -> bool {
    tone == Tone::None
        && (parse_viqr_tone(ch).is_some()
            || (strip_vowel_diacritic(base) == base && apply_viqr_modifier(base, ch).is_some()))
}

struct ViqrUnit {
    ch: char,
    len: usize,
    modified: bool,
    tone: Tone,
    escaped: bool,
}

impl ViqrUnit {
    fn literal(ch: char) -> Self {
        Self {
            ch,
            len: 1,
            modified: false,
            tone: Tone::None,
            escaped: false,
        }
    }
}

fn is_viqr_escape(chars: &[char], backslash: usize) -> bool {
    let is_d = |idx: usize| matches!(chars.get(idx), Some('d' | 'D'));
    match chars.get(backslash + 1) {
        Some('^' | '(' | '+' | '\'' | '`' | '?' | '~' | '.' | '\\') => true,
        Some('d' | 'D') => {
            backslash.checked_sub(1).is_some_and(is_d) || (is_d(backslash + 2) && is_d(backslash + 3))
        }
        _ => false,
    }
}

fn decode_viqr_unit(chars: &[char], start: usize) -> ViqrUnit {
    let ch = chars[start];
    if ch == '\\' && is_viqr_escape(chars, start) {
        return ViqrUnit {
            len: 2,
            escaped: true,
            ..ViqrUnit::literal(chars[start + 1])
        };
    }
    if matches!(ch, 'd' | 'D') && matches!(chars.get(start + 1), Some('d' | 'D')) {
        return ViqrUnit {
            len: 2,
            modified: true,
            ..ViqrUnit::literal(if ch == 'D' { 'Đ' } else { 'đ' })
        };
    }
    let Some((plain, Tone::None, upper)) = decode_vowel(ch) else {
        return ViqrUnit::literal(ch);
    };
    if strip_vowel_diacritic(plain) != plain {
        return ViqrUnit::literal(ch);
    }
    let mut len = 1;
    let modifier = chars
        .get(start + len)
        .and_then(|&next| apply_viqr_modifier(plain, next));
    len += usize::from(modifier.is_some());
    let tone = chars.get(start + len).and_then(|&next| parse_viqr_tone(next));
    len += usize::from(tone.is_some());
    let tone = tone.unwrap_or(Tone::None);
    ViqrUnit {
        ch: encode_vowel(modifier.unwrap_or(plain), tone, upper),
        len,
        modified: modifier.is_some(),
        tone,
        escaped: false,
    }
}

pub fn from_viqr(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        let unit = decode_viqr_unit(&chars, i);
        out.push(unit.ch);
        i += unit.len;
    }
    out
}

fn is_combining_vi_mark(ch: char) -> bool {
    matches!(
        ch,
        '\u{0300}' | '\u{0301}' | '\u{0302}' | '\u{0303}' | '\u{0306}' | '\u{0309}' | '\u{031B}' | '\u{0323}'
    )
}

#[derive(Default)]
struct WordEvidence {
    confirmed: usize,
    failed: usize,
}

impl WordEvidence {
    fn outweighs(&self, unicode_words: usize) -> bool {
        self.confirmed > unicode_words && self.confirmed > self.failed
    }
}

fn is_plausible_vietnamese(word: &str) -> bool {
    if dict::is_vietnamese_word(word, true) {
        return true;
    }
    let chars: Vec<char> = word.chars().collect();
    crate::syllable::parse_syllable(&chars, false)
        .is_some_and(|parsed| crate::syllable::is_valid_complete_syllable(&parsed, false))
}

fn has_inner_uppercase(word: &str) -> bool {
    word.chars()
        .zip(word.chars().skip(1))
        .any(|(a, b)| a.is_lowercase() && b.is_uppercase())
}

fn is_letter_product(word: &str) -> bool {
    let mut chars = word.chars();
    matches!(
        (chars.next(), chars.next(), chars.next(), chars.next()),
        (Some(a), Some('×'), Some(b), None) if a.is_ascii_alphabetic() && b.is_ascii_alphabetic()
    )
}

fn count_unicode_words(
    input: &str,
    is_word_char: impl Fn(char) -> bool,
    decode: impl Fn(&str) -> String,
) -> usize {
    input
        .split(|c: char| !is_word_char(c))
        .filter(|word| !word.is_ascii() && word.chars().any(is_vietnamese_letter))
        .filter(|word| !has_inner_uppercase(word) && decode(word) != *word)
        .filter(|word| is_plausible_vietnamese(word))
        .count()
}

fn is_vietnamese_letter(ch: char) -> bool {
    !ch.is_ascii() && decode_vowel(ch).is_some()
}

fn collect_legacy_evidence(
    input: &str,
    is_word_char: impl Fn(char) -> bool,
    decode: impl Fn(&str) -> String,
) -> WordEvidence {
    let mut evidence = WordEvidence::default();
    for word in input.split(|c: char| !is_word_char(c)) {
        if word.is_ascii() || is_letter_product(word) {
            continue;
        }
        let decoded = decode(word);
        if decoded == word || decoded.chars().nth(1).is_none() {
            continue;
        }
        if dict::is_vietnamese_word(&decoded, true) {
            evidence.confirmed += 1;
        } else if !is_plausible_vietnamese(&decoded) {
            evidence.failed += 1;
        }
    }
    evidence
}

fn detect_latin1_encoding(input: &str) -> ConvertEncoding {
    let is_tcvn3_word_char = |c: char| c.is_alphanumeric() || is_tcvn3_code(c);
    let tcvn3 = collect_legacy_evidence(input, is_tcvn3_word_char, from_tcvn3);
    let vni = collect_legacy_evidence(input, char::is_alphanumeric, from_vni);
    match (
        tcvn3.outweighs(count_unicode_words(input, is_tcvn3_word_char, from_tcvn3)),
        vni.outweighs(count_unicode_words(input, char::is_alphanumeric, from_vni)),
    ) {
        (false, false) => ConvertEncoding::Unicode,
        (true, false) => ConvertEncoding::Tcvn3,
        (false, true) => ConvertEncoding::VniWindows,
        (true, true) => {
            let (tcvn3_marks, vni_marks) = count_legacy_marks(input);
            let by_words = (tcvn3.confirmed + vni.failed).cmp(&(vni.confirmed + tcvn3.failed));
            match by_words.then(tcvn3_marks.cmp(&vni_marks)) {
                Ordering::Greater => ConvertEncoding::Tcvn3,
                Ordering::Less => ConvertEncoding::VniWindows,
                Ordering::Equal => ConvertEncoding::Unicode,
            }
        }
    }
}

fn count_legacy_marks(input: &str) -> (usize, usize) {
    let chars: Vec<char> = input.chars().collect();
    let mut tcvn3 = 0;
    let mut vni = 0;
    let mut i = 0;
    while i < chars.len() {
        if i + 1 < chars.len() && is_vni_two_char(chars[i], chars[i + 1]) {
            vni += 1;
            i += 2;
            continue;
        }
        if is_tcvn3_exclusive(chars[i]) {
            tcvn3 += 1;
        }
        i += 1;
    }
    (tcvn3, vni)
}

fn is_tcvn3_code(ch: char) -> bool {
    TCVN3_LOWER
        .iter()
        .any(|&(uni, tcvn)| tcvn == ch && !uni.is_ascii())
}

fn is_vni_two_char(a: char, b: char) -> bool {
    VNI_TABLE.iter().any(|&(uni, vni)| {
        let mut it = vni.chars();
        it.next() == Some(a) && it.next() == Some(b) && it.next().is_none() && !uni.is_ascii()
    })
}

fn is_tcvn3_exclusive(ch: char) -> bool {
    if matches!(
        ch,
        'à' | 'á'
            | 'â'
            | 'ã'
            | 'è'
            | 'é'
            | 'ê'
            | 'ì'
            | 'í'
            | 'ò'
            | 'ó'
            | 'ô'
            | 'õ'
            | 'ù'
            | 'ú'
            | 'ý'
    ) {
        return false;
    }
    if !is_tcvn3_code(ch) {
        return false;
    }
    !VNI_TABLE
        .iter()
        .any(|&(uni, vni)| !uni.is_ascii() && vni.chars().count() == 1 && vni.starts_with(ch))
}

#[derive(Default)]
struct ViqrEvidence {
    cued: usize,
    supporting: usize,
    failed: usize,
}

fn looks_like_viqr(input: &str) -> bool {
    let mut evidence = ViqrEvidence::default();
    for token in input.split_whitespace() {
        if token.contains("://") || token.contains(['=', '&', '@', '_']) {
            continue;
        }
        collect_viqr_evidence(token, &mut evidence);
    }
    evidence.cued > 0 && evidence.cued + evidence.supporting > evidence.failed
}

fn collect_viqr_evidence(token: &str, evidence: &mut ViqrEvidence) {
    let chars: Vec<char> = token.chars().collect();
    let count = |wanted: char| chars.iter().filter(|&&c| c == wanted).count();
    let has_balanced_parens = count('(') == count(')');
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        let mut units = Vec::new();
        while i < chars.len() {
            let unit = decode_viqr_unit(&chars, i);
            if unit.escaped || !unit.ch.is_alphabetic() {
                break;
            }
            i += unit.len;
            units.push(unit);
        }
        if units.is_empty() {
            i += decode_viqr_unit(&chars, i).len;
            continue;
        }
        let touches_digit = (start > 0 && chars[start - 1].is_ascii_digit())
            || chars.get(i).is_some_and(char::is_ascii_digit);
        let is_call = has_balanced_parens && chars[start..i].contains(&'(');
        if !touches_digit && !is_call {
            weigh_viqr_word(&chars[start..i], &units, evidence);
        }
    }
}

fn weigh_viqr_word(raw: &[char], units: &[ViqrUnit], evidence: &mut ViqrEvidence) {
    let Some((last, body)) = units.split_last() else {
        return;
    };
    let changed_inside = body.iter().any(|u| u.modified || u.tone != Tone::None);
    if body.is_empty() || !(changed_inside || last.modified) {
        return;
    }
    let mut word: String = units.iter().map(|u| u.ch).collect();
    let mut plausible = is_plausible_vietnamese(&word);
    if !plausible
        && last.tone != Tone::None
        && let Some((base, _, upper)) = decode_vowel(last.ch)
    {
        word.pop();
        word.push(encode_vowel(base, Tone::None, upper));
        plausible = is_plausible_vietnamese(&word);
    }
    let is_formula = matches!(raw, [_, '^' | '+', _]);
    let has_cue = units.iter().any(|u| u.modified)
        || body
            .iter()
            .any(|u| matches!(u.tone, Tone::Grave | Tone::Tilde | Tone::HookAbove));
    match (plausible, has_cue && !is_formula) {
        (true, true) => evidence.cued += 1,
        (true, false) => evidence.supporting += 1,
        (false, _) => evidence.failed += 1,
    }
}

fn viqr_modifier_char(base: BaseVowel) -> Option<char> {
    match base {
        BaseVowel::ABreve => Some('('),
        BaseVowel::ACircumflex | BaseVowel::ECircumflex | BaseVowel::OCircumflex => Some('^'),
        BaseVowel::OHorn | BaseVowel::UHorn => Some('+'),
        _ => None,
    }
}

fn viqr_tone_char(tone: Tone) -> Option<char> {
    match tone {
        Tone::None => None,
        Tone::Acute => Some('\''),
        Tone::Grave => Some('`'),
        Tone::HookAbove => Some('?'),
        Tone::Tilde => Some('~'),
        Tone::DotBelow => Some('.'),
    }
}

fn apply_viqr_modifier(base: BaseVowel, ch: char) -> Option<BaseVowel> {
    let fam = base_family(base);
    match ch {
        '^' => match fam {
            VowelFamily::A => Some(BaseVowel::ACircumflex),
            VowelFamily::E => Some(BaseVowel::ECircumflex),
            VowelFamily::O => Some(BaseVowel::OCircumflex),
            _ => None,
        },
        '(' if fam == VowelFamily::A => Some(BaseVowel::ABreve),
        '+' => match fam {
            VowelFamily::O => Some(BaseVowel::OHorn),
            VowelFamily::U => Some(BaseVowel::UHorn),
            _ => None,
        },
        _ => None,
    }
}

fn parse_viqr_tone(ch: char) -> Option<Tone> {
    match ch {
        '\'' => Some(Tone::Acute),
        '`' => Some(Tone::Grave),
        '?' => Some(Tone::HookAbove),
        '~' => Some(Tone::Tilde),
        '.' => Some(Tone::DotBelow),
        _ => None,
    }
}

pub fn normalize_tone_style(input: &str, modern_tone: bool) -> String {
    let normalized = normalize_nfd_to_nfc(input);
    let config = crate::config::Config {
        modern_tone,
        allow_fjwz: false,
        ..Default::default()
    };

    let mut out = String::with_capacity(normalized.len());
    let mut word = Vec::<char>::new();
    let flush_word = |buf: &mut Vec<char>, dst: &mut String| {
        if buf.is_empty() {
            return;
        }
        if let Some(parsed) = crate::syllable::parse_syllable(buf, false)
            && parsed.active_tone != Tone::None
            && crate::syllable::is_valid_complete_syllable(&parsed, false)
        {
            crate::transform::reanchor_tone(buf, &config);
        }
        for ch in buf.drain(..) {
            dst.push(ch);
        }
    };

    for ch in normalized.chars() {
        if ch.is_alphabetic() {
            word.push(ch);
        } else {
            flush_word(&mut word, &mut out);
            out.push(ch);
        }
    }
    flush_word(&mut word, &mut out);
    out
}
