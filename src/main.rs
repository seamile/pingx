mod cli;
mod config;
mod geoip;
mod happy_eyeballs;
mod helper;
mod ordering;
mod pinger;
mod probe;
mod session;
mod traceroute;
mod tui;
mod utils;
#[cfg(windows)]
mod windivert;

use clap::CommandFactory;
use cli::{Command, GeoAction, Invocation, OutputMode};
use session::Session;

#[tokio::main]
async fn main() {
    let raw_args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    match helper::run_internal(&raw_args[1..]).await {
        Ok(Some(code)) => std::process::exit(code),
        Ok(None) => {}
        Err(error) => {
            eprintln!("pingx: {error:#}");
            std::process::exit(1);
        }
    }
    if raw_args.len() == 1 {
        let _ = Invocation::command().print_help();
        return;
    }
    let invocation = Invocation::try_parse_from(raw_args).unwrap_or_else(|error| error.exit());
    #[cfg(target_os = "macos")]
    if let Some(Command::Helper(command)) = &invocation.command {
        let args = match command.action {
            cli::HelperAction::Install => vec!["install"],
            cli::HelperAction::Status => vec!["status"],
            cli::HelperAction::Uninstall => vec!["uninstall"],
        };
        let args = args
            .iter()
            .map(std::ffi::OsString::from)
            .collect::<Vec<_>>();
        if let Err(error) = helper::run_command(&args).await {
            eprintln!("pingx: {error:#}");
            std::process::exit(1);
        }
        return;
    }
    let bare_config = matches!(
        invocation.command,
        Some(Command::Config(cli::ConfigCommand { action: None, .. }))
    );
    let config = if bare_config {
        config::ConfigManager::open_editor()
    } else {
        config::ConfigManager::new()
    };
    let mut manager = match config {
        Ok(manager) => manager,
        Err(error) => {
            eprintln!("pingx: Failed to read configuration: {error:#}");
            std::process::exit(1);
        }
    };
    manager.config.warn_unknown_keys();
    match invocation.command {
        None => run_probe(invocation.ping.to_cli(&manager.config)).await,
        Some(Command::Traceroute(args)) => {
            run_probe(args.to_cli(&manager.config)).await;
        }
        Some(Command::Geo(args)) => match args.action {
            Some(GeoAction::Fetch(fetch)) => {
                configure_interface(fetch.interface.as_deref());
                let mut geo_manager = match geoip::GeoIpManager::new() {
                    Ok(manager) => manager,
                    Err(error) => {
                        eprintln!("pingx: Failed to initialize GeoIP: {error}");
                        std::process::exit(1);
                    }
                };
                if let Err(error) = geo_manager.fetch_geo_databases().await {
                    eprintln!("pingx: GeoIP fetch failed: {error}");
                    std::process::exit(1);
                }
            }
            None => {
                if args.targets.is_empty() {
                    eprintln!("pingx: geo requires at least one target");
                    std::process::exit(2);
                }
                run_probe(args.to_cli(&manager.config)).await;
            }
        },
        Some(Command::Config(command)) => match command.action {
            Some(action) => {
                if let Err(error) = run_config_command(&mut manager, action) {
                    eprintln!("pingx: {error:#}");
                    std::process::exit(2);
                }
            }
            None => {
                let override_output = command.output.or(invocation.ping.output);
                let output = override_output
                    .or(manager.config.output)
                    .unwrap_or_default();
                let tui_available = interactive_terminal()
                    && std::env::var_os("TERM").is_none_or(|term| term != "dumb");
                if output == cli::OutputMode::Tui && tui_available {
                    finish_tui(tui::run_config(manager, override_output).await);
                } else {
                    print!("{}", manager.display_all());
                }
            }
        },
        #[cfg(target_os = "macos")]
        Some(Command::Helper(_)) => {
            unreachable!("helper commands are handled before configuration")
        }
    }
}

