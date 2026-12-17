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

use clap::{CommandFactory, Parser};
use cli::{Cli, OutputMode, ThemeName};
use session::Session;

#[tokio::main]
async fn main() {
    let raw_args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if raw_args.get(1).and_then(|arg| arg.to_str()) == Some("helper") {
        if let Err(error) = helper::run_command(&raw_args[2..]).await {
            eprintln!("pingx: {error:#}");
            std::process::exit(1);
        }
        return;
    }

    match helper::run_internal(&raw_args[1..]).await {
        Ok(Some(code)) => std::process::exit(code),
        Ok(None) => {}
        Err(error) => {
            eprintln!("pingx: {error:#}");
            std::process::exit(1);
        }
    }

    if raw_args.len() == 1 {
        let _ = Cli::command().print_help();
        return;
    }

    let mut args = Cli::parse_from(raw_args);

    let config = match config::ConfigManager::new() {
        Ok(manager) => manager.config,
        Err(error) => {
            eprintln!("pingx: Failed to read configuration: {error:#}");
            std::process::exit(1);
        }
    };
    let interactive_terminal = std::io::IsTerminal::is_terminal(&std::io::stdin())
        && std::io::IsTerminal::is_terminal(&std::io::stdout());
    let requested_output = select_output_mode(args.output, config.output);
    args.theme = Some(select_theme(args.theme, config.theme));
    args.background = Some(config.background);
    let (output_mode, fallback_reason) = resolve_output_mode(
        requested_output,
        OutputContext {
            fetch_geo: args.fetch_geo,
            quiet_ping: args.quiet && !args.traceroute && !args.geo,
            interactive_terminal,
        },
    );
    if let Some(reason) = fallback_reason {
        eprintln!("pingx: TUI output is unavailable for {reason}; falling back to text output");
    }
    args.output = Some(output_mode);
    let tui_enabled = output_mode == OutputMode::Tui;

    #[cfg(windows)]
    if args.interface.is_some() {
        eprintln!("pingx: interface binding (-I) is not supported on Windows");
        std::process::exit(1);
    }

    #[cfg(not(windows))]
    if let Some(iface) = args.interface.as_deref()
        && utils::get_interface_ips(iface).is_empty()
    {
        eprintln!(
            "pingx: interface '{}' has no usable non-loopback address",
            iface
        );
        std::process::exit(1);
    }
    utils::set_bind_interface(args.interface.clone());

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
            eprintln!("pingx: {}", error);
            std::process::exit(2);
        }
        if tui_enabled {
            let via_helper = match helper::prepare_tui_trace(&args).await {
                Ok(via_helper) => via_helper,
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
        if let Err(e) = utils::check_and_acquire_privileges(&args).await {
            eprintln!("pingx: {}", e);
            std::process::exit(1);
        }
        let session = traceroute::TraceSession::new(args);
        if let Err(error) = session.run().await {
            eprintln!("pingx: {error}");
            std::process::exit(1);
        }
        return;
    }

    // GeoIP Fetch
    if args.fetch_geo {
        let mut geo_manager = match geoip::GeoIpManager::new() {
            Ok(m) => m,
            Err(e) => {
                eprintln!("pingx: Failed to initialize GeoIP: {}", e);
                std::process::exit(1);
            }
        };

        if let Err(e) = geo_manager.fetch_geo_databases().await {
            eprintln!("pingx: GeoIP fetch failed: {}", e);
            std::process::exit(1);
        }
        return;
    }

    // GeoIP Mode
    if args.geo {
        let mut geo_manager = match geoip::GeoIpManager::new() {
            Ok(m) => m,
            Err(e) => {
                eprintln!("pingx: Failed to initialize GeoIP: {}", e);
                std::process::exit(1);
            }
        };

        if let Err(e) = geo_manager.ensure_databases_exist().await {
            eprintln!("pingx: GeoIP setup failed: {}", e);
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
            if output_mode == OutputMode::Json {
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
            Ok(via_helper) => via_helper,
            Err(error) => {
                eprintln!("pingx: {error:#}");
                std::process::exit(1);
            }
        };
        if !via_helper && let Err(e) = utils::check_and_acquire_privileges(&args).await {
            eprintln!("pingx: {}", e);
            std::process::exit(1);
        }
        let session = Session::new(args);
        finish_tui(session.run_tui().await);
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

    if let Err(e) = utils::check_and_acquire_privileges(&args).await {
        eprintln!("pingx: {}", e);
        std::process::exit(1);
    }

    let session = Session::new(args);
    if let Err(error) = session.run().await {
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

fn select_theme(cli_theme: Option<ThemeName>, config_theme: ThemeName) -> ThemeName {
    cli_theme.unwrap_or(config_theme)
}

fn select_output_mode(cli_output: Option<OutputMode>, config_output: OutputMode) -> OutputMode {
    cli_output.unwrap_or(config_output)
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
