use crate::config::{Charset, Config, InputMethod, MacroEntry};
use crate::converter::encode_char_for_charset;
use crate::dict;
use crate::engine_quick::{MacroExpansion, expand_macro_variables_with_context};
use crate::syllable::{is_checked_coda, is_valid_complete_syllable, parse_syllable};
use crate::tables::{BaseVowel, Tone, VowelFamily, decode_vowel, strip_vowel_diacritic};

#[derive(Debug, Clone, Copy)]
pub(crate) struct RevertState {
    pub(crate) keep_spelling: bool,
    pub(crate) circumflex: Option<VowelFamily>,
    pub(crate) tone_removed: bool,
}

pub(crate) fn find_macro<'a>(
    config: &'a Config,
    display_str: &'a str,
    raw_str: &'a str,
) -> Option<(&'a MacroEntry, &'a str)> {
    let find = |typed: &'a str| {
        MacroEntry::find_typed(&config.macros, typed, |m| m.enabled)
            .map(|i| (&config.macros[i], typed))
    };
    find(display_str).or_else(|| find(raw_str))
}

pub(crate) fn match_macro(
    config: &Config,
    display_str: &str,
    raw_str: &str,
    clock_offset_secs: i64,
    clipboard: Option<&str>,
) -> Option<MacroExpansion> {
    let (entry, word) = find_macro(config, display_str, raw_str)?;
    let expanded =
        expand_macro_variables_with_context(&entry.expansion, clock_offset_secs, clipboard);
    if word == entry.shortcut {
        return Some(expanded);
    }
    let mut chars = word.chars();
    let letters = word.chars().filter(|c| c.is_alphabetic()).count();
    let all_upper = word.chars().all(|c| !c.is_alphabetic() || c.is_uppercase());
    if all_upper && letters >= 2 {
        if let Some(pos) = expanded.cursor_char_idx {
            let before: String = expanded.text.chars().take(pos).collect();
            let after: String = expanded.text.chars().skip(pos).collect();
            let upper_before = before.to_uppercase();
            let upper_after = after.to_uppercase();
            let new_pos = upper_before.chars().count();
            return Some(MacroExpansion {
                text: format!("{upper_before}{upper_after}"),
                cursor_char_idx: Some(new_pos),
            });
        }
        return Some(MacroExpansion {
            text: expanded.text.to_uppercase(),
            cursor_char_idx: None,
        });
    }
    if chars.next().is_some_and(|c| c.is_uppercase()) {
        let mut exp_chars = expanded.text.chars();
        if let Some(first) = exp_chars.next() {
            let first_upper: String = first.to_uppercase().collect();
            let delta = first_upper.chars().count().saturating_sub(1);
            let mut out = first_upper;
            out.extend(exp_chars);
            let adjusted_pos = expanded
                .cursor_char_idx
                .map(|p| if p == 0 { 0 } else { p + delta });
            return Some(MacroExpansion {
                text: out,
                cursor_char_idx: adjusted_pos,
            });
        }
    }
    Some(expanded)
}

pub(crate) fn should_auto_restore(
    config: &Config,
    display: &[char],
    display_str: &str,
    raw_str: &str,
    revert: RevertState,
    delimiter: char,
) -> bool {
    if display_str == raw_str {
        return false;
    }
    if delimiter == '\'' && is_english_contraction_stem(raw_str) {
        return true;
    }
    if dict::is_user_word(display_str, &config.user_dict_words) {
        return false;
    }
    if dict::is_user_word(raw_str, &config.user_dict_words) {
        return true;
    }
    if revert.keep_spelling && !dict::is_english_word(raw_str) {
        return false;
    }
    if is_composed_word_with_digit_suffix(config, display, raw_str) {
        return false;
    }
    if let Some(fam) = revert.circumflex
        && !dict::is_english_word(raw_str)
        && has_reverted_circumflex_pair(display, fam)
    {
        return false;
    }
    if display.len() == 1 && has_vietnamese_diacritics(display) {
        return false;
    }
    if display.iter().any(|&c| matches!(c, 'đ' | 'Đ'))
        && crate::transform::is_consonant_abbreviation(display)
    {
        return false;
    }
    if dict::is_vietnamese_word_with_custom(
        display_str,
        config.allow_fjwz,
        &config.user_dict_words,
    ) {
        return is_non_canonical_english_collision(config, display, raw_str);
    }
    let Some(parsed) = parse_syllable(display, config.allow_fjwz) else {
        return true;
    };
    if matches!(parsed.onset.as_str(), "f" | "j" | "w" | "z") {
        return true;
    }
    if !is_valid_complete_syllable(&parsed, config.allow_fjwz)
        && !(revert.tone_removed && is_toneless_checked_syllable(&parsed, config.allow_fjwz))
    {
        return true;
    }
    dict::is_english_word(raw_str) && !dict::is_keep_word(raw_str)
}

