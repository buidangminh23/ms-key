use crate::config::InputMethod;
use crate::engine::{BracketUndo, Engine, EngineAction, EscapedKey};
use crate::engine_helpers::encode_string;
use crate::engine_quick::promote_u_ohorn_for_suffix;
use crate::syllable::{is_valid_typing_prefix, parse_syllable};
use crate::tables::{
    BaseVowel, Tone, VowelFamily, base_family, decode_vowel, is_vietnamese_vowel,
};
use crate::transform::{
    KeyRole, TransformOutcome, classify_key, is_consonant_abbreviation, reanchor_tone,
    try_apply_breve, try_apply_circumflex, try_apply_d_stroke, try_apply_horn_family,
    try_apply_tone,
};

impl Engine {
    pub(crate) fn try_bracket_shortcut(
        &mut self,
        ch: char,
        old_display: &[char],
        prev_delim: Option<char>,
    ) -> Option<EngineAction> {
        let supports = matches!(
            self.config.input_method,
            InputMethod::Telex | InputMethod::Custom
        );
        if !supports || !self.config.quick_brackets {
            return None;
        }
        let target = self.bracket_target_char(ch)?;
        let ends_word = Engine::is_word_delimiter(ch);
        if ends_word && self.display.is_empty() && prev_delim == Some(ch) {
            return Some(self.process_delimiter(ch));
        }
        if let Some(undo) = self.bracket_undo.take_if(|undo| undo.key == ch) {
            return Some(if ends_word {
                self.end_word_with_literal_bracket(ch, old_display, undo)
            } else {
                self.keep_literal_quick_key(ch, old_display, undo)
            });
        }
        if !ends_word && self.has_escape(EscapedKey::QuickKey(ch)) {
            self.raw.push(ch);
            self.char_raw_starts.push(self.raw.len() - 1);
            self.display.push(ch);
            return Some(self.diff_action(old_display));
        }
        let target = if self.take_sentence_capital() {
            target.to_uppercase().next().unwrap_or(target)
        } else {
            target
        };
        self.bracket_undo = Some(BracketUndo {
            key: ch,
            display: self.display.clone(),
            char_raw_starts: self.char_raw_starts.clone(),
            raw_len: self.raw.len(),
            had_transform: self.had_transform,
        });
        self.raw.push(ch);
        self.char_raw_starts.push(self.raw.len() - 1);
        self.display.push(target);
        self.had_transform = true;
        self.last_w_standalone = false;
        self.auto_o_horn = false;
        reanchor_tone(&mut self.display, &self.config);
        Some(self.diff_action(old_display))
    }

    fn keep_literal_quick_key(
        &mut self,
        ch: char,
        old_display: &[char],
        undo: BracketUndo,
    ) -> EngineAction {
        self.display = undo.display;
        self.char_raw_starts = undo.char_raw_starts;
        self.display.push(ch);
        self.char_raw_starts.push(undo.raw_len);
        self.raw.push(ch);
        self.record_escape(EscapedKey::QuickKey(ch));
        if self.display.len() == 1 {
            self.sync_raw_to_display();
        }
        self.diff_action(old_display)
    }

    fn end_word_with_literal_bracket(
        &mut self,
        ch: char,
        old_display: &[char],
        undo: BracketUndo,
    ) -> EngineAction {
        let charset = self.config.charset;
        let shown: Vec<char> = encode_string(charset, &old_display.iter().collect::<String>())
            .chars()
            .collect();
        self.display = undo.display;
        self.char_raw_starts = undo.char_raw_starts;
        self.raw.truncate(undo.raw_len);
        self.had_transform = undo.had_transform;
        let mut wanted: Vec<char> = encode_string(charset, &self.current_word()).chars().collect();
        match self.process_delimiter(ch) {
            EngineAction::PassThrough => wanted.push(ch),
            EngineAction::Replace { backspaces, text } => {
                wanted.truncate(wanted.len().saturating_sub(backspaces));
                wanted.extend(text.chars());
            }
        }
        let common = shown
            .iter()
            .zip(wanted.iter())
            .take_while(|(a, b)| a == b)
            .count();
        EngineAction::Replace {
            backspaces: shown.len() - common,
            text: wanted[common..].iter().collect(),
        }
    }

