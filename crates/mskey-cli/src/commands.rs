use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use mskey_core::{
    CaseTransform, Config, ConfigLock, ConvertEncoding, MacroEntry, convert_with_encoding,
    converter::normalize_nfd_to_nfc, detect_convert_encoding, dict, syllable,
};
use serde_json::{Map, Value};

use crate::app_state::running_app_warning;
use crate::args::{
    FromEncoding, encoding_label, match_value_opt, parse_case_transform, parse_from_encoding,
    parse_to_encoding,
};
use crate::help::topic_help;
use crate::io_util::{
    ByteFallback, DecodedInput, read_encoding_input, read_utf8_input, replace_file_atomically,
    strip_bom, write_text_output,
};

const CONFIG_LOCK_WAIT: Duration = Duration::from_secs(5);

struct WordCheckResult {
    word: String,
    valid: bool,
    in_dict: bool,
    valid_syllable: bool,
}

pub fn run_convert(args: &[String]) -> Result<ExitCode, String> {
    let mut from = FromEncoding::Auto;
    let mut to = ConvertEncoding::Unicode;
    let mut case_mode = CaseTransform::None;
    let mut in_path: Option<String> = None;
    let mut out_path: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        if let Some(val) = match_value_opt(args, &mut i, "--from")? {
            from = parse_from_encoding(val)?;
            continue;
        }
        if let Some(val) = match_value_opt(args, &mut i, "--to")? {
            to = parse_to_encoding(val)?;
            continue;
        }
        if let Some(val) = match_value_opt(args, &mut i, "--case")? {
            case_mode = parse_case_transform(val)?;
            continue;
        }
        if let Some(val) = match_value_opt(args, &mut i, "--in")? {
            in_path = Some(val.to_string());
            continue;
        }
        if let Some(val) = match_value_opt(args, &mut i, "--out")? {
            out_path = Some(val.to_string());
            continue;
        }
        let arg = &args[i];
        if arg == "--help" || arg == "-h" {
            return print_subcommand_help("convert");
        }
        return Err(format!("unexpected argument '{arg}' for convert"));
    }

    let fallback = match from {
        FromEncoding::Auto => ByteFallback::SingleByteUnlessDamagedUtf8,
        FromEncoding::Fixed(ConvertEncoding::Tcvn3 | ConvertEncoding::VniWindows) => {
            ByteFallback::SingleByte
        }
        FromEncoding::Fixed(_) => ByteFallback::Reject,
    };
    let input = read_encoding_input(in_path.as_deref(), fallback)?;
    let source = match from {
        FromEncoding::Auto => detect_source(&input),
        FromEncoding::Fixed(enc) => enc,
    };
    let output = convert_with_encoding(&input.text, source, to, case_mode);
    write_text_output(out_path.as_deref(), &output)?;
    Ok(ExitCode::SUCCESS)
}

fn detect_source(input: &DecodedInput) -> ConvertEncoding {
    if input.single_byte {
        let letters: String = input
            .text
            .chars()
            .map(|ch| if ch > '\u{FF}' { ' ' } else { ch })
            .collect();
        return detect_convert_encoding(&letters);
    }
    detect_convert_encoding(strip_bom(&input.text))
}

pub fn run_detect(args: &[String]) -> Result<ExitCode, String> {
    let mut in_path: Option<String> = None;
    let mut json_mode = false;

    let mut i = 0;
    while i < args.len() {
        if let Some(val) = match_value_opt(args, &mut i, "--in")? {
            in_path = Some(val.to_string());
            continue;
        }
        let arg = &args[i];
        match arg.as_str() {
            "--help" | "-h" => return print_subcommand_help("detect"),
            "--json" => {
                json_mode = true;
                i += 1;
            }
            _ => return Err(format!("unexpected argument '{arg}' for detect")),
        }
    }

    let input = read_encoding_input(
        in_path.as_deref(),
        ByteFallback::SingleByteUnlessDamagedUtf8,
    )?;
    let label = encoding_label(detect_source(&input));
    let output = if json_mode {
        serde_json::to_string(&serde_json::json!({ "encoding": label }))
            .map_err(|err| format!("failed to format JSON: {err}"))?
    } else {
        label.to_string()
    };
    write_text_output(None, &format!("{output}\n"))?;
    Ok(ExitCode::SUCCESS)
}

