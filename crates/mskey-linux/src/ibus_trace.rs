use std::fmt::{self, Write};

use mskey_core::trace::{esc, tail};

use crate::ibus_logic::IbusOp;
use crate::keyval::{
    IBUS_CONTROL_MASK, IBUS_LOCK_MASK, IBUS_MOD1_MASK, IBUS_MOD4_MASK, IBUS_SHIFT_MASK,
    KEY_BACKSPACE, keyval_to_char,
};

pub const IBUS_FORWARD_MASK: u32 = 1 << 25;
pub const IBUS_INPUT_PURPOSE_URL: u32 = 5;
pub const IBUS_INPUT_PURPOSE_PASSWORD: u32 = 8;
pub const IBUS_INPUT_PURPOSE_PIN: u32 = 9;
pub const WORD_TAIL: usize = 16;
pub const TEXT_TAIL: usize = 24;
const ZERO_WIDTH_SPACE: &str = "\u{200B}";

pub fn is_secure_purpose(purpose: u32) -> bool {
    matches!(purpose, IBUS_INPUT_PURPOSE_PASSWORD | IBUS_INPUT_PURPOSE_PIN)
}

pub struct KeyChar(pub u32);

impl fmt::Display for KeyChar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match keyval_to_char(self.0) {
            Some(ch) => {
                let mut utf8 = [0u8; 4];
                write!(f, " ch={}", esc(ch.encode_utf8(&mut utf8)))
            }
            None => Ok(()),
        }
    }
}

pub struct Mods(pub u32);

impl fmt::Display for Mods {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut any = false;
        for (mask, letter) in [
            (IBUS_SHIFT_MASK, 'S'),
            (IBUS_LOCK_MASK, 'L'),
            (IBUS_CONTROL_MASK, 'C'),
            (IBUS_MOD1_MASK, 'A'),
            (IBUS_MOD4_MASK, 'W'),
        ] {
            if self.0 & mask != 0 {
                f.write_char(letter)?;
                any = true;
            }
        }
        if !any {
            f.write_char('-')?;
        }
        Ok(())
    }
}

pub struct Word<'a>(pub &'a str);

impl fmt::Display for Word<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        esc(tail(self.0, WORD_TAIL)).fmt(f)
    }
}

struct Text<'a>(&'a str);

impl fmt::Display for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        esc(tail(self.0, TEXT_TAIL)).fmt(f)
    }
}

pub fn has_output(ops: &[IbusOp]) -> bool {
    ops.iter().any(|op| {
        matches!(
            op,
            IbusOp::UpdatePreedit(_)
                | IbusOp::HidePreedit
                | IbusOp::CommitText(_)
                | IbusOp::DeleteSurrounding(..)
                | IbusOp::ForwardKey(..)
                | IbusOp::PasteViaClipboard(..)
        )
    })
}

pub struct OpsLine<'a>(pub &'a [IbusOp]);

impl fmt::Display for OpsLine<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut backspaces = 0usize;
        for op in self.0 {
            if let IbusOp::ForwardKey(keyval, _, _) = op
                && *keyval == KEY_BACKSPACE
            {
                backspaces += 1;
                continue;
            }
            if backspaces > 0 {
                write!(f, " bs={backspaces}")?;
                backspaces = 0;
            }
            match op {
                IbusOp::UpdatePreedit(text) => write!(f, " pre={}", Text(text))?,
                IbusOp::HidePreedit => f.write_str(" hide=1")?,
                IbusOp::CommitText(text) if text == ZERO_WIDTH_SPACE => f.write_str(" zwsp=1")?,
                IbusOp::CommitText(text) => write!(f, " commit={}", Text(text))?,
                IbusOp::DeleteSurrounding(_, count) => write!(f, " del={count}")?,
                IbusOp::ForwardKey(keyval, _, _) => write!(f, " fwd={keyval:X}")?,
                IbusOp::PasteViaClipboard(text, shift_insert) => {
                    write!(f, " paste={} si={}", Text(text), u8::from(*shift_insert))?
                }
                IbusOp::Delay(ms) => write!(f, " wait={ms}")?,
                _ => {}
            }
        }
        if backspaces > 0 {
            write!(f, " bs={backspaces}")?;
        }
        Ok(())
    }
}
