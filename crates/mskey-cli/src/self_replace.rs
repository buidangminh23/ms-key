use std::env;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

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
