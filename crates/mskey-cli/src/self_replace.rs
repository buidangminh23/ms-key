use std::env;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::io_util::StagedFile;

pub fn replaceable_executable() -> Result<PathBuf, String> {
    let exe = env::current_exe()
        .map_err(|e| format!("failed to locate current executable: {e}"))?;
    let exe = if cfg!(unix) {
        fs::canonicalize(&exe)
            .map_err(|e| format!("failed to resolve '{}': {e}", exe.display()))?
    } else {
        exe
    };
    refuse_homebrew(&exe)?;
    if cfg!(windows) {
        refuse_scoop(&exe)?;
    }
    if cfg!(target_os = "linux") {
        refuse_system_package(&exe, package_query)?;
    }
    Ok(exe)
}

fn refuse_homebrew(exe: &Path) -> Result<(), String> {
    if exe.components().any(|part| part.as_os_str() == "Cellar") {
        return Err(format!(
            "'{}' was installed by Homebrew; run 'brew upgrade mskey-cli' instead",
            exe.display()
        ));
    }
    Ok(())
}

fn refuse_scoop(exe: &Path) -> Result<(), String> {
    let resolved = fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    let Some(app) = scoop_app(&resolved) else {
        return Ok(());
    };
    Err(format!(
        "'{}' was installed by Scoop; run 'scoop update {app}' instead",
        exe.display()
    ))
}

fn scoop_app(exe: &Path) -> Option<String> {
    let is_named = |dir: &Path, name: &str| {
        dir.file_name().is_some_and(|found| found.eq_ignore_ascii_case(name))
    };
    exe.ancestors().skip(1).find_map(|version_dir| {
        let app_dir = version_dir.parent()?;
        let apps_dir = app_dir.parent()?;
        let has_record = ["scoop-install.json", "install.json"]
            .iter()
            .any(|name| version_dir.join(name).is_file());
        let in_scoop_root = apps_dir.parent().is_some_and(|root| is_named(root, "scoop"));
        (is_named(apps_dir, "apps") && (has_record || in_scoop_root))
            .then(|| app_dir.file_name().map(|name| name.to_string_lossy().into_owned()))
            .flatten()
    })
}

fn refuse_system_package(
    exe: &Path,
    query: impl Fn(&str, &[&str], &Path) -> Option<String>,
) -> Result<(), String> {
    let refuse = |package: &str, advice: String| {
        Err(format!(
            "'{}' belongs to the system package '{package}'; {advice} instead",
            exe.display()
        ))
    };
    if let Some(owner) = query("pacman", &["-Qqo", "--"], exe)
        && let Some(package) = owner.split_whitespace().next()
    {
        return refuse(
            package,
            "update packaging/aur in your copy of the repository and run 'makepkg -si' there (or upgrade it with your AUR helper)".to_string(),
        );
    }
    if let Some(owner) = query("dpkg-query", &["-S", "--"], exe)
        && let Some(package) = dpkg_owner(&owner)
    {
        return refuse(package, format!("upgrade '{package}' with your package manager"));
    }
    if let Some(owner) = query("rpm", &["-qf", "--queryformat", "%{NAME}\\n", "--"], exe)
        && let Some(package) = owner.split_whitespace().next()
    {
        return refuse(package, format!("upgrade '{package}' with your package manager"));
    }
    Ok(())
}

fn dpkg_owner(output: &str) -> Option<&str> {
    let owners = output
        .lines()
        .find(|line| !line.starts_with("diversion "))?
        .split_once(": ")?
        .0;
    owners.split([',', ':']).next().map(str::trim)
}

fn package_query(program: &str, args: &[&str], exe: &Path) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .arg(exe)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn remove_previous_executable() {
    if cfg!(windows)
        && let Ok(exe) = env::current_exe()
    {
        let _ = fs::remove_file(previous_executable(&exe));
    }
}

fn previous_executable(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

pub fn replace_executable(
    new_bin: &Path,
    exe: &Path,
    check: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let staged = StagedFile::beside(exe, "new");
    stage_copy(new_bin, staged.path())
        .map_err(|e| format!("failed to copy new executable: {e}"))?;
    check(staged.path())?;
    if cfg!(windows) {
        return swap_in(exe, &previous_executable(exe), || staged.persist(exe));
    }
    staged
        .persist(exe)
        .map_err(|e| format!("failed to replace executable: {e}"))
}

fn swap_in(
    exe: &Path,
    previous: &Path,
    install: impl FnOnce() -> io::Result<()>,
) -> Result<(), String> {
    match fs::remove_file(previous) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            return Err(format!("failed to remove '{}': {e}", previous.display()));
        }
        _ => {}
    }
    fs::rename(exe, previous).map_err(|e| format!("failed to stage existing executable: {e}"))?;
    install().map_err(|e| match fs::rename(previous, exe) {
        Ok(()) => format!("failed to install updated executable: {e}"),
        Err(undo) => format!(
            "failed to install updated executable: {e}; restoring it failed too ({undo}), rename '{}' back to '{}'",
            previous.display(),
            exe.display()
        ),
    })
}

