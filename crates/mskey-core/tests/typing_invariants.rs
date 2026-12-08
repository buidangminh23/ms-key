use mskey_core::{Config, Engine, EngineAction};

const VI_DIC: &str = include_str!("../data/vi.dic");

fn user_config() -> Config {
    Config {
        mechanism: mskey_core::Mechanism::CompatibleHook,
        smart_code_bypass: true,
        ..Config::default()
    }
}

fn step(engine: &mut Engine, screen: &mut String, ch: char) -> Result<(), String> {
    let action = match ch {
        '\x08' => engine.process_backspace(),
        _ => engine.process_key(ch),
    };
    match action {
        EngineAction::PassThrough if ch == '\x08' => {
            screen.pop();
        }
        EngineAction::PassThrough => screen.push(ch),
        EngineAction::Replace { backspaces, text } => {
            for _ in 0..backspaces {
                if screen.pop().is_none() {
                    return Err(format!("backspace past start on {ch:?}"));
                }
            }
            screen.push_str(&text);
        }
    }
    let word = engine.current_word();
    if !word.is_empty() && !screen.ends_with(&word) {
        return Err(format!("desync on {ch:?}: screen {screen:?} engine {word:?}"));
    }
    Ok(())
}

fn prefix_step(engine: &mut Engine, screen: &mut String, ch: char) -> Result<(), String> {
    let old_word = engine.current_word();
    let before = screen.clone();
    let prefix_len = if !old_word.is_empty() && before.ends_with(&old_word) {
        Some(before.len() - old_word.len())
    } else {
        None
    };
    step(engine, screen, ch)?;
    if ch != '\x08'
        && let Some(p) = prefix_len
        && !screen.starts_with(&before[..p])
    {
        return Err(format!(
            "ate text before the word on {ch:?}: before {before:?} after {screen:?} word {old_word:?}"
        ));
    }
    Ok(())
}

const VOWEL_ROWS: &[(&str, char, &str)] = &[
    ("aàáảãạ", 'a', ""),
    ("ăằắẳẵặ", 'a', "w"),
    ("âầấẩẫậ", 'a', "a"),
    ("eèéẻẽẹ", 'e', ""),
    ("êềếểễệ", 'e', "e"),
    ("iìíỉĩị", 'i', ""),
    ("oòóỏõọ", 'o', ""),
    ("ôồốổỗộ", 'o', "o"),
    ("ơờớởỡợ", 'o', "w"),
    ("uùúủũụ", 'u', ""),
    ("ưừứửữự", 'u', "w"),
    ("yỳýỷỹỵ", 'y', ""),
];

fn split_char(c: char) -> Option<(char, &'static str, Option<char>)> {
    let tone_keys = [None, Some('f'), Some('s'), Some('r'), Some('x'), Some('j')];
    for (set, base, m) in VOWEL_ROWS {
        if let Some(i) = set.chars().position(|x| x == c) {
            return Some((*base, m, tone_keys[i]));
        }
    }
    None
}

fn keys_for(chars: &[char]) -> Option<String> {
    let mut out = String::new();
    let mut tone = None;
    for &c in chars {
        if c == 'đ' {
            out.push_str("dd");
        } else if let Some((base, m, t)) = split_char(c) {
            out.push(base);
            out.push_str(m);
            if t.is_some() {
                tone = t;
            }
        } else if c.is_ascii_lowercase() {
            out.push(c);
        } else {
            return None;
        }
    }
    if let Some(t) = tone {
        out.push(t);
    }
    Some(out)
}

fn telex_words() -> Vec<String> {
    VI_DIC
        .lines()
        .skip(1)
        .map(str::trim)
        .filter(|w| !w.is_empty() && w.chars().all(|c| c.is_lowercase()))
        .filter(|w| !mskey_core::strip_vietnamese_diacritics(w).contains("oo"))
        .filter_map(|w| keys_for(&w.chars().collect::<Vec<_>>()))
        .collect()
}

fn assert_no_failures(checked: usize, failures: &[String]) {
    assert!(checked > 10_000, "only {checked} cases were generated");
    assert!(
        failures.is_empty(),
        "{} of {checked} cases failed, first ones:\n{}",
        failures.len(),
        failures[..failures.len().min(10)].join("\n")
    );
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[test]
fn adjacent_key_swaps_keep_the_screen_in_step_with_the_engine() {
    let mut failures = Vec::new();
    let mut checked = 0usize;
    for full in telex_words() {
        let k: Vec<char> = full.chars().collect();
        for i in 0..k.len().saturating_sub(1) {
            if k[i] == k[i + 1] {
                continue;
            }
            let mut v = k.clone();
            v.swap(i, i + 1);
            let keys: String = v.iter().collect::<String>() + " ";
            checked += 1;
            let mut engine = Engine::new(user_config());
            let mut screen = String::new();
            let typed = format!("ma {keys}");
            if let Some(err) = typed
                .chars()
                .find_map(|ch| step(&mut engine, &mut screen, ch).err())
            {
                failures.push(format!("{keys:?}: {err}"));
            } else if screen.chars().count() > typed.len() {
                failures.push(format!("{keys:?} grew to {screen:?}"));
            }
        }
    }
    assert_no_failures(checked, &failures);
}

#[test]
fn random_sentences_with_typos_never_desync_or_eat_earlier_text() {
    let telex = telex_words();
    let mut rng = Rng(0x9E3779B97F4A7C15);
    let delims = [
        ' ', ' ', ' ', ' ', ',', '.', '\n', '\t', '!', '?', ';', ':', '"', '(', ')', '-', '/', '1',
        '2',
    ];
    let noise: Vec<char> = "aeiouywdsfrxjnghtcmlkbpvqz".chars().collect();
    let mut failures = Vec::new();
    let rounds = 40_000usize;
    for round in 0..rounds {
        let mut engine = Engine::new(user_config());
        let mut screen = String::new();
        let mut typed = String::new();
        let n_words = 2 + rng.below(5);
        'sentence: for _ in 0..n_words {
            let mut k: Vec<char> = telex[rng.below(telex.len())].chars().collect();
            match rng.below(10) {
                0 if k.len() > 1 => {
                    let i = rng.below(k.len() - 1);
                    k.swap(i, i + 1);
                }
                1 => {
                    let i = rng.below(k.len());
                    k.insert(i, k[i]);
                }
                2 => {
                    let i = rng.below(k.len() + 1);
                    k.insert(i, noise[rng.below(noise.len())]);
                }
                3 if k.len() > 1 => {
                    let i = rng.below(k.len());
                    k.remove(i);
                }
                4 => {
                    let i = 1 + rng.below(k.len());
                    let b = 1 + rng.below(3);
                    for _ in 0..b {
                        k.insert(i, '\x08');
                    }
                }
                5 => {
                    k[0] = k[0].to_ascii_uppercase();
                }
                6 => {
                    k.iter_mut().for_each(|c| *c = c.to_ascii_uppercase());
                }
                _ => {}
            }
            k.push(delims[rng.below(delims.len())]);
            if rng.below(8) == 0 {
                let b = 1 + rng.below(4);
                k.extend(std::iter::repeat_n('\x08', b));
            }
            for ch in k {
                typed.push(ch);
                if let Err(e) = prefix_step(&mut engine, &mut screen, ch) {
                    failures.push(format!("round {round} keys {typed:?}: {e}"));
                    break 'sentence;
                }
            }
        }
    }
    assert_no_failures(rounds, &failures);
}