pub fn run_check(args: &[String]) -> Result<ExitCode, String> {
    let mut in_path: Option<String> = None;
    let mut allow_fjwz = false;
    let mut json_mode = false;
    let mut positional_only = false;
    let mut word_args = Vec::new();

    let mut i = 0;
    while i < args.len() {
        if !positional_only {
            if let Some(val) = match_value_opt(args, &mut i, "--in")? {
                in_path = Some(val.to_string());
                continue;
            }
            let arg = &args[i];
            match arg.as_str() {
                "--help" | "-h" => return print_subcommand_help("check"),
                "--allow-fjwz" => {
                    allow_fjwz = true;
                    i += 1;
                    continue;
                }
                "--json" => {
                    json_mode = true;
                    i += 1;
                    continue;
                }
                "--" => {
                    positional_only = true;
                    i += 1;
                    continue;
                }
                _ if arg.starts_with('-') && arg != "-" => {
                    return Err(format!("unknown flag '{arg}' for check"));
                }
                _ => {}
            }
        }
        word_args.push(args[i].clone());
        i += 1;
    }

    if in_path.is_some() && !word_args.is_empty() {
        return Err("cannot specify both positional words and --in".to_string());
    }
    if in_path.is_none() && word_args.is_empty() {
        return Err("missing <WORD> or --in PATH for check".to_string());
    }

    let tokens = collect_check_tokens(in_path.as_deref(), &word_args)?;
    let results: Vec<WordCheckResult> = tokens
        .iter()
        .map(|word| check_word(word, allow_fjwz))
        .collect();
    let all_valid = results.iter().all(|r| r.valid);
    let report = format_check_report(&results, all_valid, allow_fjwz, json_mode)?;
    write_text_output(None, &report)?;
    Ok(if all_valid {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

pub fn run_import_evkey(args: &[String]) -> Result<ExitCode, String> {
    let mut tree_path: Option<String> = None;
    let mut out_path: Option<String> = None;
    let mut positional_only = false;

    let mut i = 0;
    while i < args.len() {
        if !positional_only {
            if let Some(val) = match_value_opt(args, &mut i, "--out")? {
                out_path = Some(val.to_string());
                continue;
            }
            let arg = &args[i];
            match arg.as_str() {
                "--help" | "-h" => return print_subcommand_help("import-evkey"),
                "--" => {
                    positional_only = true;
                    i += 1;
                    continue;
                }
                _ if arg.starts_with('-') && arg != "-" => {
                    return Err(format!("unknown flag '{arg}' for import-evkey"));
                }
                _ => {}
            }
        }
        if tree_path.is_some() {
            return Err(format!(
                "unexpected extra argument '{}' for import-evkey",
                args[i]
            ));
        }
        tree_path = Some(args[i].clone());
        i += 1;
    }

    let Some(path) = tree_path else {
        return Err("missing <TREE_PATH> for import-evkey".to_string());
    };
    let raw = read_utf8_input(Some(&path))?;
    let config = Config::import_evkey_tree(strip_bom(&raw));
    let json = config
        .to_json_pretty()
        .map_err(|err| format!("failed to serialize config: {err}"))?;
    write_text_output(out_path.as_deref(), &format!("{json}\n"))?;
    Ok(ExitCode::SUCCESS)
}

pub fn run_macros(args: &[String]) -> Result<ExitCode, String> {
    let Some(sub) = args.first() else {
        return Err("missing macros subcommand (expected: export, import)".to_string());
    };
    match sub.as_str() {
        "--help" | "-h" | "help" => print_subcommand_help("macros"),
        "export" => run_macros_export(&args[1..]),
        "import" => run_macros_import(&args[1..]),
        other => Err(format!(
            "unknown macros subcommand '{other}' (expected: export, import)"
        )),
    }
}

fn run_macros_export(args: &[String]) -> Result<ExitCode, String> {
    let mut config_path: Option<String> = None;
    let mut out_path: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        if let Some(val) = match_value_opt(args, &mut i, "--config")? {
            config_path = Some(val.to_string());
            continue;
        }
        if let Some(val) = match_value_opt(args, &mut i, "--out")? {
            out_path = Some(val.to_string());
            continue;
        }
        let arg = &args[i];
        if arg == "--help" || arg == "-h" {
            return print_subcommand_help("macros");
        }
        return Err(format!("unexpected argument '{arg}' for macros export"));
    }

    let Some(cfg_path) = config_path else {
        return Err("missing --config PATH for macros export".to_string());
    };
    let config = load_config(&cfg_path)?;
    let text = config.format_macro_text();
    write_text_output(out_path.as_deref(), &text)?;
    Ok(ExitCode::SUCCESS)
}

fn run_macros_import(args: &[String]) -> Result<ExitCode, String> {
    let mut config_path: Option<String> = None;
    let mut file_path: Option<String> = None;
    let mut replace = false;
    let mut allow_empty = false;

    let mut i = 0;
    while i < args.len() {
        if let Some(val) = match_value_opt(args, &mut i, "--config")? {
            config_path = Some(val.to_string());
            continue;
        }
        if let Some(val) = match_value_opt(args, &mut i, "--file")? {
            file_path = Some(val.to_string());
            continue;
        }
        let arg = &args[i];
        match arg.as_str() {
            "--help" | "-h" => return print_subcommand_help("macros"),
            "--replace" => {
                replace = true;
                i += 1;
            }
            "--allow-empty" => {
                allow_empty = true;
                i += 1;
            }
            _ => return Err(format!("unexpected argument '{arg}' for macros import")),
        }
    }

    if allow_empty && !replace {
        return Err("--allow-empty can only be used with --replace".to_string());
    }
    let Some(cfg_path) = config_path else {
        return Err("missing --config PATH for macros import".to_string());
    };
    if cfg_path == "-" {
        return Err("--config cannot be '-' for macros import".to_string());
    }
    parse_config(&cfg_path, &read_utf8_input(Some(&cfg_path))?)?;
    let raw_macros = read_utf8_input(file_path.as_deref())?;
    let imported = Config::parse_macro_text(strip_bom(&raw_macros));
    let clear = allow_empty && has_no_macro_lines(&raw_macros);
    if imported.is_empty() && !clear {
        let hint = if replace && !allow_empty {
            "; to remove every macro, import an empty file with --replace --allow-empty"
        } else {
            ""
        };
        return Err(format!(
            "no macros found in the input (expected 'shortcut:expansion' lines); '{cfg_path}' was left unchanged{hint}"
        ));
    }
    {
        let _lock = ConfigLock::acquire_within(Path::new(&cfg_path), CONFIG_LOCK_WAIT);
        let raw_config = read_utf8_input(Some(&cfg_path))?;
        let updated = config_with_macros(&raw_config, &imported, replace)
            .map_err(|err| format!("failed to update config '{cfg_path}': {err}"))?;
        replace_file_atomically(Path::new(&cfg_path), &updated)?;
    }
    let summary = if imported.is_empty() {
        format!("Removed all macros from {cfg_path}\n")
    } else {
        format!("Imported {} macro(s) into {cfg_path}\n", imported.len())
    };
    write_text_output(None, &summary)?;
    if let Some(warning) = running_app_warning(Path::new(&cfg_path)) {
        let _ = writeln!(std::io::stderr().lock(), "warning: {warning}");
    }
    Ok(ExitCode::SUCCESS)
}

fn has_no_macro_lines(raw: &str) -> bool {
    strip_bom(raw)
        .lines()
        .map(str::trim)
        .all(|line| line.is_empty() || line.starts_with(['#', ';']))
}

fn collect_check_tokens(in_path: Option<&str>, word_args: &[String]) -> Result<Vec<String>, String> {
    if let Some(path) = in_path {
        let raw = read_utf8_input(Some(path))?;
        return Ok(strip_bom(&raw)
            .split_whitespace()
            .map(str::to_string)
            .collect());
    }
    let tokens: Vec<String> = word_args
        .iter()
        .flat_map(|item| item.split_whitespace().map(str::to_string))
        .collect();
    if tokens.is_empty() {
        return Err("no words provided for check".to_string());
    }
    Ok(tokens)
}

fn check_word(word: &str, allow_fjwz: bool) -> WordCheckResult {
    let composed = normalize_nfd_to_nfc(word);
    let in_dict = dict::is_vietnamese_word(&composed, allow_fjwz);
    let chars: Vec<char> = composed.chars().collect();
    let valid_syllable = syllable::parse_syllable(&chars, allow_fjwz)
        .is_some_and(|parsed| syllable::is_valid_complete_syllable(&parsed, allow_fjwz));
    WordCheckResult {
        word: word.to_string(),
        valid: in_dict || valid_syllable,
        in_dict,
        valid_syllable,
    }
}

fn format_check_report(
    results: &[WordCheckResult],
    all_valid: bool,
    allow_fjwz: bool,
    json_mode: bool,
) -> Result<String, String> {
    if json_mode {
        let entries: Vec<Value> = results
            .iter()
            .map(|r| {
                serde_json::json!({
                    "word": r.word,
                    "valid": r.valid,
                    "in_dict": r.in_dict,
                    "valid_syllable": r.valid_syllable,
                })
            })
            .collect();
        let report = serde_json::json!({
            "valid": all_valid,
            "allow_fjwz": allow_fjwz,
            "results": entries,
        });
        let pretty = serde_json::to_string_pretty(&report)
            .map_err(|err| format!("failed to format JSON: {err}"))?;
        return Ok(format!("{pretty}\n"));
    }

    let mut out = String::new();
    for r in results {
        let status = if r.valid { "valid" } else { "invalid" };
        let _ = writeln!(
            out,
            "{}: {status} (dict={}, syllable={})",
            r.word, r.in_dict, r.valid_syllable
        );
    }
    Ok(out)
}

fn load_config(path: &str) -> Result<Config, String> {
    let raw = read_utf8_input(Some(path))?;
    parse_config(path, &raw)
}

fn parse_config(path: &str, raw: &str) -> Result<Config, String> {
    let Some((config, lossy)) = Config::load_json(raw) else {
        let reason = Config::from_json_str(strip_bom(raw))
            .err()
            .map_or_else(|| "expected a JSON object".to_string(), |err| err.to_string());
        return Err(format!("failed to parse config '{path}': {reason}"));
    };
    if lossy {
        let _ = writeln!(
            std::io::stderr().lock(),
            "warning: some values in config '{path}' are not supported by this version and were ignored"
        );
    }
    Ok(config)
}

fn config_with_macros(
    raw_config: &str,
    imported: &[MacroEntry],
    replace: bool,
) -> Result<String, serde_json::Error> {
    let mut fields: Map<String, Value> = serde_json::from_str(strip_bom(raw_config))?;
    let mut macros = match fields.remove("macros") {
        Some(Value::Array(items)) if !replace => items,
        _ => Vec::new(),
    };
    for entry in imported {
        let key = MacroEntry::key(&entry.shortcut);
        let existing = macros.iter_mut().filter_map(Value::as_object_mut).find(|item| {
            item.get("shortcut")
                .and_then(Value::as_str)
                .is_some_and(|shortcut| MacroEntry::key(shortcut) == key)
        });
        if let Some(item) = existing.filter(|_| !replace) {
            item.insert("expansion".to_string(), entry.expansion.as_str().into());
            item.insert("enabled".to_string(), entry.enabled.into());
        } else {
            macros.push(serde_json::to_value(entry)?);
        }
    }
    fields.insert("macros".to_string(), Value::Array(macros));
    serde_json::to_string_pretty(&fields).map(|json| format!("{json}\n"))
}

fn print_subcommand_help(topic: &str) -> Result<ExitCode, String> {
    let text = topic_help(topic).unwrap_or_default();
    write_text_output(None, text)?;
    Ok(ExitCode::SUCCESS)
}
