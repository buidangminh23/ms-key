use std::env;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mskey_core::update::{
    GITHUB_LATEST_RELEASE_API, ReleaseAsset, ReleaseInfo, checksum_asset, expected_sha256_for,
    format_bytes_human, is_newer_version, parse_github_release_json, parse_sha256sums,
    preferred_cli_asset, preferred_linux_asset, preferred_macos_asset, preferred_windows_asset,
    sha256_file, verify_sha256_match,
};

use crate::args::match_value_opt;
use crate::help::topic_help;
use crate::io_util::{StagedFile, read_utf8_input, strip_bom, write_text_output};
use crate::self_replace::{replace_executable, replaceable_executable};

const VERSION_CHECK_LIMIT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Eq)]
enum UpdateTarget {
    App,
    Cli,
}

impl UpdateTarget {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "app" => Ok(Self::App),
            "cli" => Ok(Self::Cli),
            other => Err(format!("invalid --target '{other}' (expected: app, cli)")),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Cli => "cli",
        }
    }
}

pub fn run_update(args: &[String]) -> Result<ExitCode, String> {
    let mut check_only = false;
    let mut download = false;
    let mut apply = false;
    let mut force = false;
    let mut json_mode = false;
    let mut target: Option<UpdateTarget> = None;
    let mut to_dir: Option<PathBuf> = None;
    let mut manifest_path: Option<String> = None;
    let mut checksums_path: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        if let Some(val) = match_value_opt(args, &mut i, "--target")? {
            target = Some(UpdateTarget::parse(val)?);
            continue;
        }
        if let Some(val) = match_value_opt(args, &mut i, "--to-dir")? {
            to_dir = Some(PathBuf::from(val));
            continue;
        }
        if let Some(val) = match_value_opt(args, &mut i, "--manifest")? {
            manifest_path = Some(val.to_string());
            continue;
        }
        if let Some(val) = match_value_opt(args, &mut i, "--checksums")? {
            checksums_path = Some(val.to_string());
            continue;
        }
        match args[i].as_str() {
            "--help" | "-h" => {
                let text = topic_help("update").unwrap_or_default();
                write_text_output(None, text)?;
                return Ok(ExitCode::SUCCESS);
            }
            "--check" => {
                check_only = true;
                i += 1;
            }
            "--download" => {
                download = true;
                i += 1;
            }
            "--apply" | "--yes" => {
                apply = true;
                i += 1;
            }
            "--force" => {
                force = true;
                i += 1;
            }
            "--json" => {
                json_mode = true;
                i += 1;
            }
            other => return Err(format!("unknown argument '{other}' for update")),
        }
    }

    if check_only && (download || apply) {
        return Err("--check cannot be combined with --download or --apply".to_string());
    }
    if force && !apply {
        return Err("--force can only be used with --apply".to_string());
    }
    if apply && to_dir.is_some() {
        return Err(
            "--to-dir cannot be combined with --apply (the update is unpacked in a private temporary directory)"
                .to_string(),
        );
    }

    let resolved_target = target.unwrap_or(if apply {
        UpdateTarget::Cli
    } else {
        UpdateTarget::App
    });
    if apply && resolved_target != UpdateTarget::Cli {
        return Err("--apply is only supported with --target cli in mskey CLI (use --download for GUI installers)".to_string());
    }

    let current = env!("CARGO_PKG_VERSION");
    let info = fetch_release_info(manifest_path.as_deref())?;
    let newer = is_newer_version(current, &info.version);
    let selected = select_target_asset(&info.assets, resolved_target).cloned();
    let app_asset = select_target_asset(&info.assets, UpdateTarget::App).cloned();
    let cli_asset = select_target_asset(&info.assets, UpdateTarget::Cli).cloned();

    if !download && !apply {
        let out = format_check_output(
            current,
            &info,
            newer,
            resolved_target,
            app_asset.as_ref(),
            cli_asset.as_ref(),
            json_mode,
        )?;
        write_text_output(None, &out)?;
        return Ok(ExitCode::SUCCESS);
    }

    if apply && !newer && !force {
        write_text_output(None, &format_up_to_date(current, &info, json_mode)?)?;
        return Ok(ExitCode::SUCCESS);
    }
    let apply_target = if apply {
        Some(replaceable_executable()?)
    } else {
        None
    };

    let asset = selected.ok_or_else(|| {
        format!(
            "no matching {} release asset found for {}/{}",
            resolved_target.as_str(),
            env::consts::OS,
            env::consts::ARCH
        )
    })?;

    let allow_file = manifest_path.is_some() || checksums_path.is_some();
    let sums_text = load_checksums_text(&info.assets, checksums_path.as_deref(), allow_file)?;
    let sums = parse_sha256sums(&sums_text);
    if expected_sha256_for(&sums, &asset.name).is_none() {
        return Err(format!("missing SHA-256 entry for '{}' in checksums", asset.name));
    }

    let work_dir = if apply {
        Some(PrivateWorkDir::create()?)
    } else {
        None
    };
    let dest_dir = match &work_dir {
        Some(dir) => dir.path.clone(),
        None => {
            let dir = to_dir
                .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            fs::create_dir_all(&dir)
                .map_err(|e| format!("failed to create directory '{}': {e}", dir.display()))?;
            dir
        }
    };

    let file_name = asset
        .name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("mskey-update.bin");
    let pkg_path = dest_dir.join(file_name);
    let partial = StagedFile::beside(&pkg_path, "part");
    download_asset_url(&asset.download_url, partial.path(), allow_file)?;

    let actual_sha = sha256_file(partial.path())
        .map_err(|e| format!("failed to compute SHA-256: {e}"))?;
    if !verify_sha256_match(&sums, &asset.name, &actual_sha) {
        return Err(format!("SHA-256 verification failed for {}", asset.name));
    }
    partial
        .persist(&pkg_path)
        .map_err(|e| format!("failed to save '{}': {e}", pkg_path.display()))?;

    if let Some(exe_path) = apply_target {
        let wanted = (!force).then_some(info.version.as_str());
        install_cli_archive(&pkg_path, &dest_dir, &exe_path, wanted)?;
        drop(work_dir);
        if json_mode {
            let payload = serde_json::json!({
                "status": "applied",
                "current_version": current,
                "latest_version": info.version,
                "asset": asset.name,
                "sha256": actual_sha,
                "executable": exe_path.display().to_string(),
            });
            let pretty = serde_json::to_string_pretty(&payload)
                .map_err(|e| format!("failed to serialize JSON: {e}"))?;
            write_text_output(None, &format!("{pretty}\n"))?;
        } else {
            write_text_output(
                None,
                &format!(
                    "Updated CLI to v{} (SHA-256: {actual_sha})\nExecutable: {}\n",
                    info.version,
                    exe_path.display()
                ),
            )?;
        }
        return Ok(ExitCode::SUCCESS);
    }

    if json_mode {
        let payload = serde_json::json!({
            "status": "downloaded",
            "current_version": current,
            "latest_version": info.version,
            "target": resolved_target.as_str(),
            "asset": asset.name,
            "sha256": actual_sha,
            "path": pkg_path.display().to_string(),
        });
        let pretty = serde_json::to_string_pretty(&payload)
            .map_err(|e| format!("failed to serialize JSON: {e}"))?;
        write_text_output(None, &format!("{pretty}\n"))?;
    } else {
        write_text_output(
            None,
            &format!(
                "Downloaded {} ({})\nSHA-256 verified: {actual_sha}\n",
                pkg_path.display(),
                format_bytes_human(asset.size)
            ),
        )?;
    }
    Ok(ExitCode::SUCCESS)
}