    pub(crate) fn resolve_key_role(&self, ch: char) -> KeyRole {
        let role = classify_key(ch, &self.config);
        if role != KeyRole::Circumflex(None) || self.config.input_method != InputMethod::Custom {
            return role;
        }
        let map = &self.config.custom_keymap;
        let allowed: Vec<VowelFamily> = [
            (map.circumflex_a, VowelFamily::A),
            (map.circumflex_e, VowelFamily::E),
            (map.circumflex_o, VowelFamily::O),
        ]
        .into_iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(&ch))
        .map(|(_, family)| family)
        .collect();
        if allowed.len() != 2 {
            return role;
        }
        self.display
            .iter()
            .rev()
            .find_map(|&c| {
                decode_vowel(c)
                    .map(|(base, _, _)| base_family(base))
                    .filter(|family| allowed.contains(family))
            })
            .map_or(KeyRole::Normal, |family| KeyRole::Circumflex(Some(family)))
    }

    pub(crate) fn modifier_key_applies(&self, ch: char) -> bool {
        let role = self.resolve_key_role(ch);
        let config = &self.config;
        if matches!(
            role,
            KeyRole::Horn(_) | KeyRole::HornOrBreve(_) | KeyRole::QuickUHornStandalone
        ) && config.input_method == InputMethod::Custom
            && config.quick_w_to_u_horn
            && ch.eq_ignore_ascii_case(&config.custom_keymap.quick_u_horn)
        {
            return true;
        }
        if self.display.is_empty() {
            return false;
        }
        let mut probe = self.display.clone();
        let outcome = match role {
            KeyRole::Normal => return false,
            KeyRole::QuickOHornBracket
            | KeyRole::QuickUHornBracket
            | KeyRole::QuickUHornStandalone => return true,
            KeyRole::Tone(tone) => {
                if self.has_escape(EscapedKey::Tone(tone)) {
                    return false;
                }
                try_apply_tone(&mut probe, tone, config)
            }
            KeyRole::RemoveTone => try_apply_tone(&mut probe, Tone::None, config),
            KeyRole::Circumflex(family) => {
                let check_fam = family.or_else(|| self.last_vowel_family());
                if check_fam.is_some_and(|family| self.has_escape(EscapedKey::Circumflex(family))) {
                    return false;
                }
                try_apply_circumflex(&mut probe, family, config)
            }
            KeyRole::Breve => {
                if self.has_escape(EscapedKey::Breve) {
                    return false;
                }
                try_apply_breve(&mut probe, config)
            }
            KeyRole::Horn(family) | KeyRole::HornOrBreve(family) => {
                if self.auto_o_horn {
                    return true;
                }
                let horn = if self.has_escape(EscapedKey::Horn) {
                    TransformOutcome::Ignored
                } else {
                    try_apply_horn_family(&mut probe, family, config)
                };
                let breve_allowed = matches!(role, KeyRole::HornOrBreve(_))
                    && !self.has_escape(EscapedKey::Breve);
                match horn {
                    TransformOutcome::Ignored if breve_allowed => {
                        try_apply_breve(&mut probe, config)
                    }
                    outcome => outcome,
                }
            }
            KeyRole::DStroke => {
                if self.has_escape(EscapedKey::DStroke) {
                    return false;
                }
                self.d_stroke_outcome(&mut probe, self.raw.len(), ch)
            }
        };
        !matches!(outcome, TransformOutcome::Ignored)
    }

    fn bracket_target_char(&self, ch: char) -> Option<char> {
        if self.config.input_method == InputMethod::Custom {
            let map = &self.config.custom_keymap;
            if ch == map.quick_o_horn_key {
                return Some(if ch.is_uppercase() { 'Ơ' } else { 'ơ' });
            }
            if map.quick_o_horn_key == '[' && ch == '{' {
                return Some('Ơ');
            }
            if map.quick_o_horn_key.is_ascii_lowercase()
                && ch == map.quick_o_horn_key.to_ascii_uppercase()
            {
                return Some('Ơ');
            }
            if ch == map.quick_u_horn_key {
                return Some(if ch.is_uppercase() { 'Ư' } else { 'ư' });
            }
            if map.quick_u_horn_key == ']' && ch == '}' {
                return Some('Ư');
            }
            if map.quick_u_horn_key.is_ascii_lowercase()
                && ch == map.quick_u_horn_key.to_ascii_uppercase()
            {
                return Some('Ư');
            }
            return None;
        }
        match ch {
            '[' => Some('ơ'),
            '{' => Some('Ơ'),
            ']' => Some('ư'),
            '}' => Some('Ư'),
            _ => None,
        }
    }

    pub(crate) fn apply_key_role(&mut self, ch: char, role: KeyRole) -> bool {
        if !matches!(
            role,
            KeyRole::Normal
                | KeyRole::HornOrBreve(_)
                | KeyRole::Horn(_)
                | KeyRole::Tone(_)
                | KeyRole::RemoveTone
        ) {
            self.auto_o_horn = false;
        }
        match role {
            KeyRole::Normal => false,
            KeyRole::DStroke => self.apply_d_stroke(ch),
            KeyRole::Circumflex(family) => self.apply_circumflex_role(ch, family),
            KeyRole::Breve => self.apply_breve_role(ch),
            KeyRole::Horn(family) => self.apply_horn_role(ch, family),
            KeyRole::HornOrBreve(family) => self.apply_w_key(ch, family),
            KeyRole::QuickUHornStandalone => self.try_standalone_u_horn(ch),
            KeyRole::Tone(tone) => self.apply_tone_role(ch, tone),
            KeyRole::RemoveTone => self.apply_remove_tone(),
            KeyRole::QuickOHornBracket | KeyRole::QuickUHornBracket => false,
        }
    }

    fn apply_remove_tone(&mut self) -> bool {
        let applied = matches!(
            try_apply_tone(&mut self.display, Tone::None, &self.config),
            TransformOutcome::Applied
        );
        let follows_tone_key = self.raw.iter().rev().nth(1).is_some_and(|&key| {
            matches!(classify_key(key, &self.config), KeyRole::Tone(_))
        });
        if applied && follows_tone_key && !self.has_escape(EscapedKey::RemovedTone) {
            self.record_escape(EscapedKey::RemovedTone);
        }
        applied
    }

    fn sync_reverted_plain_ascii(&mut self, key_is_letter: bool) {
        let pair = self
            .raw
            .last_chunk::<2>()
            .is_some_and(|[first, second]| first.eq_ignore_ascii_case(second));
        let explicit_escape = pair
            && (!key_is_letter
                || self
                    .raw
                    .last_chunk::<3>()
                    .is_some_and(|[target, applier, _]| target.eq_ignore_ascii_case(applier)));
        if explicit_escape && self.display.iter().all(char::is_ascii) {
            self.sync_raw_to_display();
        }
    }

    fn distant_stroke_is_fresh(&self, chars: &[char], typed: usize) -> bool {
        let Some(previous) = typed.checked_sub(1) else {
            return false;
        };
        chars.len() > 1
            && matches!(chars[0], 'đ' | 'Đ')
            && !matches!(chars[chars.len() - 1], 'd' | 'D' | 'đ' | 'Đ')
            && is_consonant_abbreviation(chars)
            && self.char_raw_starts.last().is_some_and(|&start| start < previous)
            && self
                .raw
                .get(previous)
                .is_some_and(|&key| classify_key(key, &self.config) == KeyRole::DStroke)
    }

    fn d_stroke_outcome(&self, chars: &mut [char], typed: usize, key: char) -> TransformOutcome {
        if matches!(key, 'd' | 'D') && matches!(chars, [.., 'd' | 'D', 'd' | 'D']) {
            return TransformOutcome::Ignored;
        }
        if self.distant_stroke_is_fresh(chars, typed) {
            chars[0] = if chars[0] == 'Đ' { 'D' } else { 'd' };
            return TransformOutcome::Reverted;
        }
        try_apply_d_stroke(
            chars,
            self.config.free_tone,
            self.config.spelling_check,
            self.config.allow_fjwz,
            key.is_ascii_alphabetic(),
        )
    }

    fn apply_d_stroke(&mut self, ch: char) -> bool {
        if self.has_escape(EscapedKey::DStroke) {
            return false;
        }
        let mut chars = std::mem::take(&mut self.display);
        let outcome = self.d_stroke_outcome(&mut chars, self.raw.len().saturating_sub(1), ch);
        self.display = chars;
        match outcome {
            TransformOutcome::Applied => {
                self.had_transform = true;
                true
            }
            TransformOutcome::Reverted => {
                self.display.push(ch);
                self.record_escape(EscapedKey::DStroke);
                self.sync_reverted_plain_ascii(ch.is_ascii_alphabetic());
                true
            }
            TransformOutcome::Ignored => false,
        }
    }

    fn apply_circumflex_role(&mut self, ch: char, family: Option<VowelFamily>) -> bool {
        let check_fam = family.or_else(|| self.last_vowel_family());
        if check_fam.is_some_and(|family| self.has_escape(EscapedKey::Circumflex(family))) {
            return false;
        }
        match try_apply_circumflex(&mut self.display, family, &self.config) {
            TransformOutcome::Applied => {
                self.had_transform = true;
                true
            }
            TransformOutcome::Reverted => {
                self.display.push(ch);
                if let Some(family) = check_fam {
                    self.record_escape(EscapedKey::Circumflex(family));
                }
                self.sync_reverted_plain_ascii(ch.is_ascii_alphabetic());
                true
            }
            TransformOutcome::Ignored => false,
        }
    }

    fn apply_breve_role(&mut self, ch: char) -> bool {
        if self.has_escape(EscapedKey::Breve) {
            return false;
        }
        match try_apply_breve(&mut self.display, &self.config) {
            TransformOutcome::Applied => {
                self.had_transform = true;
                true
            }
            TransformOutcome::Reverted => {
                self.display.push(ch);
                self.record_escape(EscapedKey::Breve);
                self.sync_reverted_plain_ascii(false);
                true
            }
            TransformOutcome::Ignored => false,
        }
    }

    fn apply_horn_role(&mut self, ch: char, family: Option<VowelFamily>) -> bool {
        if self.auto_o_horn {
            self.auto_o_horn = false;
            self.last_w_standalone = false;
            return true;
        }
        if self.try_revert_standalone_u_horn(ch) {
            return true;
        }
        if !self.has_escape(EscapedKey::Horn) {
            match try_apply_horn_family(&mut self.display, family, &self.config) {
                TransformOutcome::Applied => {
                    self.had_transform = true;
                    self.last_w_standalone = false;
                    return true;
                }
                TransformOutcome::Reverted => {
                    self.display.push(ch);
                    self.record_escape(EscapedKey::Horn);
                    self.last_w_standalone = false;
                    self.sync_reverted_plain_ascii(false);
                    return true;
                }
                TransformOutcome::Ignored => {}
            }
        }
        self.try_standalone_u_horn(ch)
    }

    fn apply_tone_role(&mut self, ch: char, tone: Tone) -> bool {
        if self.has_escape(EscapedKey::Tone(tone)) {
            return false;
        }
        let toned = ch.is_ascii_digit().then(|| self.display.clone());
        match try_apply_tone(&mut self.display, tone, &self.config) {
            TransformOutcome::Applied => {
                self.had_transform = true;
                true
            }
            TransformOutcome::Reverted if toned.is_some_and(|toned| self.restores_typed_keys(&toned)) => {
                self.show_raw();
                self.record_escape(EscapedKey::Tone(tone));
                true
            }
            TransformOutcome::Reverted => {
                self.display.push(ch);
                self.record_escape(EscapedKey::Tone(tone));
                true
            }
            TransformOutcome::Ignored => false,
        }
    }

    fn apply_w_key(&mut self, ch: char, horn_family: Option<VowelFamily>) -> bool {
        if self.auto_o_horn {
            self.auto_o_horn = false;
            self.last_w_standalone = false;
            return true;
        }
        if self.try_revert_standalone_u_horn(ch) {
            return true;
        }
        if !self.has_escape(EscapedKey::Horn) {
            match try_apply_horn_family(&mut self.display, horn_family, &self.config) {
                TransformOutcome::Applied => {
                    self.had_transform = true;
                    self.last_w_standalone = false;
                    return true;
                }
                TransformOutcome::Reverted => {
                    self.display.push(ch);
                    self.record_escape(EscapedKey::Horn);
                    self.last_w_standalone = false;
                    self.sync_reverted_plain_ascii(false);
                    return true;
                }
                TransformOutcome::Ignored => {}
            }
        }
        if !self.has_escape(EscapedKey::Breve) {
            match try_apply_breve(&mut self.display, &self.config) {
                TransformOutcome::Applied => {
                    self.had_transform = true;
                    self.last_w_standalone = false;
                    return true;
                }
                TransformOutcome::Reverted => {
                    self.display.push(ch);
                    self.record_escape(EscapedKey::Breve);
                    self.last_w_standalone = false;
                    self.sync_reverted_plain_ascii(false);
                    return true;
                }
                TransformOutcome::Ignored => {}
            }
        }
        self.try_standalone_u_horn(ch)
    }

    fn try_revert_standalone_u_horn(&mut self, ch: char) -> bool {
        if !(self.last_w_standalone && matches!(self.display.last(), Some('ư' | 'Ư'))) {
            return false;
        }
        let upper = self.display.pop().is_some_and(|c| c.is_uppercase());
        self.display.push(if upper {
            ch.to_ascii_uppercase()
        } else {
            ch.to_ascii_lowercase()
        });
        self.last_w_standalone = false;
        self.record_escape(EscapedKey::StandaloneW);
        self.sync_reverted_plain_ascii(false);
        true
    }

    fn try_standalone_u_horn(&mut self, ch: char) -> bool {
        if self.try_revert_standalone_u_horn(ch) {
            return true;
        }
        let allow_custom = self.config.input_method == InputMethod::Custom
            && ch.eq_ignore_ascii_case(&self.config.custom_keymap.quick_u_horn);
        let allow_telex = self.config.input_method == InputMethod::Telex;
        let allow_standalone = (allow_telex || allow_custom)
            && self.config.quick_w_to_u_horn
            && !self.has_escape(EscapedKey::StandaloneW);
        if allow_standalone && self.can_insert_w_as_u_horn() {
            let target = if ch.is_uppercase() { 'Ư' } else { 'ư' };
            self.display.push(target);
            self.had_transform = true;
            self.last_w_standalone = true;
            reanchor_tone(&mut self.display, &self.config);
            return true;
        }
        self.last_w_standalone = false;
        false
    }

    fn can_insert_w_as_u_horn(&self) -> bool {
        if self.display.is_empty() || !self.config.spelling_check {
            return true;
        }
        let mut candidate = self.display.clone();
        candidate.push('ư');
        parse_syllable(&candidate, self.config.allow_fjwz).is_some_and(|parsed| {
            parsed.vowels.len() == 1
                && parsed.onset != "p"
                && is_valid_typing_prefix(&parsed, self.config.allow_fjwz)
        })
    }

    pub(crate) fn append_normal_char(&mut self, ch: char) {
        self.last_w_standalone = false;
        if let [q, u, key] = self.display.as_slice()
            && q.eq_ignore_ascii_case(&'q')
            && u.eq_ignore_ascii_case(&'u')
            && is_vietnamese_vowel(ch)
            && matches!(self.config.input_method, InputMethod::Telex | InputMethod::SimpleTelex)
            && let KeyRole::Tone(tone) = classify_key(*key, &self.config)
        {
            let mut candidate = vec![*q, *u, ch];
            if matches!(
                try_apply_tone(&mut candidate, tone, &self.config),
                TransformOutcome::Applied
            ) {
                self.display = candidate;
                self.had_transform = true;
                return;
            }
        }
        if is_vietnamese_vowel(ch) && !matches!(ch.to_ascii_lowercase(), 'i' | 'u') {
            self.auto_o_horn = false;
        }
        if self.config.vietnamese_enabled
            && matches!(ch, 'o' | 'O')
            && !self.has_escape(EscapedKey::Horn)
            && self
                .display
                .last()
                .is_some_and(|&prev| decode_vowel(prev).is_some_and(|(b, _, _)| b == BaseVowel::UHorn))
        {
            self.display.push(if ch == 'O' { 'Ơ' } else { 'ơ' });
            self.had_transform = true;
            self.auto_o_horn = true;
            reanchor_tone(&mut self.display, &self.config);
            return;
        }
        let closes_ng = ch.eq_ignore_ascii_case(&'g')
            && self.display.last().is_some_and(|c| c.eq_ignore_ascii_case(&'n'));
        if self.config.vietnamese_enabled
            && (closes_ng || matches!(ch.to_ascii_lowercase(), 'n' | 'm' | 'c' | 't' | 'p' | 'i' | 'u'))
        {
            promote_u_ohorn_for_suffix(&mut self.display, &[ch], &self.config);
        }
        self.display.push(ch);
        reanchor_tone(&mut self.display, &self.config);
    }
}
