use std::collections::VecDeque;

use crate::config::{Charset, Config, InputMethod};
use crate::engine_helpers::{
    RevertState, encode_string, encoded_len, find_macro, has_vietnamese_diacritics,
    is_composed_vietnamese_word, match_macro, should_auto_restore,
};
use crate::tables::{Tone, VowelFamily, base_family, decode_vowel};
use crate::transform::{KeyRole, classify_key, reanchor_tone};

const SENTENCE_TRAIL_LIMIT: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineAction {
    PassThrough,
    Replace { backspaces: usize, text: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EscapedKey {
    Tone(Tone),
    Circumflex(VowelFamily),
    Breve,
    Horn,
    DStroke,
    StandaloneW,
    RemovedTone,
    QuickKey(char),
}

impl EscapedKey {
    fn cancels(self, role: KeyRole) -> bool {
        match (self, role) {
            (Self::Tone(_) | Self::RemovedTone, KeyRole::Tone(_) | KeyRole::RemoveTone)
            | (Self::Circumflex(_), KeyRole::Circumflex(None))
            | (Self::DStroke, KeyRole::DStroke)
            | (Self::Horn, KeyRole::Horn(_) | KeyRole::HornOrBreve(_))
            | (Self::Breve, KeyRole::Breve | KeyRole::HornOrBreve(_)) => true,
            (Self::Circumflex(family), KeyRole::Circumflex(Some(other))) => family == other,
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
struct Spelling {
    chars: Vec<char>,
    char_raw_starts: Vec<usize>,
    escapes: Vec<(usize, EscapedKey)>,
}

#[derive(Debug, Clone)]
pub(crate) struct BracketUndo {
    pub(crate) key: char,
    pub(crate) display: Vec<char>,
    pub(crate) char_raw_starts: Vec<usize>,
    pub(crate) raw_len: usize,
    pub(crate) had_transform: bool,
}

#[derive(Debug, Clone)]
struct CommittedWord {
    transformed: Spelling,
    raw: Vec<char>,
    had_transform: bool,
    delimiter: char,
    showing_raw: bool,
}

#[derive(Debug, Clone)]
pub struct Engine {
    pub(crate) config: Config,
    pub(crate) display: Vec<char>,
    pub(crate) raw: Vec<char>,
    pub(crate) char_raw_starts: Vec<usize>,
    pub(crate) had_transform: bool,
    escapes: Vec<(usize, EscapedKey)>,
    pub(crate) last_w_standalone: bool,
    pub(crate) bracket_undo: Option<BracketUndo>,
    pub(crate) auto_o_horn: bool,
    awaiting_sentence_space: bool,
    sentence_cap_pending: bool,
    sentence_trail: Vec<char>,
    sentence_seed: Option<char>,
    can_pop_history: bool,
    temporary_english: bool,
    bypass_until_whitespace: bool,
    bypass_span: usize,
    viqr_escape_pending: bool,
    word_bypassed: bool,
    last_delim: Option<char>,
    leading_delim: Option<char>,
    clock_offset_secs: i64,
    clipboard_text: Option<String>,
    pending_cursor_left: usize,
    last_esc_word: Option<String>,
    stashed_undo_display: Option<Spelling>,
    history: VecDeque<CommittedWord>,
}

impl Engine {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            display: Vec::new(),
            raw: Vec::new(),
            char_raw_starts: Vec::new(),
            had_transform: false,
            escapes: Vec::new(),
            last_w_standalone: false,
            bracket_undo: None,
            auto_o_horn: false,
            awaiting_sentence_space: false,
            sentence_cap_pending: false,
            sentence_trail: Vec::new(),
            sentence_seed: None,
            can_pop_history: false,
            temporary_english: false,
            bypass_until_whitespace: false,
            bypass_span: 0,
            viqr_escape_pending: false,
            word_bypassed: false,
            last_delim: None,
            leading_delim: None,
            clock_offset_secs: 0,
            clipboard_text: None,
            pending_cursor_left: 0,
            last_esc_word: None,
            stashed_undo_display: None,
            history: VecDeque::with_capacity(16),
        }
    }

    pub fn set_clock_offset_secs(&mut self, offset_secs: i64) {
        self.clock_offset_secs = offset_secs;
    }

    pub fn set_clipboard_text(&mut self, text: Option<String>) {
        self.clipboard_text = text;
    }

    pub fn take_pending_cursor_left(&mut self) -> usize {
        let n = self.pending_cursor_left;
        self.pending_cursor_left = 0;
        n
    }

    pub fn last_esc_word(&self) -> Option<&str> {
        self.last_esc_word.as_deref()
    }

    pub fn last_word_for_dict(&self) -> Option<String> {
        if let Some(w) = &self.last_esc_word
            && !w.trim().is_empty()
        {
            return Some(w.clone());
        }
        if !self.display.is_empty() {
            return Some(self.current_word());
        }
        self.history
            .back()
            .map(|h| {
                let slice = if h.showing_raw { &h.raw } else { &h.transformed.chars };
                slice.iter().collect()
            })
            .filter(|s: &String| !s.trim().is_empty())
    }

    pub fn set_temporary_english(&mut self, enabled: bool) {
        if self.temporary_english != enabled {
            self.temporary_english = enabled;
            self.clear_active_word();
            self.leave_delimiter_context();
        }
    }

    pub fn is_temporary_english(&self) -> bool {
        self.temporary_english
    }

    pub fn is_vietnamese_active(&self) -> bool {
        self.config.vietnamese_enabled && !self.temporary_english
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn update_config(&mut self, config: Config) {
        self.config = config;
    }

    pub fn set_vietnamese_enabled(&mut self, enabled: bool) {
        self.config.vietnamese_enabled = enabled;
        self.clear_active_word();
        self.leave_delimiter_context();
    }

    pub fn reset_all(&mut self) {
        self.clear_active_word();
        self.history.clear();
        self.leave_delimiter_context();
        self.awaiting_sentence_space = false;
        self.sentence_cap_pending = false;
        self.pending_cursor_left = 0;
        self.last_esc_word = None;
    }

    pub fn reset_word(&mut self) {
        self.clear_active_word();
        self.leave_delimiter_context();
    }

    pub fn step_back_delimiter(&mut self) {
        let trail = std::mem::take(&mut self.sentence_trail);
        let seed = self.sentence_seed.take();
        self.reset_word();
        self.sentence_trail = trail;
        self.sentence_seed = seed;
        self.step_sentence_trail_back();
    }

    fn step_sentence_trail_back(&mut self) {
        self.sentence_trail.pop();
        self.last_delim = self.sentence_trail.last().copied();
        self.replay_sentence_trail();
    }

    fn leave_delimiter_context(&mut self) {
        self.can_pop_history = false;
        self.bypass_until_whitespace = false;
        self.bypass_span = 0;
        self.viqr_escape_pending = false;
        self.last_delim = None;
        self.sentence_trail.clear();
        self.sentence_seed = None;
    }

    pub fn hydrate_word(&mut self, surrounding_before_cursor: &str) {
        self.clear_active_word();
        self.leave_delimiter_context();
        if !self.config.reedit_surrounding_word || surrounding_before_cursor.is_empty() {
            return;
        }
        let mut word_rev = Vec::new();
        for ch in surrounding_before_cursor.chars().rev() {
            if Self::is_word_delimiter(ch) {
                break;
            }
            word_rev.push(ch);
        }
        if word_rev.is_empty() {
            return;
        }
        if self.config.charset != Charset::Unicode && word_rev.iter().any(|c| !c.is_ascii()) {
            return;
        }
        word_rev.reverse();
        self.raw = word_rev.clone();
        self.display = word_rev;
        self.char_raw_starts = (0..self.display.len()).collect();
        self.had_transform = false;
        self.word_bypassed = self.looks_like_code_word();
    }

    pub fn toggle_last_committed_word(&mut self) -> EngineAction {
        if !self.display.is_empty() {
            let old_display = self.display.clone();
            if let Some(spelling) = self.stashed_undo_display.take() {
                self.restore_spelling(spelling);
                self.had_transform = self.display != self.raw;
                return self.replace_action(&old_display);
            }
            if self.display != self.raw {
                self.stashed_undo_display = Some(self.take_spelling());
                self.show_raw();
                return self.replace_action(&old_display);
            }
            return EngineAction::PassThrough;
        }
        if !self.can_pop_history {
            return EngineAction::PassThrough;
        }
        let Some(last) = self.history.back_mut() else {
            return EngineAction::PassThrough;
        };
        if last.transformed.chars == last.raw {
            return EngineAction::PassThrough;
        }
        let old_chars = if last.showing_raw {
            &last.raw
        } else {
            &last.transformed.chars
        };
        let new_chars = if last.showing_raw {
            &last.transformed.chars
        } else {
            &last.raw
        };
        let backspaces = encoded_len(self.config.charset, old_chars) + 1;
        let mut text = if last.showing_raw {
            let s: String = new_chars.iter().collect();
            encode_string(self.config.charset, &s)
        } else {
            new_chars.iter().collect()
        };
        text.push(last.delimiter);
        last.showing_raw = !last.showing_raw;
        EngineAction::Replace { backspaces, text }
    }

    pub fn current_word(&self) -> String {
        self.display.iter().collect()
    }

    pub fn raw_word(&self) -> String {
        self.raw.iter().collect()
    }

    pub fn is_word_delimiter(ch: char) -> bool {
        ch.is_whitespace()
            || matches!(
                ch,
                ',' | '.'
                    | ';'
                    | ':'
                    | '!'
                    | '?'
                    | '('
                    | ')'
                    | '{'
                    | '}'
                    | '['
                    | ']'
                    | '/'
                    | '\\'
                    | '-'
                    | '+'
                    | '='
                    | '*'
                    | '@'
                    | '#'
                    | '$'
                    | '%'
                    | '^'
                    | '&'
                    | '_'
                    | '~'
                    | '<'
                    | '>'
                    | '|'
                    | '"'
                    | '\''
                    | '`'
                    | '\u{2013}'
                    | '\u{2014}'
                    | '\u{2018}'
                    | '\u{2019}'
                    | '\u{201C}'
                    | '\u{201D}'
                    | '\u{2026}'
            )
    }

    pub fn is_active_delimiter(&self, ch: char) -> bool {
        self.should_handle_as_delimiter(ch)
    }

    fn macro_accepts_delimiter(&self, delimiter: char) -> bool {
        self.config.macro_enabled && (!self.config.macro_trigger_tab_only || delimiter == '\t')
    }

    pub fn macro_needs_clipboard(&self, delimiter: char) -> bool {
        self.macro_accepts_delimiter(delimiter)
            && !self.display.is_empty()
            && self.is_active_delimiter(delimiter)
            && find_macro(&self.config, &self.current_word(), &self.raw_word())
                .is_some_and(|(entry, _)| entry.expansion.contains("{clipboard}"))
    }

    pub fn process_key(&mut self, ch: char) -> EngineAction {
        if let Some(typed_keys) = self.end_viqr_escape(ch) {
            let action = self.process_key(ch);
            return Self::append_action(typed_keys, action, ch);
        }
        if self.should_handle_as_delimiter(ch) {
            return self.process_delimiter(ch);
        }
        let prev_delim = self.last_delim.take();
        self.stashed_undo_display = None;
        self.sentence_trail.clear();
        self.sentence_seed = None;
        if self.display.is_empty() {
            self.last_esc_word = None;
            self.leading_delim = prev_delim;
        }
        if !self.is_vietnamese_active() {
            return self.process_key_when_disabled(ch);
        }
        self.can_pop_history = false;
        if self.bypass_until_whitespace || self.word_bypassed {
            if self.bypass_until_whitespace {
                self.bypass_span += 1;
            }
            self.bracket_undo = None;
            self.awaiting_sentence_space = false;
            if ch.is_alphanumeric() {
                self.sentence_cap_pending = false;
            }
            let old_display = self.display.clone();
            self.raw.push(ch);
            self.display.push(ch);
            self.char_raw_starts.push(self.raw.len() - 1);
            return self.diff_action_for_key(&old_display, Some(ch));
        }
        let effective_ch = self.apply_auto_capitalize(ch);
        let old_display = self.display.clone();
        let keeps_word =
            effective_ch.is_ascii_digit() && self.keeps_composed_word_before_digit();
        let is_plain_digit = keeps_word
            && classify_key(effective_ch, &self.config) == KeyRole::Normal
            && self.raw.iter().any(char::is_ascii_alphabetic);
        if is_plain_digit
            || (self.config.smart_code_bypass && self.should_trigger_word_bypass(effective_ch))
        {
            self.word_bypassed = true;
            if keeps_word {
                self.reset_pending_keys();
            } else if self.raw.iter().all(|c| c.is_ascii()) {
                self.show_raw();
            }
            self.bracket_undo = None;
            self.raw.push(effective_ch);
            self.display.push(effective_ch);
            self.char_raw_starts.push(self.raw.len() - 1);
            return self.diff_action_for_key(&old_display, Some(ch));
        }

        if let Some(action) = self.try_bracket_shortcut(effective_ch, &old_display, prev_delim) {
            return action;
        }
        self.bracket_undo = None;
        if self.config.quick_start_consonant {
            self.raise_quick_start_pair(effective_ch);
        }

        self.raw.push(effective_ch);
        let quick_handled = (self.config.quick_start_consonant
            && crate::engine_quick::try_apply_quick_start(
                &mut self.display,
                self.raw.len(),
                &mut self.char_raw_starts,
                effective_ch,
            ))
            || (self.config.quick_telex
                && crate::engine_quick::try_apply_quick_telex(
                    &mut self.display,
                    self.raw.len(),
                    &mut self.char_raw_starts,
                    effective_ch,
                ));
        if quick_handled {
            self.had_transform = true;
            return self.diff_action_for_key(&old_display, Some(ch));
        }

        let role = self.resolve_key_role(effective_ch);
        let mut handled = self.apply_key_role(effective_ch, role);
        if !handled && self.config.quick_end_consonant
            && crate::engine_quick::try_apply_quick_end_consonant(
                &mut self.display,
                self.raw.len(),
                &mut self.char_raw_starts,
                effective_ch,
                &self.config,
            ) {
                self.had_transform = true;
                handled = true;
            }
        if !handled {
            self.append_normal_char(effective_ch);
        } else if self.display == old_display {
            return EngineAction::Replace {
                backspaces: 0,
                text: String::new(),
            };
        }
        while self.char_raw_starts.len() < self.display.len() {
            self.char_raw_starts.push(self.raw.len().saturating_sub(1));
        }
        self.char_raw_starts.truncate(self.display.len());
        self.diff_action_for_key(&old_display, Some(ch))
    }

    pub fn process_backspace(&mut self) -> EngineAction {
        self.stashed_undo_display = None;
        self.viqr_escape_pending = false;
        if self.bypass_until_whitespace {
            self.bypass_span = self.bypass_span.saturating_sub(1);
            if self.bypass_span == 0 {
                self.bypass_until_whitespace = false;
            }
        }
        if self.display.is_empty() {
            self.step_sentence_trail_back();
            if self.can_pop_history {
                self.can_pop_history = false;
                if let Some(prev) = self.history.pop_back() {
                    self.raw = prev.raw;
                    if prev.showing_raw {
                        self.show_raw();
                    } else {
                        self.restore_spelling(prev.transformed);
                        self.had_transform = prev.had_transform;
                    }
                    self.word_bypassed = self.stays_bypassed();
                }
            }
            return EngineAction::PassThrough;
        }
        let old_display = self.display.clone();
        self.display.pop();
        if let Some(raw_start) = self.char_raw_starts.pop() {
            let shares_previous_key = raw_start > 0
                && raw_start == self.raw.len()
                && self.char_raw_starts.last() == Some(&(raw_start - 1));
            self.raw.truncate(raw_start);
            if shares_previous_key
                && let (Some(&kept), Some(slot)) = (self.display.last(), self.raw.last_mut())
                && kept.is_ascii()
            {
                *slot = kept;
            }
        } else if !self.raw.is_empty() {
            self.raw.pop();
        }
        self.trim_escapes();
        self.reset_pending_keys();
        if self.display.is_empty() {
            self.clear_active_word();
        } else if self.word_bypassed {
            self.word_bypassed = self.stays_bypassed();
            self.had_transform = self.display != self.raw;
        } else {
            self.had_transform = self.display != self.raw;
            reanchor_tone(&mut self.display, &self.config);
        }
        let action = self.diff_action(&old_display);
        match &action {
            EngineAction::Replace { backspaces: 1, text } if text.is_empty() => {
                EngineAction::PassThrough
            }
            _ => action,
        }
    }

    pub fn process_escape(&mut self) -> EngineAction {
        if !self.is_vietnamese_active()
            || !self.config.esc_restore
            || !self.had_transform
            || self.display.is_empty()
        {
            return EngineAction::PassThrough;
        }
        let backspaces = encoded_len(self.config.charset, &self.display);
        let text: String = self.raw.iter().collect();
        self.last_esc_word = Some(text.clone());
        self.stashed_undo_display = None;
        self.show_raw();
        self.record_escape(EscapedKey::DStroke);
        self.record_escape(EscapedKey::Breve);
        self.record_escape(EscapedKey::Horn);
        self.record_escape(EscapedKey::StandaloneW);
        EngineAction::Replace { backspaces, text }
    }

    pub fn process_delimiter(&mut self, delimiter: char) -> EngineAction {
        if let Some(typed_keys) = self.end_viqr_escape(delimiter) {
            let action = self.process_delimiter(delimiter);
            return Self::append_action(typed_keys, action, delimiter);
        }
        self.stashed_undo_display = None;
        self.bracket_undo = None;
        let active_vietnamese = self.is_vietnamese_active();
        if std::mem::take(&mut self.viqr_escape_pending)
            && active_vietnamese
            && self.display.is_empty()
            && Self::is_viqr_mark(delimiter)
        {
            return self.replace_escape_backslash(delimiter);
        }
        let viqr_escape = active_vietnamese
            && self.config.input_method == InputMethod::Viqr
            && delimiter == '\\'
            && !self.bypass_until_whitespace
            && !self.word_bypassed
            && !self.display.is_empty();
        let triggers_code_bypass = !viqr_escape
            && active_vietnamese
            && self.config.smart_code_bypass
            && self.should_trigger_delimiter_bypass(delimiter);
        if self.bypass_until_whitespace {
            self.bypass_span += 1;
        } else if triggers_code_bypass {
            self.bypass_until_whitespace = true;
            self.bypass_span = 1;
        }
        let action = self.commit_delimiter(delimiter, active_vietnamese, triggers_code_bypass);
        self.viqr_escape_pending = viqr_escape;
        action
    }

    fn end_viqr_escape(&mut self, next: char) -> Option<(usize, String)> {
        if !self.viqr_escape_pending || Self::is_viqr_mark(next) {
            return None;
        }
        self.viqr_escape_pending = false;
        if !self.config.smart_code_bypass {
            return None;
        }
        self.bypass_until_whitespace = true;
        self.bypass_span = 1;
        self.typed_keys_before_backslash()
    }

    fn append_action(
        (backspaces, mut text): (usize, String),
        action: EngineAction,
        typed: char,
    ) -> EngineAction {
        match action {
            EngineAction::PassThrough => text.push(typed),
            EngineAction::Replace { backspaces: erased, text: added } => {
                for _ in 0..erased {
                    text.pop();
                }
                text.push_str(&added);
            }
        }
        EngineAction::Replace { backspaces, text }
    }

    fn typed_keys_before_backslash(&mut self) -> Option<(usize, String)> {
        if !self.can_pop_history {
            return None;
        }
        let charset = self.config.charset;
        let last = self.history.back_mut()?;
        if last.showing_raw
            || last.delimiter != '\\'
            || last.transformed.chars == last.raw
            || !last.raw.iter().all(char::is_ascii)
        {
            return None;
        }
        last.showing_raw = true;
        let mut text: String = last.raw.iter().collect();
        text.push('\\');
        Some((encoded_len(charset, &last.transformed.chars) + 1, text))
    }

    pub(crate) fn restores_typed_keys(&self, composed: &[char]) -> bool {
        let Some((_, typed)) = self.raw.split_last() else {
            return false;
        };
        self.config.auto_restore_wrong_word
            && should_auto_restore(
                &self.config,
                composed,
                &composed.iter().collect::<String>(),
                &typed.iter().collect::<String>(),
                RevertState {
                    keep_spelling: self.should_keep_reverted_spelling(),
                    circumflex: self.escaped_circumflex(),
                    tone_removed: self.has_escape(EscapedKey::RemovedTone),
                },
                ' ',
            )
    }

    fn replace_escape_backslash(&mut self, mark: char) -> EngineAction {
        self.sentence_trail.pop();
        self.replay_sentence_trail();
        if self.can_pop_history
            && let Some(last) = self.history.back_mut()
        {
            last.delimiter = mark;
        }
        self.last_delim = Some(mark);
        self.update_sentence_state(mark);
        EngineAction::Replace {
            backspaces: 1,
            text: mark.to_string(),
        }
    }

    fn finish_delimiter(&mut self, delimiter: char, word_committed: bool, word_end: Option<char>) {
        self.can_pop_history = word_committed && !matches!(delimiter, '\n' | '\r' | '\t');
        self.last_delim = Some(delimiter);
        if delimiter.is_whitespace() {
            self.bypass_until_whitespace = false;
            self.bypass_span = 0;
        }
        if let Some(end) = word_end {
            self.sentence_seed = Some(end);
            self.replay_sentence_trail();
        }
        self.update_sentence_state(delimiter);
    }

    fn commit_delimiter(
        &mut self,
        delimiter: char,
        active_vietnamese: bool,
        triggers_code_bypass: bool,
    ) -> EngineAction {
        if self.display.is_empty() {
            self.finish_delimiter(delimiter, false, None);
            return EngineAction::PassThrough;
        }

        self.sentence_trail.clear();
        self.sentence_seed = None;
        let mut display_str = self.current_word();
        let raw_str = self.raw_word();
        if self.last_esc_word.as_deref().is_some_and(|word| word != raw_str) {
            self.last_esc_word = None;
        }
        let word_end = self
            .display
            .last()
            .copied()
            .filter(|c| matches!(c, '.' | '!' | '?'));
        let allow_macro = self.macro_accepts_delimiter(delimiter)
            && (active_vietnamese || self.config.macro_when_english)
            && !self.bypass_until_whitespace
            && !triggers_code_bypass
            && !self.leading_delim.is_some_and(Self::joins_code_token);

        if allow_macro
            && let Some(expanded) = match_macro(
                &self.config,
                &display_str,
                &raw_str,
                self.clock_offset_secs,
                self.clipboard_text.as_deref(),
            )
        {
            let backspaces = encoded_len(self.config.charset, &self.display);
            let consume_delim = self.config.macro_trigger_tab_only && delimiter == '\t';
            let out = if let Some(pos) = expanded.cursor_char_idx {
                let before: String = expanded.text.chars().take(pos).collect();
                let after: String = expanded.text.chars().skip(pos).collect();
                let before_enc = encode_string(self.config.charset, &before);
                let after_enc = encode_string(self.config.charset, &after);
                let mut left_steps = after_enc
                    .chars()
                    .filter(|c| !('\u{0300}'..='\u{036F}').contains(c))
                    .count();
                let mut combined = format!("{before_enc}{after_enc}");
                if !consume_delim {
                    combined.push(delimiter);
                    left_steps += 1;
                }
                self.pending_cursor_left = left_steps;
                combined
            } else {
                self.pending_cursor_left = 0;
                let mut combined = encode_string(self.config.charset, &expanded.text);
                if !consume_delim {
                    combined.push(delimiter);
                }
                combined
            };
            self.clear_active_word();
            self.finish_delimiter(delimiter, false, None);
            return EngineAction::Replace {
                backspaces,
                text: out,
            };
        }

        if triggers_code_bypass && self.display != self.raw && self.raw.iter().all(|c| c.is_ascii())
        {
            let backspaces = encoded_len(self.config.charset, &self.display);
            let mut out = raw_str;
            out.push(delimiter);
            self.show_raw();
            self.push_history(delimiter);
            self.clear_active_word();
            self.finish_delimiter(delimiter, true, None);
            return EngineAction::Replace {
                backspaces,
                text: out,
            };
        }

        let pre_delim_display = self.display.clone();
        if triggers_code_bypass
            && delimiter == '.'
            && self.is_reverted_w_pair()
            && let Some(&letter) = self.display.last()
        {
            self.raw.push(letter);
            self.display.push(letter);
            self.char_raw_starts.push(self.raw.len() - 1);
        }
        if active_vietnamese
            && !self.bypass_until_whitespace
            && !self.word_bypassed
            && self.config.spelling_check
            && self.had_transform
            && self.normalize_open_u_ohorn_word(&raw_str)
        {
            display_str = self.current_word();
        }

        if active_vietnamese
            && !self.bypass_until_whitespace
            && !self.word_bypassed
            && self.config.auto_restore_wrong_word
            && self.had_transform
            && should_auto_restore(
                &self.config,
                &self.display,
                &display_str,
                &raw_str,
                RevertState {
                    keep_spelling: self.should_keep_reverted_spelling(),
                    circumflex: self.escaped_circumflex(),
                    tone_removed: self.has_escape(EscapedKey::RemovedTone),
                },
                delimiter,
            )
        {
            let backspaces = encoded_len(self.config.charset, &pre_delim_display);
            let mut out = raw_str;
            out.push(delimiter);
            self.show_raw();
            self.push_history(delimiter);
            self.clear_active_word();
            self.finish_delimiter(delimiter, true, None);
            return EngineAction::Replace {
                backspaces,
                text: out,
            };
        }

        let norm_action = if self.display != pre_delim_display {
            match self.replace_action(&pre_delim_display) {
                EngineAction::Replace { backspaces, mut text } => {
                    text.push(delimiter);
                    EngineAction::Replace { backspaces, text }
                }
                EngineAction::PassThrough => EngineAction::PassThrough,
            }
        } else {
            EngineAction::PassThrough
        };

        self.push_history(delimiter);
        self.clear_active_word();
        self.finish_delimiter(delimiter, true, word_end);
        norm_action
    }

    fn joins_code_token(delimiter: char) -> bool {
        matches!(delimiter, '.' | '/' | '\\' | '@' | '_' | ':')
    }

    fn is_viqr_mark(ch: char) -> bool {
        matches!(ch, '\'' | '`' | '?' | '~' | '.' | '-' | '^' | '+' | '(')
    }

    fn should_handle_as_delimiter(&self, ch: char) -> bool {
        if !Self::is_word_delimiter(ch) {
            return false;
        }
        if self.bypass_until_whitespace || !self.is_vietnamese_active() {
            return true;
        }
        if self.viqr_escape_pending && Self::is_viqr_mark(ch) {
            return true;
        }
        match self.config.input_method {
            InputMethod::Telex => {
                !(self.config.quick_brackets && matches!(ch, '[' | ']' | '{' | '}'))
            }
            InputMethod::Viqr => !(Self::is_viqr_mark(ch) && self.modifier_key_applies(ch)),
            InputMethod::Custom => match self.resolve_key_role(ch) {
                KeyRole::Normal => true,
                KeyRole::QuickOHornBracket | KeyRole::QuickUHornBracket => false,
                _ => !self.modifier_key_applies(ch),
            },
            InputMethod::SimpleTelex | InputMethod::Vni => true,
        }
    }

    fn process_key_when_disabled(&mut self, ch: char) -> EngineAction {
        self.can_pop_history = false;
        self.awaiting_sentence_space = false;
        if ch.is_alphanumeric() {
            self.sentence_cap_pending = false;
        }
        if self.config.macro_enabled && self.config.macro_when_english {
            self.raw.push(ch);
            self.display.push(ch);
            self.char_raw_starts.push(self.raw.len() - 1);
        } else {
            self.clear_active_word();
        }
        EngineAction::PassThrough
    }

    fn apply_auto_capitalize(&mut self, ch: char) -> char {
        self.awaiting_sentence_space = false;
        if self.config.auto_capitalize_sentence
            && self.sentence_cap_pending
            && self.display.is_empty()
            && ch.is_ascii_alphabetic()
        {
            self.sentence_cap_pending = false;
            return ch.to_ascii_uppercase();
        }
        if ch.is_ascii_alphanumeric() {
            self.sentence_cap_pending = false;
        }
        ch
    }

    pub(crate) fn take_sentence_capital(&mut self) -> bool {
        let pending = self.config.auto_capitalize_sentence
            && self.sentence_cap_pending
            && self.display.is_empty();
        if pending {
            self.sentence_cap_pending = false;
        }
        pending
    }

    fn raise_quick_start_pair(&mut self, ch: char) {
        if ch.is_ascii_uppercase()
            && matches!(self.raw.as_slice(), ['F' | 'J' | 'W'])
            && let [first, second] = self.display.as_mut_slice()
            && first.is_ascii_uppercase()
            && second.is_ascii_lowercase()
        {
            *second = second.to_ascii_uppercase();
        }
    }

    fn keeps_composed_word_before_digit(&self) -> bool {
        is_composed_vietnamese_word(&self.config, &self.display, &self.raw_word())
    }

    pub(crate) fn diff_action(&self, old_display: &[char]) -> EngineAction {
        self.diff_action_for_key(old_display, None)
    }

    fn diff_action_for_key(&self, old_display: &[char], typed_ch: Option<char>) -> EngineAction {
        let common = old_display
            .iter()
            .zip(self.display.iter())
            .take_while(|(a, b)| a == b)
            .count();
        let backspaces = encoded_len(self.config.charset, &old_display[common..]);
        let tail: String = self.display[common..].iter().collect();
        if backspaces == 0 && tail.len() == 1 && self.config.charset == Charset::Unicode
            && let Some(ch) = tail.chars().next()
                && ch.is_ascii() && (typed_ch.is_none() || typed_ch == Some(ch)) {
                    return EngineAction::PassThrough;
                }
        self.replace_action(old_display)
    }

    fn replace_action(&self, old_display: &[char]) -> EngineAction {
        let common = old_display
            .iter()
            .zip(self.display.iter())
            .take_while(|(a, b)| a == b)
            .count();
        let backspaces = encoded_len(self.config.charset, &old_display[common..]);
        let tail: String = self.display[common..].iter().collect();
        let encoded = encode_string(self.config.charset, &tail);
        if backspaces == 0 && encoded.is_empty() {
            return EngineAction::PassThrough;
        }
        EngineAction::Replace {
            backspaces,
            text: encoded,
        }
    }

    pub(crate) fn last_vowel_family(&self) -> Option<VowelFamily> {
        self.display
            .iter()
            .rev()
            .find_map(|&c| decode_vowel(c).map(|(b, _, _)| base_family(b)))
    }

    fn should_trigger_word_bypass(&self, ch: char) -> bool {
        if self.raw.is_empty() {
            return false;
        }
        if ch.is_ascii_uppercase() && self.raw.iter().any(|c| c.is_ascii_lowercase()) {
            return true;
        }
        if self.digits_are_input_keys() {
            return false;
        }
        (ch.is_ascii_digit() && self.raw.iter().any(|c| c.is_ascii_alphabetic()))
            || (ch.is_ascii_alphabetic() && self.raw.iter().any(|c| c.is_ascii_digit()))
    }

    fn digits_are_input_keys(&self) -> bool {
        matches!(self.config.input_method, InputMethod::Vni | InputMethod::Custom)
    }

    fn looks_like_code_word(&self) -> bool {
        if !self.config.smart_code_bypass {
            return false;
        }
        let has_upper_after_lower = self.raw
            .iter()
            .skip_while(|c| !c.is_ascii_lowercase())
            .any(|c| c.is_ascii_uppercase());
        has_upper_after_lower
            || (!self.digits_are_input_keys()
                && self.raw.iter().any(char::is_ascii_alphabetic)
                && self.raw.iter().any(char::is_ascii_digit))
    }

    fn stays_bypassed(&self) -> bool {
        self.looks_like_code_word() || self.has_digit_after_composed_word()
    }

    fn has_digit_after_composed_word(&self) -> bool {
        self.display.iter().zip(&self.char_raw_starts).enumerate().any(|(index, (&ch, &start))| {
            ch.is_ascii_digit()
                && classify_key(ch, &self.config) == KeyRole::Normal
                && self.raw.get(..start).is_some_and(|typed| {
                    typed.iter().any(char::is_ascii_alphabetic)
                        && is_composed_vietnamese_word(
                            &self.config,
                            &self.display[..index],
                            &typed.iter().collect::<String>(),
                        )
                })
        })
    }

    fn should_trigger_delimiter_bypass(&self, delimiter: char) -> bool {
        match delimiter {
            '_' | '@' => true,
            '\\' => {
                self.display.is_empty()
                    || self.last_delim == Some(':')
                    || self.last_delim == Some('\\')
                    || self.raw.iter().all(|c| c.is_ascii())
            }
            '/' => {
                self.display.is_empty()
                    && matches!(self.last_delim, Some(':') | Some('.') | Some('~') | Some('/'))
            }
            '.' => {
                (self.raw_word().eq_ignore_ascii_case("www") || self.is_reverted_w_pair())
                    && self.last_delim.is_none_or(|d| d.is_whitespace())
            }
            _ => false,
        }
    }

    fn is_reverted_w_pair(&self) -> bool {
        self.raw == self.display
            && matches!(self.display.as_slice(), ['w' | 'W', 'w' | 'W'])
            && self.escapes.as_slice() == [(1, EscapedKey::StandaloneW)]
    }

    fn take_spelling(&mut self) -> Spelling {
        Spelling {
            chars: std::mem::take(&mut self.display),
            char_raw_starts: std::mem::take(&mut self.char_raw_starts),
            escapes: std::mem::take(&mut self.escapes),
        }
    }

    fn restore_spelling(&mut self, spelling: Spelling) {
        self.display = spelling.chars;
        self.char_raw_starts = spelling.char_raw_starts;
        self.escapes = spelling.escapes;
        self.reset_pending_keys();
    }

    pub(crate) fn show_raw(&mut self) {
        self.display.clone_from(&self.raw);
        self.char_raw_starts = (0..self.raw.len()).collect();
        self.escapes.clear();
        self.had_transform = false;
        self.reset_pending_keys();
    }

    fn push_history(&mut self, delimiter: char) {
        if self.history.len() >= 16 {
            self.history.pop_front();
        }
        let transformed = self.take_spelling();
        self.history.push_back(CommittedWord {
            transformed,
            raw: std::mem::take(&mut self.raw),
            had_transform: self.had_transform,
            delimiter,
            showing_raw: false,
        });
    }

    fn clear_active_word(&mut self) {
        self.display.clear();
        self.raw.clear();
        self.char_raw_starts.clear();
        self.had_transform = false;
        self.word_bypassed = false;
        self.leading_delim = None;
        self.stashed_undo_display = None;
        self.escapes.clear();
        self.reset_pending_keys();
    }

    fn reset_pending_keys(&mut self) {
        self.last_w_standalone = false;
        self.bracket_undo = None;
        self.auto_o_horn = false;
    }

    pub(crate) fn record_escape(&mut self, key: EscapedKey) {
        self.escapes.push((self.display.len(), key));
    }

    pub(crate) fn has_escape(&self, key: EscapedKey) -> bool {
        self.escapes.iter().any(|&(_, escaped)| escaped == key)
    }

    fn escaped_circumflex(&self) -> Option<VowelFamily> {
        self.escapes.iter().rev().find_map(|&(_, key)| match key {
            EscapedKey::Circumflex(family) => Some(family),
            _ => None,
        })
    }

    fn trim_escapes(&mut self) {
        let remaining = self.display.len();
        while let Some((_, key)) = self.escapes.pop_if(|(len, _)| *len > remaining) {
            self.remove_cancelled_modifiers(key);
        }
    }

    fn remove_cancelled_modifiers(&mut self, key: EscapedKey) {
        if self.raw == self.display {
            return;
        }
        let mut letters = self.display.iter().peekable();
        if self.escapes.is_empty()
            && self.raw.iter().all(|ch| {
                letters.next_if_eq(&ch).is_some() || key.cancels(classify_key(*ch, &self.config))
            })
            && letters.peek().is_none()
        {
            self.sync_raw_to_display();
            return;
        }
        let mut starts = self.char_raw_starts.iter_mut().peekable();
        let mut write = 0;
        for read in 0..self.raw.len() {
            if let Some(start) = starts.next_if(|start| **start == read) {
                *start = write;
            } else if key.cancels(classify_key(self.raw[read], &self.config)) {
                continue;
            }
            self.raw[write] = self.raw[read];
            write += 1;
        }
        self.raw.truncate(write);
    }

    pub(crate) fn sync_raw_to_display(&mut self) {
        self.raw.clone_from(&self.display);
        self.char_raw_starts = (0..self.display.len()).collect();
        self.had_transform = false;
    }

    fn normalize_open_u_ohorn_word(&mut self, raw_str: &str) -> bool {
        if raw_str.to_ascii_lowercase().starts_with('w') || crate::dict::is_english_word(raw_str) {
            return false;
        }
        let Some(parsed) = crate::syllable::parse_syllable(&self.display, self.config.allow_fjwz) else {
            return false;
        };
        if !parsed.coda.is_empty() || parsed.vowels.len() != 2 {
            return false;
        }
        let (b0, t0, u0) = parsed.vowels[0];
        let (b1, _, _) = parsed.vowels[1];
        if b0 != crate::tables::BaseVowel::UHorn || b1 != crate::tables::BaseVowel::OHorn {
            return false;
        }
        let mut candidate = self.display.clone();
        candidate[parsed.vowel_start] =
            crate::tables::encode_vowel(crate::tables::BaseVowel::U, t0, u0);
        let cand_str: String = candidate.iter().collect();
        if crate::dict::is_vietnamese_word_with_custom(
            &cand_str,
            self.config.allow_fjwz,
            &self.config.user_dict_words,
        ) {
            self.display = candidate;
            return true;
        }
        false
    }

    fn should_keep_reverted_spelling(&self) -> bool {
        self.escapes
            .iter()
            .any(|(_, key)| *key != EscapedKey::RemovedTone)
            && (!has_vietnamese_diacritics(&self.display)
                || self.escapes.iter().any(|(_, key)| matches!(key, EscapedKey::Tone(_))))
    }

    fn update_sentence_state(&mut self, delimiter: char) {
        if self.sentence_trail.len() >= SENTENCE_TRAIL_LIMIT {
            self.sentence_trail.remove(0);
            self.sentence_seed = None;
        }
        self.sentence_trail.push(delimiter);
        (self.awaiting_sentence_space, self.sentence_cap_pending) = Self::next_sentence_state(
            (self.awaiting_sentence_space, self.sentence_cap_pending),
            delimiter,
        );
    }

    fn replay_sentence_trail(&mut self) {
        (self.awaiting_sentence_space, self.sentence_cap_pending) = self
            .sentence_seed
            .iter()
            .chain(self.sentence_trail.iter())
            .fold((false, false), |state, &delimiter| {
                Self::next_sentence_state(state, delimiter)
            });
    }

    fn next_sentence_state((awaiting, pending): (bool, bool), delimiter: char) -> (bool, bool) {
        if matches!(delimiter, '\n' | '\r') {
            (false, true)
        } else if matches!(delimiter, '.' | '!' | '?') {
            (true, false)
        } else if delimiter.is_whitespace() {
            (false, awaiting || pending)
        } else {
            (false, false)
        }
    }
}