fn select_target_asset(assets: &[ReleaseAsset], target: UpdateTarget) -> Option<&ReleaseAsset> {
    match target {
        UpdateTarget::Cli => preferred_cli_asset(assets, env::consts::OS, env::consts::ARCH),
        UpdateTarget::App => match env::consts::OS {
            "windows" => preferred_windows_asset(assets, env::consts::ARCH, false),
            "macos" => preferred_macos_asset(assets, false),
            _ => preferred_linux_asset(assets, env::consts::ARCH, false),
        },
    }
}

fn curl_bin() -> &'static str {
    if cfg!(windows) { "curl.exe" } else { "curl" }
}

fn local_file_url_path(url: &str, allow_file: bool) -> Option<PathBuf> {
    if !allow_file {
        return None;
    }
    let file_path = url.strip_prefix("file://")?;
    let clean = if cfg!(windows) {
        file_path.trim_start_matches('/')
    } else {
        file_path
    };
    Some(PathBuf::from(clean))
}

fn run_curl_https(
    url: &str,
    accept: Option<&str>,
    dest: Option<&Path>,
    max_time: &str,
) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err(format!("refusing non-HTTPS URL '{url}'"));
    }
    let mut cmd = Command::new(curl_bin());
    cmd.args(["-fsSL", "--proto", "=https", "--max-time", max_time]);
    if let Some(h) = accept {
        cmd.args(["-H", h]);
    }
    cmd.args(["-H", concat!("User-Agent: mskey-cli/", env!("CARGO_PKG_VERSION"))]);
    if let Some(path) = dest {
        let s = path.to_string_lossy().to_string();
        cmd.args(["-o", &s]);
    }
    cmd.arg(url);
    let out = cmd
        .output()
        .map_err(|e| format!("failed to execute {}: {e}", curl_bin()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("HTTPS request failed with status {}", out.status)
        } else {
            format!("HTTPS request failed: {err}")
        });
    }
    Ok(out.stdout)
}

