use std::process::ExitCode;

use mskey_linux::config_store::{current_exe_path, render_ibus_component_xml};

#[cfg(target_os = "linux")]
fn run_platform(args: &[String]) -> i32 {
    use mskey_linux::config_store::{
        LoginTask, ensure_ibus_daemon_running, load_config, login_task, sync_autostart_from_config,
    };
    if let Some(pos) = args.iter().position(|a| a == "--trace") {
        let action = args.get(pos + 1).map(|s| s.as_str());
        return mskey_linux::trace_store::run_trace_command(action);
    }
    if args.iter().any(|a| a == "--ibus") {
        sync_autostart_from_config();
        return mskey_linux::ibus_dbus::run_ibus_service();
    }
    if args.iter().any(|a| a == "--autostart") {
        sync_autostart_from_config();
        ensure_ibus_daemon_running();
        return match login_task(&load_config()) {
            LoginTask::OpenSettings => mskey_linux::settings_run::run_setup_ui(None),
            LoginTask::AnnounceUpdate => {
                mskey_linux::linux_extra::announce_new_release_at_login();
                0
            }
            LoginTask::Nothing => 0,
        };
    }
    if args.iter().any(|a| a == "--convert") {
        return mskey_linux::settings_run::run_converter_only();
    }
    if let Some(pos) = args.iter().position(|a| a == "--render-settings") {
        let Some(dir) = args.get(pos + 1) else {
            eprintln!("mskey-linux: --render-settings needs a folder");
            return 2;
        };
        return match mskey_linux::settings_shot::render_all(std::path::Path::new(dir)) {
            Ok(count) => {
                println!("rendered={count}");
                0
            }
            Err(err) => {
                eprintln!("mskey-linux: {err}");
                1
            }
        };
    }
    if let Some(pos) = args.iter().position(|a| a == "--verify-smoke") {
        let out = args.get(pos + 1).map(|s| s.as_str()).unwrap_or("smoke_linux.txt");
        return mskey_linux::settings_run::run_setup_ui(Some(out));
    }
    sync_autostart_from_config();
    mskey_linux::settings_run::run_setup_ui(None)
}

#[cfg(not(target_os = "linux"))]
fn run_platform(_args: &[String]) -> i32 {
    eprintln!("mskey-linux runtime is supported only on Linux targets");
    1
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--print-xml") {
        let exe = current_exe_path()
            .and_then(|p| p.to_str().map(|s| s.to_string()))
            .unwrap_or_else(|| "/usr/local/bin/mskey-linux".to_string());
        print!("{}", render_ibus_component_xml(&exe, &exe));
        return ExitCode::SUCCESS;
    }
    let code = run_platform(&args);
    ExitCode::from(code.clamp(0, 255) as u8)
}