fn run_config_command(
    manager: &mut config::ConfigManager,
    action: cli::ConfigAction,
) -> anyhow::Result<()> {
    match action {
        cli::ConfigAction::Set { key, value } => {
            manager.update_value(&key, Some(&value))?;
            println!("updated {key}");
        }
        cli::ConfigAction::Del { key } => {
            let was_set = manager.update_value(&key, None)?;
            if was_set {
                println!("deleted {key}");
            } else {
                println!("{key} has no explicit value");
            }
        }
        cli::ConfigAction::Ls => print!("{}", manager.display_all()),
        cli::ConfigAction::Get { key } => println!("{}", manager.display_one(&key)?),
    }
    Ok(())
}

fn configure_interface(interface: Option<&str>) {
    #[cfg(windows)]
    if interface.is_some() {
        eprintln!("pingx: interface binding (-I) is not supported on Windows");
        std::process::exit(1);
    }
    #[cfg(not(windows))]
    if let Some(iface) = interface
        && utils::get_interface_ips(iface).is_empty()
    {
        eprintln!(
            "pingx: interface '{}' has no usable non-loopback address",
            iface
        );
        std::process::exit(1);
    }
    utils::set_bind_interface(interface.map(str::to_owned));
}

async fn run_probe(mut args: cli::Cli) {
    let (output_mode, fallback_reason) = resolve_output_mode(
        args.output.unwrap_or_default(),
        OutputContext {
            fetch_geo: args.fetch_geo,
            quiet_ping: args.quiet && !args.traceroute && !args.geo,
            interactive_terminal: interactive_terminal(),
        },
    );
    if let Some(reason) = fallback_reason {
        eprintln!("pingx: TUI output is unavailable for {reason}; falling back to text output");
    }
    args.output = Some(output_mode);
    let tui_enabled = output_mode == cli::OutputMode::Tui;
    configure_interface(args.interface.as_deref());
    #[cfg(target_os = "linux")]
    if tui_enabled {
        if let Ok(value) = std::env::var("PINGX_RESUME_PING") {
            finish_tui(tui::resume_ping(args, &value).await);
            return;
        }
        if let Ok(value) = std::env::var("PINGX_RESUME_TRACE") {
            finish_tui(tui::resume_trace(args, &value).await);
            return;
        }
    }
    if args.traceroute {
        if let Err(error) = args.trace_target() {
            eprintln!("pingx: {error}");
            std::process::exit(2);
        }
        if tui_enabled {
            let via_helper = match helper::prepare_tui_trace(&args).await {
                Ok(value) => value,
                Err(error) => {
                    eprintln!("pingx: {error:#}");
                    std::process::exit(1);
                }
            };
            if !via_helper && let Err(error) = utils::check_and_acquire_privileges(&args).await {
                eprintln!("pingx: {error}");
                std::process::exit(1);
            }
            let base_cli = args.clone();
            let session = match traceroute::TraceLauncher::new(args).spawn() {
                Ok(session) => session,
                Err(error) => {
                    eprintln!("pingx: {error:#}");
                    std::process::exit(1);
                }
            };
            finish_tui(tui::run_trace(base_cli, session).await);
            return;
        }
        match helper::run_if_needed(&args).await {
            Ok(Some(code)) => std::process::exit(code),
            Ok(None) => {}
            Err(error) => {
                eprintln!("pingx: {error:#}");
                std::process::exit(1);
            }
        }
        if let Err(error) = utils::check_and_acquire_privileges(&args).await {
            eprintln!("pingx: {error}");
            std::process::exit(1);
        }
        if let Err(error) = traceroute::TraceSession::new(args).run().await {
            eprintln!("pingx: {error}");
            std::process::exit(1);
        }
        return;
    }
    if args.geo {
        let geo_manager = match geoip::GeoIpManager::new() {
            Ok(manager) => manager,
            Err(error) => {
                eprintln!("pingx: Failed to initialize GeoIP: {error}");
                std::process::exit(1);
            }
        };
        if let Err(error) = geo_manager.ensure_databases_exist() {
            eprintln!("pingx: GeoIP setup failed: {error}");
            std::process::exit(1);
        }
        if tui_enabled {
            let lookup = tui::resolve_geoip_targets(geo_manager, tui::geo_targets(&args)).await;
            for error in lookup.errors {
                eprintln!("{error}");
            }
            if !lookup.targets.is_empty() {
                finish_tui(tui::run_geoip(args, lookup.targets).await);
            }
            return;
        }
        let mut records = Vec::new();
        for target in &args.targets {
            match utils::resolve_host(target, utils::IpVersion::Any).await {
                Ok(ips) => records.extend(ips.into_iter().filter_map(|ip| geo_manager.lookup(ip))),
                Err(error) => eprintln!("pingx: Failed to resolve {target}: {error}"),
            }
        }
        if !records.is_empty() {
            if output_mode == cli::OutputMode::Json {
                if let Err(error) = write_geo_json(&records, &args.targets) {
                    eprintln!("pingx: {error:#}");
                    std::process::exit(1);
                }
            } else {
                geoip::print_geo_table(&records);
            }
        }
        return;
    }
    if tui_enabled {
        let via_helper = match helper::prepare_tui_ping(&args).await {
            Ok(value) => value,
            Err(error) => {
                eprintln!("pingx: {error:#}");
                std::process::exit(1);
            }
        };
        if !via_helper && let Err(error) = utils::check_and_acquire_privileges(&args).await {
            eprintln!("pingx: {error}");
            std::process::exit(1);
        }
        finish_tui(Session::new(args).run_tui().await);
        return;
    }
    match helper::run_if_needed(&args).await {
        Ok(Some(code)) => std::process::exit(code),
        Ok(None) => {}
        Err(error) => {
            eprintln!("pingx: {error:#}");
            std::process::exit(1);
        }
    }
    if let Err(error) = utils::check_and_acquire_privileges(&args).await {
        eprintln!("pingx: {error}");
        std::process::exit(1);
    }
    if let Err(error) = Session::new(args).run().await {
        eprintln!("pingx: {error}");
        std::process::exit(1);
    }
}