fn fetch_url_bytes(url: &str, accept: Option<&str>, allow_file: bool) -> Result<Vec<u8>, String> {
    if let Some(path) = local_file_url_path(url, allow_file) {
        return fs::read(&path)
            .map_err(|e| format!("failed to read local URL '{}': {e}", path.display()));
    }
    run_curl_https(url, accept, None, "20")
}

fn download_asset_url(url: &str, dest: &Path, allow_file: bool) -> Result<(), String> {
    if let Some(path) = local_file_url_path(url, allow_file) {
        fs::copy(&path, dest)
            .map_err(|e| format!("failed to copy '{}': {e}", path.display()))?;
        return Ok(());
    }
    let _ = run_curl_https(url, None, Some(dest), "180")?;
    Ok(())
}

fn fetch_release_info(manifest_path: Option<&str>) -> Result<ReleaseInfo, String> {
    let raw = if let Some(path) = manifest_path {
        read_utf8_input(Some(path))?
    } else {
        let bytes = fetch_url_bytes(
            GITHUB_LATEST_RELEASE_API,
            Some("Accept: application/vnd.github+json"),
            false,
        )?;
        String::from_utf8(bytes).map_err(|_| "release manifest is not valid UTF-8".to_string())?
    };
    parse_github_release_json(strip_bom(&raw))
        .ok_or_else(|| "failed to parse GitHub release JSON".to_string())
}

fn load_checksums_text(
    assets: &[ReleaseAsset],
    checksums_path: Option<&str>,
    allow_file: bool,
) -> Result<String, String> {
    if let Some(path) = checksums_path {
        let raw = read_utf8_input(Some(path))?;
        return Ok(strip_bom(&raw).to_string());
    }
    let asset = checksum_asset(assets)
        .ok_or_else(|| "release does not include a SHA256SUMS asset".to_string())?;
    let bytes = fetch_url_bytes(&asset.download_url, None, allow_file)?;
    String::from_utf8(bytes).map_err(|_| "checksum file is not valid UTF-8".to_string())
}

struct PrivateWorkDir {
    path: PathBuf,
}

impl PrivateWorkDir {
    fn create() -> Result<Self, String> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Self::create_at(env::temp_dir().join(format!(
            "mskey-cli-update-{}-{stamp:x}",
            std::process::id()
        )))
    }

    fn create_at(path: PathBuf) -> Result<Self, String> {
        #[cfg(unix)]
        let created = {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&path)
        };
        #[cfg(not(unix))]
        let created = fs::create_dir(&path);
        created.map_err(|e| {
            format!(
                "failed to create private update directory '{}': {e}",
                path.display()
            )
        })?;
        Ok(Self { path })
    }
}

impl Drop for PrivateWorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn archive_root_binary(unpack_dir: &Path, bin_name: &str) -> Result<PathBuf, String> {
    let path = unpack_dir.join(bin_name);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_file() => Ok(path),
        _ => Err(format!(
            "'{bin_name}' not found at the top level of the extracted archive"
        )),
    }
}

fn powershell_quote(raw: &str) -> String {
    let mut quoted = String::with_capacity(raw.len() + 2);
    quoted.push('\'');
    for ch in raw.chars() {
        if matches!(ch, '\'' | '\u{2018}'..='\u{201B}') {
            quoted.push(ch);
        }
        quoted.push(ch);
    }
    quoted.push('\'');
    quoted
}

fn check_new_binary(path: &Path, wanted: Option<&str>) -> Result<(), String> {
    let reported = output_within(Command::new(path).arg("--version"), VERSION_CHECK_LIMIT)?;
    check_reported_version(&reported, wanted)
}