pub(crate) fn is_composed_vietnamese_word(config: &Config, display: &[char], raw_str: &str) -> bool {
    let display_str: String = display.iter().collect();
    display_str != raw_str
        && has_vietnamese_diacritics(display)
        && !dict::is_english_word(raw_str)
        && (dict::is_vietnamese_word_with_custom(
            &display_str,
            config.allow_fjwz,
            &config.user_dict_words,
        ) || crate::transform::is_consonant_abbreviation(display))
}

fn is_composed_word_with_digit_suffix(config: &Config, display: &[char], raw_str: &str) -> bool {
    let digits = display.iter().rev().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 || digits == display.len() {
        return false;
    }
    let (stem, suffix) = display.split_at(display.len() - digits);
    if suffix
        .iter()
        .any(|&digit| crate::transform::classify_key(digit, config) != crate::transform::KeyRole::Normal)
    {
        return false;
    }
    let suffix: String = suffix.iter().collect();
    raw_str
        .strip_suffix(suffix.as_str())
        .is_some_and(|raw_stem| {
            raw_stem.chars().any(|c| c.is_ascii_alphabetic())
                && is_composed_vietnamese_word(config, stem, raw_stem)
        })
}

fn is_toneless_checked_syllable(parsed: &crate::syllable::ParsedSyllable, allow_fjwz: bool) -> bool {
    if parsed.active_tone != Tone::None || !is_checked_coda(&parsed.coda) {
        return false;
    }
    let mut toned = parsed.clone();
    toned.active_tone = Tone::Acute;
    is_valid_complete_syllable(&toned, allow_fjwz)
}

fn is_english_contraction_stem(raw_str: &str) -> bool {
    let lower = raw_str.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "didn"
            | "doesn"
            | "don"
            | "hadn"
            | "hasn"
            | "haven"
            | "isn"
            | "aren"
            | "wasn"
            | "weren"
            | "wouldn"
            | "couldn"
            | "shouldn"
            | "mustn"
            | "needn"
            | "ain"
    )
}

fn has_reverted_circumflex_pair(display: &[char], fam: VowelFamily) -> bool {
    let target = match fam {
        VowelFamily::A => 'a',
        VowelFamily::E => 'e',
        VowelFamily::O => 'o',
        _ => return false,
    };
    display
        .windows(2)
        .any(|w| w[0].to_ascii_lowercase() == target && w[1].to_ascii_lowercase() == target)
}

fn is_non_canonical_english_collision(
    config: &Config,
    display: &[char],
    raw_str: &str,
) -> bool {
    if !matches!(
        config.input_method,
        InputMethod::Telex | InputMethod::SimpleTelex
    ) || !raw_str.is_ascii()
        || !dict::is_english_word(raw_str)
        || dict::is_keep_word(raw_str)
    {
        return false;
    }
    let lower = raw_str.to_ascii_lowercase();
    let starts_u_horn = display
        .first()
        .is_some_and(|&c| decode_vowel(c).is_some_and(|(b, _, _)| b == BaseVowel::UHorn));
    if lower.len() >= 2 && lower.starts_with('w') && starts_u_horn {
        return true;
    }
    let bytes = lower.as_bytes();
    let Some(first_vowel) = bytes
        .iter()
        .position(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'y'))
    else {
        return false;
    };
    let is_tone_key = |b: u8| matches!(b, b's' | b'f' | b'r' | b'x' | b'j');
    let tone_count = bytes[first_vowel + 1..]
        .iter()
        .filter(|&&b| is_tone_key(b))
        .count();
    if tone_count >= 2 {
        return true;
    }
    let has_d_stroke = display.iter().any(|&c| matches!(c, 'đ' | 'Đ'));
    if has_d_stroke && !lower.contains("dd") {
        return true;
    }
    let has_circumflex = |target: BaseVowel| {
        display
            .iter()
            .any(|&c| decode_vowel(c).is_some_and(|(base, _, _)| base == target))
    };
    (has_circumflex(BaseVowel::ACircumflex) && !lower.contains("aa"))
        || (has_circumflex(BaseVowel::ECircumflex) && !lower.contains("ee"))
        || (has_circumflex(BaseVowel::OCircumflex) && !lower.contains("oo"))
}

pub(crate) fn has_vietnamese_diacritics(display: &[char]) -> bool {
    display.iter().any(|&c| {
        matches!(c, 'đ' | 'Đ')
            || decode_vowel(c).is_some_and(|(b, t, _)| t != Tone::None || strip_vowel_diacritic(b) != b)
    })
}

pub(crate) fn encode_string(charset: Charset, text: &str) -> String {
    text.chars()
        .map(|c| encode_char_for_charset(c, charset))
        .collect()
}

pub(crate) fn encoded_len(charset: Charset, slice: &[char]) -> usize {
    slice
        .iter()
        .map(|&c| encode_char_for_charset(c, charset).chars().count())
        .sum()
}
