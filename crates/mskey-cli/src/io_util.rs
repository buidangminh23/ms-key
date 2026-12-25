use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const WINDOWS_1252_HIGH: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
    '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ByteFallback {
    Reject,
    SingleByte,
    SingleByteUnlessDamagedUtf8,
}

#[derive(Debug)]
pub struct DecodedInput {
    pub text: String,
    pub single_byte: bool,
}

pub fn read_utf8_input(path: Option<&str>) -> Result<String, String> {
    read_encoding_input(path, ByteFallback::Reject).map(|input| input.text)
}

pub fn read_encoding_input(
    path: Option<&str>,
    fallback: ByteFallback,
) -> Result<DecodedInput, String> {
    let (bytes, name) = match path {
        None | Some("-") => {
            let mut buf = Vec::new();
            io::stdin()
                .lock()
                .read_to_end(&mut buf)
                .map_err(|err| format!("failed to read stdin: {err}"))?;
            (buf, "stdin".to_string())
        }
        Some(p) => (
            fs::read(p).map_err(|err| format!("failed to read '{p}': {err}"))?,
            format!("'{p}'"),
        ),
    };
    decode_input(bytes, fallback).map_err(|err| format!("failed to read {name}: {err}"))
}

fn decode_input(bytes: Vec<u8>, fallback: ByteFallback) -> Result<DecodedInput, String> {
    if let Some(body) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(body, u16::from_le_bytes);
    }
    if let Some(body) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(body, u16::from_be_bytes);
    }
    let (bytes, utf8_error) = match String::from_utf8(bytes) {
        Ok(text) => {
            return Ok(DecodedInput {
                text,
                single_byte: false,
            });
        }
        Err(err) => (err.as_bytes().to_vec(), err.utf8_error()),
    };
    if fallback == ByteFallback::Reject {
        return Err(format!("input is not valid UTF-8: {utf8_error}"));
    }
    if bytes.contains(&0) {
        return Err(
            "input contains NUL bytes, so it is UTF-16 without a byte order mark or a binary file; save it as UTF-8 first"
                .to_string(),
        );
    }
    if fallback == ByteFallback::SingleByteUnlessDamagedUtf8 && looks_like_damaged_utf8(&bytes) {
        return Err(format!(
            "input looks like UTF-8 with damaged bytes ({utf8_error}); repair it, or pass --from tcvn3 or --from vni to convert if it really uses that encoding"
        ));
    }
    Ok(DecodedInput {
        text: bytes.into_iter().map(windows_1252_char).collect(),
        single_byte: true,
    })
}

fn decode_utf16(body: &[u8], unit: fn([u8; 2]) -> u16) -> Result<DecodedInput, String> {
    let (pairs, rest) = body.as_chunks::<2>();
    if !rest.is_empty() {
        return Err("input is not valid UTF-16: odd number of bytes".to_string());
    }
    let units: Vec<u16> = pairs.iter().map(|pair| unit(*pair)).collect();
    let text =
        String::from_utf16(&units).map_err(|err| format!("input is not valid UTF-16: {err}"))?;
    if text.contains('\0') {
        return Err("input contains NUL characters; save it as UTF-8 first".to_string());
    }
    Ok(DecodedInput {
        text,
        single_byte: false,
    })
}