fn output_within(command: &mut Command, limit: Duration) -> Result<String, String> {
    let does_not_run = |e: io::Error| format!("the downloaded CLI does not run on this computer: {e}");
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(does_not_run)?;
    let Some(status) = wait_within(&mut child, limit).map_err(does_not_run)? else {
        return Err("the downloaded CLI did not answer --version in time".to_string());
    };
    if !status.success() {
        return Err(format!(
            "the downloaded CLI does not run on this computer ({status})"
        ));
    }
    let mut reported = Vec::new();
    if let Some(mut stdout) = child.stdout.take() {
        stdout.read_to_end(&mut reported).map_err(does_not_run)?;
    }
    Ok(String::from_utf8_lossy(&reported).into_owned())
}

fn wait_within(child: &mut Child, limit: Duration) -> io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            child.kill()?;
            child.wait()?;
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn check_reported_version(reported: &str, wanted: Option<&str>) -> Result<(), String> {
    let version = reported
        .trim()
        .strip_prefix("mskey ")
        .ok_or("the downloaded file is not the mskey CLI")?;
    match wanted.map(|wanted| wanted.trim_start_matches(['v', 'V'])) {
        Some(wanted) if wanted != version => Err(format!(
            "the downloaded CLI reports version {version} instead of {wanted}; use --force to install it anyway"
        )),
        _ => Ok(()),
    }
}

fn install_cli_archive(
    pkg_path: &Path,
    work_dir: &Path,
    exe: &Path,
    wanted: Option<&str>,
) -> Result<(), String> {
    let unpack_dir = work_dir.join("unpacked");
    fs::create_dir(&unpack_dir)
        .map_err(|e| format!("failed to create unpack directory: {e}"))?;

    let lower = pkg_path.to_string_lossy().to_ascii_lowercase();
    if lower.ends_with(".zip") && cfg!(windows) {
        let ps = format!(
            "Expand-Archive -LiteralPath {} -DestinationPath {} -Force",
            powershell_quote(&pkg_path.to_string_lossy()),
            powershell_quote(&unpack_dir.to_string_lossy()),
        );
        let out = Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &ps])
            .env_remove("PSModulePath")
            .output()
            .map_err(|e| format!("failed to run PowerShell Expand-Archive: {e}"))?;
        if !out.status.success() {
            return Err("failed to extract Windows zip archive".to_string());
        }
    } else {
        let out = Command::new("tar")
            .args([
                "-xzf",
                &pkg_path.to_string_lossy(),
                "-C",
                &unpack_dir.to_string_lossy(),
            ])
            .output()
            .map_err(|e| format!("failed to run tar: {e}"))?;
        if !out.status.success() {
            return Err("failed to extract archive with tar".to_string());
        }
    }

    let bin_name = if cfg!(windows) { "mskey.exe" } else { "mskey" };
    let new_bin = archive_root_binary(&unpack_dir, bin_name)?;
    replace_executable(&new_bin, exe, |staged| check_new_binary(staged, wanted))
}

fn format_up_to_date(
    current: &str,
    info: &ReleaseInfo,
    json_mode: bool,
) -> Result<String, String> {
    if json_mode {
        let payload = serde_json::json!({
            "status": "up_to_date",
            "current_version": current,
            "latest_version": info.version,
        });
        let pretty = serde_json::to_string_pretty(&payload)
            .map_err(|e| format!("failed to serialize JSON: {e}"))?;
        return Ok(format!("{pretty}\n"));
    }
    Ok(format!(
        "mskey {current} is already up to date (latest release: {}); use --force to install that release anyway\n",
        info.version
    ))
}