fn stage_copy(source: &Path, staged: &Path) -> io::Result<()> {
    fs::copy(source, staged)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(staged, fs::Permissions::from_mode(0o755))?;
    }
    File::options().write(true).open(staged)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homebrew_installs_are_left_to_homebrew() {
        for path in [
            "/opt/homebrew/Cellar/mskey-cli/0.2.24/bin/mskey",
            "/home/linuxbrew/.linuxbrew/Cellar/mskey-cli/0.2.24/bin/mskey",
        ] {
            let err = refuse_homebrew(Path::new(path)).expect_err("homebrew path");
            assert!(err.contains("brew upgrade mskey-cli"), "{err}");
        }
        assert!(refuse_homebrew(Path::new("/usr/local/bin/mskey")).is_ok());
    }

    #[test]
    fn scoop_installs_are_left_to_scoop() {
        let dir = env::temp_dir().join(format!("mskey_scoop_{}", std::process::id()));
        let exe_in = |root: &str| {
            let cli = dir.join(root).join("apps").join("mskey").join("0.2.24").join("cli");
            fs::create_dir_all(&cli).expect("create app dir");
            let exe = cli.join("mskey.exe");
            fs::write(&exe, "cli").expect("write executable");
            exe
        };
        let default_root = exe_in("Scoop");
        let custom_root = exe_in("tools");
        for record in ["scoop-install.json", "install.json"] {
            assert_eq!(refuse_scoop(&custom_root), Ok(()));
            let marker = dir.join("tools").join("apps").join("mskey").join("0.2.24").join(record);
            fs::write(&marker, "{}").expect("write install record");
            for exe in [&default_root, &custom_root] {
                let err = refuse_scoop(exe).expect_err("scoop path");
                assert!(err.contains("run 'scoop update mskey'"), "{err}");
            }
            fs::remove_file(&marker).expect("remove install record");
        }
        fs::remove_dir_all(&dir).expect("remove scratch dir");
        assert_eq!(refuse_scoop(Path::new("/tools/mskey/mskey.exe")), Ok(()));
    }

    #[test]
    fn system_packages_are_left_to_their_package_manager() {
        let exe = Path::new("/usr/bin/mskey");
        let refused = |manager: &str, answer: &str| {
            refuse_system_package(exe, |program, _, path| {
                assert_eq!(path, exe);
                (program == manager).then(|| answer.to_string())
            })
            .expect_err("packaged path")
        };
        let aur = refused("pacman", "mskey\n");
        assert!(aur.contains("package 'mskey'") && aur.contains("makepkg -si"), "{aur}");
        for answer in [
            "mskey: /usr/bin/mskey\n",
            "mskey:amd64: /usr/bin/mskey\n",
            "mskey, other: /usr/bin/mskey\n",
            "diversion by dash from: /usr/bin/mskey\nmskey: /usr/bin/mskey\n",
        ] {
            let deb = refused("dpkg-query", answer);
            assert!(deb.contains("upgrade 'mskey' with your package manager"), "{deb}");
        }
        let rpm = refused("rpm", "mskey\n");
        assert!(rpm.contains("upgrade 'mskey' with your package manager"), "{rpm}");
        assert_eq!(refuse_system_package(exe, |_, _, _| None), Ok(()));
    }

    #[test]
    fn a_failed_copy_keeps_the_installed_executable() {
        let dir = env::temp_dir().join(format!("mskey_self_replace_{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create scratch dir");
        let exe = dir.join("mskey.exe");
        let new_bin = dir.join("download").join("mskey.exe");
        fs::write(&exe, "old").expect("write executable");

        assert!(replace_executable(&new_bin, &exe, |_| Ok(())).is_err());
        assert_eq!(fs::read_to_string(&exe).expect("read executable"), "old");
        assert_eq!(fs::read_dir(&dir).expect("list dir").count(), 1);

        fs::create_dir_all(dir.join("download")).expect("create download dir");
        fs::write(&new_bin, "new").expect("write new executable");
        let refused = replace_executable(&new_bin, &exe, |staged| {
            assert_eq!(fs::read_to_string(staged).expect("read staged"), "new");
            Err("does not run".to_string())
        });
        assert_eq!(refused, Err("does not run".to_string()));
        assert_eq!(fs::read_to_string(&exe).expect("read executable"), "old");
        assert_eq!(fs::read_dir(&dir).expect("list dir").count(), 2);
        replace_executable(&new_bin, &exe, |_| Ok(())).expect("replace executable");
        assert_eq!(fs::read_to_string(&exe).expect("read executable"), "new");
        if cfg!(windows) {
            let previous = previous_executable(&exe);
            assert_eq!(fs::read_to_string(previous).expect("read previous"), "old");
        }
        fs::remove_dir_all(&dir).expect("remove scratch dir");
    }

    #[test]
    fn a_failed_install_puts_the_old_executable_back() {
        let dir = env::temp_dir().join(format!("mskey_swap_in_{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create scratch dir");
        let exe = dir.join("mskey.exe");
        let previous = previous_executable(&exe);
        fs::write(&exe, "old").expect("write executable");
        fs::write(&previous, "older").expect("write previous executable");

        let failed = swap_in(&exe, &previous, || {
            assert!(!exe.exists());
            Err(io::Error::other("blocked"))
        });
        assert_eq!(
            failed,
            Err("failed to install updated executable: blocked".to_string())
        );
        assert_eq!(fs::read_to_string(&exe).expect("read executable"), "old");
        assert!(!previous.exists());
        fs::remove_dir_all(&dir).expect("remove scratch dir");
    }
}