fn windows_1252_char(byte: u8) -> char {
    match byte {
        0x80..=0x9F => WINDOWS_1252_HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

fn looks_like_damaged_utf8(bytes: &[u8]) -> bool {
    let is_legacy_punctuation =
        |byte: u8| matches!(byte, 0x82 | 0x84 | 0x85 | 0x8B | 0x91..=0x97 | 0x9B | 0xA0);
    let mut utf8_chars = 0usize;
    let mut invalid_runs = 0usize;
    for chunk in bytes.utf8_chunks() {
        let mut previous = None;
        for ch in chunk.valid().chars() {
            if matches!(ch, '\u{1EA0}'..='\u{1EF9}') {
                return true;
            }
            let mut buf = [0u8; 4];
            let encoded = ch.encode_utf8(&mut buf).as_bytes();
            let has_legacy_reading = encoded[1..].iter().all(|byte| is_legacy_punctuation(*byte));
            let is_vni_mark = matches!(previous, Some('A' | 'E' | 'O'));
            let has_unused_legacy_lead = matches!(encoded[0], 0xC3 | 0xC4) && !is_vni_mark;
            utf8_chars += usize::from(!has_legacy_reading || has_unused_legacy_lead);
            previous = Some(ch);
        }
        invalid_runs += usize::from(!chunk.invalid().is_empty());
    }
    utf8_chars > 0 && utf8_chars >= invalid_runs
}

pub fn write_text_output(path: Option<&str>, content: &str) -> Result<(), String> {
    match path {
        None | Some("-") => {
            let mut stdout = io::stdout().lock();
            stdout
                .write_all(content.as_bytes())
                .and_then(|()| stdout.flush())
                .map_err(|err| format!("failed to write stdout: {err}"))
        }
        Some(p) => {
            fs::write(p, content.as_bytes()).map_err(|err| format!("failed to write '{p}': {err}"))
        }
    }
}

pub fn replace_file_atomically(path: &Path, content: &str) -> Result<(), String> {
    let describe = |err: io::Error| format!("failed to write '{}': {err}", path.display());
    let target = fs::canonicalize(path).map_err(describe)?;
    let permissions = fs::metadata(&target).map_err(describe)?.permissions();
    if permissions.readonly() {
        return Err(format!("failed to write '{}': file is read-only", path.display()));
    }
    let staged = StagedFile::beside(&target, "tmp");
    let write = || -> io::Result<()> {
        let mut file = File::create(staged.path())?;
        file.set_permissions(permissions)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()
    };
    write().map_err(describe)?;
    staged.persist(&target).map_err(describe)
}

pub struct StagedFile {
    path: PathBuf,
}

impl StagedFile {
    pub fn beside(target: &Path, suffix: &str) -> Self {
        let mut path = target.as_os_str().to_owned();
        path.push(format!(".{}.{suffix}", std::process::id()));
        Self {
            path: PathBuf::from(path),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn persist(self, target: &Path) -> io::Result<()> {
        fs::rename(&self.path, target)
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn strip_bom(input: &str) -> &str {
    input.strip_prefix('\u{FEFF}').unwrap_or(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTO: ByteFallback = ByteFallback::SingleByteUnlessDamagedUtf8;

    fn decode(bytes: &[u8], fallback: ByteFallback) -> Result<DecodedInput, String> {
        decode_input(bytes.to_vec(), fallback)
    }

    #[test]
    fn utf16_with_a_byte_order_mark_is_decoded() {
        let units: Vec<u16> = "Tiếng 😀".encode_utf16().collect();
        let mut little = vec![0xFF, 0xFE];
        little.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
        let mut big = vec![0xFE, 0xFF];
        big.extend(units.iter().flat_map(|unit| unit.to_be_bytes()));
        for bytes in [&little, &big] {
            let decoded = decode(bytes, ByteFallback::Reject).expect("decode utf-16");
            assert_eq!(decoded.text, "Tiếng 😀");
            assert!(!decoded.single_byte);
        }
        assert!(decode(&little[..little.len() - 1], AUTO).is_err());
        assert!(decode(&[0xFF, 0xFE, 0x00, 0xD8], AUTO).is_err());
        assert!(decode(&[0xFF, 0xFE, 0x00, 0x00, b'a', 0, 0, 0], AUTO).is_err());
        assert!(decode(&little[2..], ByteFallback::SingleByte).is_err());
    }

    #[test]
    fn legacy_text_with_smart_punctuation_is_not_mistaken_for_utf8() {
        let quoted = decode(b"\x93th\xD5\x94", AUTO).expect("legacy text");
        assert_eq!(quoted.text, "\u{201C}th\u{D5}\u{201D}");
        assert!(quoted.single_byte);
        assert!(decode(b"Vi\xD6t\x85 th\xD5\xA0", AUTO).is_ok());

        let mut damaged = "Tiếng Việt ".as_bytes().to_vec();
        damaged.push(0xFF);
        assert!(decode(&damaged, AUTO).is_err());
        assert!(decode(b"caf\xC3\xA9 \xFF", AUTO).is_err());
        let mostly_stray = b"\x93Ti\xE1\xBA\xBFng Vi\xE1\xBB\x87t\x94 \x96 ok";
        assert!(decode(mostly_stray, AUTO).is_err());
        for text in ["và là đi ", "và ", "đi ", "Ông ", "CÔNG "] {
            let mut damaged = text.as_bytes().to_vec();
            damaged.push(0xFF);
            assert!(decode(&damaged, AUTO).is_err(), "{text}");
        }
        for legacy in [
            &b"\x93CHO\xC3\x94"[..],
            b"\x93CHE\xC1 \xD1O\xC4\x94",
            b"th\xD5\x85 k\xD5\x85 v\xB5",
        ] {
            assert!(decode(legacy, AUTO).is_ok(), "{legacy:X?}");
        }
        assert!(decode(&damaged, ByteFallback::SingleByte).is_ok());
        assert!(decode(b"Vi\xD6t", ByteFallback::Reject).is_err());
    }

    #[test]
    fn replacing_a_file_leaves_no_staged_copy() {
        let dir = std::env::temp_dir().join(format!("mskey_io_util_{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create scratch dir");
        let path = dir.join("config.json");
        assert!(replace_file_atomically(&path, "x").is_err());
        fs::write(&path, "old").expect("write old file");
        replace_file_atomically(&path, "new").expect("replace file");
        assert_eq!(fs::read_to_string(&path).expect("read file"), "new");
        assert_eq!(fs::read_dir(&dir).expect("list dir").count(), 1);

        let writable = fs::metadata(&path).expect("read metadata").permissions();
        let mut locked = writable.clone();
        locked.set_readonly(true);
        fs::set_permissions(&path, locked).expect("lock file");
        let refused = replace_file_atomically(&path, "newer").expect_err("read-only file");
        assert!(refused.contains("read-only"), "{refused}");
        assert_eq!(fs::read_to_string(&path).expect("read file"), "new");
        assert_eq!(fs::read_dir(&dir).expect("list dir").count(), 1);
        fs::set_permissions(&path, writable).expect("unlock file");
        fs::remove_dir_all(&dir).expect("remove scratch dir");
    }
}