fn format_check_output(
    current: &str,
    info: &ReleaseInfo,
    newer: bool,
    target: UpdateTarget,
    app_asset: Option<&ReleaseAsset>,
    cli_asset: Option<&ReleaseAsset>,
    json_mode: bool,
) -> Result<String, String> {
    if json_mode {
        let report = serde_json::json!({
            "current_version": current,
            "latest_version": info.version,
            "tag_name": info.tag_name,
            "update_available": newer,
            "target": target.as_str(),
            "release_url": info.html_url,
            "app_asset": app_asset.map(|a| serde_json::json!({
                "name": a.name,
                "url": a.download_url,
                "size": a.size,
            })),
            "cli_asset": cli_asset.map(|a| serde_json::json!({
                "name": a.name,
                "url": a.download_url,
                "size": a.size,
            })),
        });
        let pretty = serde_json::to_string_pretty(&report)
            .map_err(|e| format!("failed to serialize JSON: {e}"))?;
        return Ok(format!("{pretty}\n"));
    }

    let mut out = format!(
        "Current version: {current}\nLatest version:  {}\nStatus:          {}\nRelease URL:     {}\n",
        info.version,
        if newer { "update available" } else { "up to date" },
        info.html_url,
    );
    if let Some(a) = app_asset {
        out.push_str(&format!("App package:     {} ({})\n", a.name, format_bytes_human(a.size)));
    }
    if let Some(c) = cli_asset {
        out.push_str(&format!("CLI package:     {} ({})\n", c.name, format_bytes_human(c.size)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_path(name: &str) -> PathBuf {
        let path = env::temp_dir().join(format!("mskey_update_unit_{}_{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        path
    }

    #[test]
    fn private_work_dir_is_fresh_and_never_adopts_an_existing_directory() {
        let existing = scratch_path("existing");
        fs::create_dir_all(&existing).expect("create existing dir");
        let keep = existing.join("keep.txt");
        fs::write(&keep, "user data").expect("write user file");

        assert!(PrivateWorkDir::create_at(existing.clone()).is_err());
        assert_eq!(fs::read_to_string(&keep).expect("user file survives"), "user data");
        fs::remove_dir_all(&existing).expect("remove existing dir");

        let created = PrivateWorkDir::create().expect("create private dir");
        let path = created.path.clone();
        let name = path.file_name().and_then(|s| s.to_str()).expect("dir name");
        let prefix = format!("mskey-cli-update-{}-", std::process::id());
        assert!(name.starts_with(&prefix) && name.len() > prefix.len(), "{name}");
        assert!(path.is_dir());
        assert!(fs::read_dir(&path).expect("list private dir").next().is_none());
        assert!(PrivateWorkDir::create_at(path.clone()).is_err());
        assert!(path.is_dir());
        fs::write(path.join("package.bin"), "bytes").expect("write into private dir");
        drop(created);
        assert!(!path.exists());
    }

    #[test]
    fn the_new_binary_must_report_the_release_version() {
        assert_eq!(check_reported_version("mskey 9.9.9\r\n", Some("9.9.9")), Ok(()));
        assert_eq!(check_reported_version("mskey 9.9.9\n", Some("v9.9.9")), Ok(()));
        assert!(check_reported_version("mskey 9.9.8\n", Some("9.9.9")).is_err());
        assert_eq!(check_reported_version("mskey 9.9.8\n", None), Ok(()));
        assert!(check_reported_version("curl 8.0\n", None).is_err());
    }

    #[test]
    fn a_new_binary_that_never_exits_is_stopped() {
        let mut hanging = if cfg!(windows) {
            let mut command = Command::new("ping");
            command.args(["-n", "60", "127.0.0.1"]);
            command
        } else {
            let mut command = Command::new("sleep");
            command.arg("60");
            command
        };
        let started = Instant::now();
        let refused = output_within(&mut hanging, Duration::from_millis(200));
        assert!(refused.is_err_and(|err| err.contains("did not answer --version")));
        assert!(started.elapsed() < Duration::from_secs(30));

        let mut answering = if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.args(["/C", "echo mskey 9.9.9"]);
            command
        } else {
            let mut command = Command::new("echo");
            command.arg("mskey 9.9.9");
            command
        };
        let reported = output_within(&mut answering, VERSION_CHECK_LIMIT).expect("run echo");
        assert_eq!(check_reported_version(&reported, Some("9.9.9")), Ok(()));
    }

    #[test]
    fn powershell_paths_escape_every_single_quote_form() {
        assert_eq!(powershell_quote("C:\\a b"), "'C:\\a b'");
        assert_eq!(powershell_quote("O'Neil\u{2019}s"), "'O''Neil\u{2019}\u{2019}s'");
    }

    #[test]
    fn update_binary_is_taken_only_from_the_archive_root() {
        let unpacked = scratch_path("unpacked");
        let nested = unpacked.join("payload").join("bin");
        fs::create_dir_all(&nested).expect("create nested dir");
        fs::write(nested.join("mskey"), "nested").expect("write nested file");
        assert!(archive_root_binary(&unpacked, "mskey").is_err());

        fs::create_dir(unpacked.join("mskey.exe")).expect("create decoy dir");
        assert!(archive_root_binary(&unpacked, "mskey.exe").is_err());

        fs::write(unpacked.join("mskey"), "root").expect("write root file");
        let found = archive_root_binary(&unpacked, "mskey").expect("root binary");
        assert_eq!(found, unpacked.join("mskey"));
        assert_eq!(fs::read_to_string(found).expect("read root binary"), "root");
        fs::remove_dir_all(&unpacked).expect("remove scratch dir");
    }
}