#[derive(Clone, Copy)]
struct OutputContext {
    fetch_geo: bool,
    quiet_ping: bool,
    interactive_terminal: bool,
}

fn interactive_terminal() -> bool {
    use std::io::IsTerminal;

    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

fn finish_tui(result: anyhow::Result<bool>) {
    match result {
        Ok(true) => std::process::exit(130),
        Ok(false) => {}
        Err(error) => {
            eprintln!("pingx: {error:#}");
            std::process::exit(1);
        }
    }
}

fn write_geo_json(
    records: &[geoip::GeoRecord],
    targets: &[String],
) -> anyhow::Result<Option<std::path::PathBuf>> {
    if records.is_empty() {
        return Ok(None);
    }
    let output = if records.len() == 1 {
        serde_json::to_string_pretty(&records[0])?
    } else {
        serde_json::to_string_pretty(records)?
    };
    let path = session::automatic_json_path(session::JsonOutputKind::GeoIp, targets);
    session::write_json_file(&path, output.as_bytes())?;
    Ok(Some(path))
}

#[cfg(test)]
fn select_theme(
    cli_theme: Option<crate::cli::ThemeName>,
    config_theme: crate::cli::ThemeName,
) -> crate::cli::ThemeName {
    cli_theme.unwrap_or(config_theme)
}

#[cfg(test)]
fn select_output_mode(cli_output: Option<OutputMode>, config_output: OutputMode) -> OutputMode {
    cli_output.unwrap_or(config_output)
}

fn resolve_output_mode(
    requested: OutputMode,
    context: OutputContext,
) -> (OutputMode, Option<&'static str>) {
    if requested != OutputMode::Tui || context.fetch_geo {
        return (requested, None);
    }
    let reason = if !context.interactive_terminal {
        Some("a non-interactive terminal")
    } else if context.quiet_ping {
        Some("quiet Ping mode")
    } else {
        None
    };
    match reason {
        Some(reason) => (OutputMode::Text, Some(reason)),
        None => (requested, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::ThemeName;

    fn context() -> OutputContext {
        OutputContext {
            fetch_geo: false,
            quiet_ping: false,
            interactive_terminal: true,
        }
    }

    #[test]
    fn explicit_theme_overrides_config_even_for_default() {
        assert_eq!(select_theme(None, ThemeName::Nord), ThemeName::Nord);
        assert_eq!(
            select_theme(Some(ThemeName::Default), ThemeName::Nord),
            ThemeName::Default
        );
    }

    #[test]
    fn interactive_modes_remain_unchanged() {
        for mode in [OutputMode::Tui, OutputMode::Text, OutputMode::Json] {
            assert_eq!(resolve_output_mode(mode, context()), (mode, None));
        }
    }

    #[test]
    fn command_line_output_overrides_configuration() {
        assert_eq!(
            select_output_mode(Some(OutputMode::Json), OutputMode::Text),
            OutputMode::Json
        );
        assert_eq!(select_output_mode(None, OutputMode::Text), OutputMode::Text);
    }

    #[test]
    fn tui_falls_back_to_text_when_unavailable() {
        let mut cases = Vec::new();
        cases.push((
            OutputContext {
                interactive_terminal: false,
                ..context()
            },
            "a non-interactive terminal",
        ));
        cases.push((
            OutputContext {
                quiet_ping: true,
                ..context()
            },
            "quiet Ping mode",
        ));
        for (case, reason) in cases {
            assert_eq!(
                resolve_output_mode(OutputMode::Tui, case),
                (OutputMode::Text, Some(reason))
            );
        }
    }

    #[test]
    fn fetch_geo_keeps_the_requested_mode_without_a_fallback_notice() {
        let context = OutputContext {
            fetch_geo: true,
            interactive_terminal: false,
            ..context()
        };
        assert_eq!(
            resolve_output_mode(OutputMode::Tui, context),
            (OutputMode::Tui, None)
        );
    }

    fn geo_record(ip: &str, country: &str) -> geoip::GeoRecord {
        geoip::GeoRecord {
            ip: ip.parse().unwrap(),
            country: country.to_string(),
            region: "region".to_string(),
            city: "city".to_string(),
            latitude: 1.0,
            longitude: 2.0,
        }
    }

    #[test]
    fn geo_json_uses_object_and_array_shapes() {
        let single_target = vec![format!("geo-single-{}", std::process::id())];
        let single = geo_record("192.0.2.1", "AA");
        let single_path = write_geo_json(std::slice::from_ref(&single), &single_target)
            .unwrap()
            .unwrap();
        let single_value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&single_path).unwrap()).unwrap();
        assert!(single_value.is_object());
        assert_eq!(single_value["ip"], "192.0.2.1");

        let multi_targets = vec![
            format!("geo-multi-a-{}", std::process::id()),
            format!("geo-multi-b-{}", std::process::id()),
        ];
        let records = vec![
            geo_record("192.0.2.1", "AA"),
            geo_record("198.51.100.1", "BB"),
        ];
        let multi_path = write_geo_json(&records, &multi_targets).unwrap().unwrap();
        let multi_value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&multi_path).unwrap()).unwrap();
        assert_eq!(multi_value.as_array().unwrap().len(), 2);

        std::fs::remove_file(single_path).unwrap();
        std::fs::remove_file(multi_path).unwrap();
    }

    #[test]
    fn geo_json_without_records_creates_no_file() {
        let targets = vec![format!("geo-empty-{}", std::process::id())];
        let path = session::automatic_json_path(session::JsonOutputKind::GeoIp, &targets);
        let _ = std::fs::remove_file(&path);
        assert!(write_geo_json(&[], &targets).unwrap().is_none());
        assert!(!path.exists());
    }
}
