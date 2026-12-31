use clap::{Args, Parser, Subcommand, ValueEnum};
use std::time::Duration;

pub use crate::probe::{Protocol, ProtocolMode, TargetSpec};

pub const DEFAULT_PING_SIZE: usize = 56;
pub const DEFAULT_TRACEROUTE_MAX_HOPS: u8 = 32;

#[derive(Parser, Debug, Clone)]
#[command(
    author,
    version,
    about = "A versatile network diagnostic tool to replace system ping/ping6.",
    long_about = None,
    disable_version_flag = true,
    subcommand_precedence_over_arg = true,
    subcommand_negates_reqs = true,
    arg(
        clap::Arg::new("version")
            .short('v')
            .long("version")
            .action(clap::ArgAction::Version)
            .help("Print version")
    )
)]
pub struct Invocation {
    #[command(flatten)]
    pub ping: PingArgs,
    #[command(subcommand)]
    pub command: Option<Command>,
}

impl Invocation {
    pub fn try_parse_from<I, T>(args: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        let invocation = <Self as Parser>::try_parse_from(args)?;
        let config_output_only = matches!(invocation.command, Some(Command::Config(_))) && {
            let mut ping = invocation.ping.clone();
            ping.output = None;
            ping == PingArgs::default()
        };
        if invocation.command.is_some()
            && invocation.ping != PingArgs::default()
            && !config_output_only
        {
            return Err(clap::Error::raw(
                clap::error::ErrorKind::ArgumentConflict,
                "Ping options and targets cannot precede a subcommand. Place its options after the subcommand.",
            ));
        }
        if let Some(Command::Geo(geo)) = &invocation.command
            && geo.action.is_some()
            && (!geo.targets.is_empty()
                || geo.output.is_some()
                || geo.theme.is_some()
                || geo.interface.is_some())
        {
            return Err(clap::Error::raw(
                clap::error::ErrorKind::ArgumentConflict,
                "Geo lookup options and targets cannot precede fetch. Use 'geo fetch -I IFACE' for downloads.",
            ));
        }
        Ok(invocation)
    }
}

#[derive(Subcommand, Debug, Clone)]
pub enum Command {
    #[command(
        name = "traceroute",
        short_flag = 'r',
        about = "Trace the route to one target"
    )]
    Traceroute(TracerouteArgs),
    #[command(
        name = "geo",
        short_flag = 'g',
        about = "Look up locations or fetch GeoIP databases",
        subcommand_negates_reqs = true,
        subcommand_precedence_over_arg = true
    )]
    Geo(GeoArgs),
    /// Open settings or read and edit configuration without starting probes.
    Config(ConfigCommand),
    #[cfg(target_os = "macos")]
    /// Manage the macOS privileged helper.
    Helper(HelperCommand),
}

#[derive(Args, Debug, Clone, Default, PartialEq)]
pub struct PingArgs {
    /// Targets to probe or look up.
    #[arg(value_name = "TARGET", required = true, num_args = 1..)]
    pub targets: Vec<String>,
    /// Send N probes per resolved address (text/JSON).
    #[arg(
        short = 'c',
        long = "count",
        overrides_with = "count",
        help_heading = "Ping Options"
    )]
    pub count: Option<u64>,
    /// Seconds between probes (default 1).
    #[arg(short = 'i', long = "interval", value_parser = parse_duration, help_heading = "Ping Options")]
    pub interval: Option<Duration>,
    /// Seconds to wait for each response (default 1).
    #[arg(short = 'W', long = "timeout", value_parser = parse_duration, help_heading = "Common Options")]
    pub timeout: Option<Duration>,
    /// Stop after N seconds (text/JSON).
    #[arg(short = 'w', long = "deadline", value_parser = parse_duration, help_heading = "Ping Options")]
    pub deadline: Option<Duration>,
    /// IP Time to Live (default 64).
    #[arg(short = 't', long = "ttl", help_heading = "Ping Options")]
    pub ttl: Option<u32>,
    /// ICMP/UDP payload size in bytes (default 56).
    #[arg(short = 's', long = "size", help_heading = "Ping Options")]
    pub size: Option<usize>,
    /// Only display the Ping summary.
    #[arg(short = 'q', long = "quiet", help_heading = "Ping Options")]
    pub quiet: bool,
    /// Final Ping statistics sort order.
    #[arg(short = 'S', long = "sort", value_enum, help_heading = "Ping Options")]
    pub sort: Option<SortMode>,
    /// Prefix Ping results with their print time.
    #[arg(short = 'D', long = "timestamp", help_heading = "Ping Options")]
    pub timestamp: bool,
    /// Disable Ping timestamps for this invocation.
    #[arg(
        long = "no-timestamp",
        conflicts_with = "timestamp",
        help_heading = "Ping Options"
    )]
    pub no_timestamp: bool,
    /// Timestamp format (default unix).
    #[arg(
        long = "timestamp-format",
        visible_alias = "ts-fmt",
        value_enum,
        help_heading = "Ping Options"
    )]
    pub timestamp_format: Option<TimestampFormat>,
    /// Bind DNS and network traffic to this interface (Unix).
    #[arg(
        short = 'I',
        long = "interface",
        value_name = "IFACE",
        help_heading = "Common Options"
    )]
    pub interface: Option<String>,
    /// Use IPv4 addresses.
    #[arg(short = '4', conflicts_with = "ipv6", help_heading = "Common Options")]
    pub ipv4: bool,
    /// Use IPv6 addresses.
    #[arg(short = '6', conflicts_with = "ipv4", help_heading = "Common Options")]
    pub ipv6: bool,
    /// Use TCP SYN probes (default port 80).
    #[arg(long = "tcp", short = 'T', conflicts_with_all = ["udp", "http"], help_heading = "Ping Options")]
    pub tcp: bool,
    /// Use UDP probes (default port 33434).
    #[arg(
        long = "udp",
        short = 'U',
        conflicts_with = "http",
        help_heading = "Ping Options"
    )]
    pub udp: bool,
    /// Use HTTP probes.
    #[arg(short = 'H', long = "http", help_heading = "Ping Options")]
    pub http: bool,
    /// HTTP request header. Repeat to supply multiple headers.
    #[arg(long = "header", action = clap::ArgAction::Append, help_heading = "Ping Options")]
    pub headers: Option<Vec<String>>,
    /// Output mode (default tui).
    #[arg(
        short = 'o',
        long = "output",
        value_enum,
        help_heading = "Common Options"
    )]
    pub output: Option<OutputMode>,
    /// TUI color theme (default default).
    #[arg(long, value_enum, help_heading = "Common Options")]
    pub theme: Option<ThemeName>,
}

#[derive(Args, Debug, Clone, Default)]
pub struct TracerouteArgs {
    /// Targets to probe or look up.
    #[arg(value_name = "TARGET", required = true, num_args = 1)]
    pub target: String,
    /// Maximum traceroute hops (default 32).
    #[arg(long = "max-hops", value_parser = clap::value_parser!(u8).range(1..=255), help_heading = "Traceroute Options")]
    pub max_hops: Option<u8>,
    /// Total IP packet size in bytes (protocol and address-family dependent).
    #[arg(short = 's', long = "size", help_heading = "Traceroute Options")]
    pub size: Option<usize>,
    /// Seconds to wait for each response (default 1).
    #[arg(short = 'W', long = "timeout", value_parser = parse_duration, help_heading = "Common Options")]
    pub timeout: Option<Duration>,
    /// Seconds between probes (default 1).
    #[arg(short = 'i', long = "interval", value_parser = parse_duration, help_heading = "Traceroute Options")]
    pub interval: Option<Duration>,
    /// Use IPv4 addresses.
    #[arg(short = '4', conflicts_with = "ipv6", help_heading = "Common Options")]
    pub ipv4: bool,
    /// Use IPv6 addresses.
    #[arg(short = '6', conflicts_with = "ipv4", help_heading = "Common Options")]
    pub ipv6: bool,
    /// Use TCP SYN probes (default port 80).
    #[arg(
        long = "tcp",
        short = 'T',
        conflicts_with = "udp",
        help_heading = "Traceroute Options"
    )]
    pub tcp: bool,
    /// Use UDP probes (default port 33434).
    #[arg(long = "udp", short = 'U', help_heading = "Traceroute Options")]
    pub udp: bool,
    /// Bind DNS and network traffic to this interface (Unix).
    #[arg(
        short = 'I',
        long = "interface",
        value_name = "IFACE",
        help_heading = "Common Options"
    )]
    pub interface: Option<String>,
    /// Output mode (default tui).
    #[arg(
        short = 'o',
        long = "output",
        value_enum,
        help_heading = "Common Options"
    )]
    pub output: Option<OutputMode>,
    /// TUI color theme (default default).
    #[arg(long, value_enum, help_heading = "Common Options")]
    pub theme: Option<ThemeName>,
}

#[derive(Args, Debug, Clone)]
pub struct GeoArgs {
    #[command(subcommand)]
    pub action: Option<GeoAction>,
    /// Targets to probe or look up.
    #[arg(value_name = "TARGET", required = true, num_args = 1..)]
    pub targets: Vec<String>,
    /// Bind DNS and network traffic to this interface (Unix).
    #[arg(
        short = 'I',
        long = "interface",
        value_name = "IFACE",
        help_heading = "Common Options"
    )]
    pub interface: Option<String>,
    /// Output mode (default tui).
    #[arg(
        short = 'o',
        long = "output",
        value_enum,
        help_heading = "Common Options"
    )]
    pub output: Option<OutputMode>,
    /// TUI color theme (default default).
    #[arg(long, value_enum, help_heading = "Common Options")]
    pub theme: Option<ThemeName>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum GeoAction {
    /// Download or update the local GeoIP databases.
    Fetch(GeoFetchArgs),
}

#[derive(Args, Debug, Clone, Default)]
pub struct GeoFetchArgs {
    /// Bind DNS and network traffic to this interface (Unix).
    #[arg(short = 'I', long = "interface", value_name = "IFACE")]
    pub interface: Option<String>,
}

#[derive(Args, Debug, Clone)]
#[command(
    after_help = "Run 'pingx config' or 'pingx -o tui config' to open settings. In the TUI, F2 opens settings, F10 saves, and Esc discards changes."
)]
pub struct ConfigCommand {
    /// Output mode for the configuration interface.
    #[arg(short = 'o', long = "output", value_enum)]
    pub output: Option<OutputMode>,
    #[command(subcommand)]
    pub action: Option<ConfigAction>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum ConfigAction {
    /// Set a configuration value.
    Set { key: String, value: String },
    /// Delete an explicit value and restore its default.
    Del { key: String },
    /// List effective values, sources, and the configuration path.
    Ls,
    /// Show one effective value and its source.
    Get { key: String },
}

#[cfg(target_os = "macos")]
#[derive(Args, Debug, Clone)]
pub struct HelperCommand {
    #[command(subcommand)]
    pub action: HelperAction,
}

#[cfg(target_os = "macos")]
#[derive(Subcommand, Debug, Clone)]
pub enum HelperAction {
    /// Install or update the privileged helper.
    Install,
    /// Show helper installation status.
    Status,
    /// Remove the privileged helper.
    Uninstall,
}

#[derive(
    ValueEnum, serde::Deserialize, serde::Serialize, Debug, Clone, Copy, Default, PartialEq, Eq,
)]
#[serde(rename_all = "lowercase")]
pub enum OutputMode {
    #[default]
    Tui,
    Text,
    Json,
}

#[derive(
    clap::ValueEnum,
    serde::Deserialize,
    serde::Serialize,
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
)]
#[serde(rename_all = "lowercase")]
pub enum TimestampFormat {
    #[default]
    Unix,
    Iso,
}

#[derive(
    ValueEnum, serde::Deserialize, serde::Serialize, Debug, Clone, Copy, Default, PartialEq, Eq,
)]
#[serde(rename_all = "kebab-case")]
pub enum SortMode {
    #[default]
    Default,
    Loss,
    Avg,
    Mdev,
}

impl SortMode {
    pub fn next(self) -> Self {
        match self {
            Self::Default => Self::Loss,
            Self::Loss => Self::Avg,
            Self::Avg => Self::Mdev,
            Self::Mdev => Self::Default,
        }
    }
}

#[derive(
    ValueEnum, serde::Deserialize, serde::Serialize, Debug, Clone, Copy, Default, PartialEq, Eq,
)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeName {
    #[default]
    Default,
    CatppuccinLatte,
    CatppuccinFrappe,
    CatppuccinMacchiato,
    CatppuccinMocha,
    GruvboxDark,
    GruvboxLight,
    Nord,
    SolarizedDark,
    SolarizedLight,
    Tango,
    AyuDark,
    AyuLight,
    AyuMirage,
    BlulocoDark,
    BlulocoLight,
    Cobalt2,
    KanagawaLotus,
    KanagawaWave,
    Nightfox,
    Dayfox,
    OxocarbonDark,
    OxocarbonLight,
    Poimandres,
    Sonokai,
    #[value(name = "synthwave-84")]
    #[serde(rename = "synthwave-84")]
    Synthwave84,
    TokyoNightLight,
    TokyoNightDark,
}

/// Runtime options shared by sessions, TUI, and the helper protocol.
#[derive(Debug, Clone)]
pub struct Cli {
    pub targets: Vec<String>,
    pub count: Option<u64>,
    pub interval: Duration,
    pub timeout: Duration,
    pub deadline: Option<Duration>,
    pub ttl: u32,
    pub size: Option<usize>,
    pub quiet: bool,
    pub sort: SortMode,
    pub timestamp: bool,
    pub timestamp_format: Option<TimestampFormat>,
    pub interface: Option<String>,
    pub ipv4: bool,
    pub ipv6: bool,
    pub tcp: bool,
    pub udp: bool,
    pub http: bool,
    pub headers: Vec<String>,
    pub geo: bool,
    pub fetch_geo: bool,
    pub output: Option<OutputMode>,
    pub theme: Option<ThemeName>,
    pub background: Option<bool>,
    pub traceroute: bool,
    pub max_hops: u8,
    pub overrides: CliOverrides,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CliOverrides {
    pub output: bool,
    pub theme: bool,
    pub ping_count: bool,
    pub ping_interval: bool,
    pub ping_timeout: bool,
    pub ping_deadline: bool,
    pub ping_ttl: bool,
    pub ping_size: bool,
    pub ping_sort: bool,
    pub ping_timestamp: bool,
    pub ping_timestamp_format: bool,
    pub ping_headers: bool,
    pub trace_max_hops: bool,
    pub trace_size: bool,
    pub trace_timeout: bool,
}

impl Cli {
    #[cfg(test)]
    pub fn try_parse_from<I, T>(args: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        let invocation = Invocation::try_parse_from(args)?;
        let config = crate::config::Config::default();
        match invocation.command {
            None => Ok(invocation.ping.to_cli(&config)),
            Some(Command::Traceroute(args)) => Ok(args.to_cli(&config)),
            Some(Command::Geo(args)) if args.action.is_none() => Ok(args.to_cli(&config)),
            _ => Err(clap::Error::raw(
                clap::error::ErrorKind::InvalidSubcommand,
                "expected a probe invocation",
            )),
        }
    }

    #[cfg(test)]
    pub fn parse_from<I, T>(args: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        Self::try_parse_from(args).unwrap()
    }

    pub fn protocol_mode(&self) -> ProtocolMode {
        if self.tcp {
            ProtocolMode::Tcp
        } else if self.udp {
            ProtocolMode::Udp
        } else if self.http {
            ProtocolMode::Http
        } else {
            ProtocolMode::Auto
        }
    }

    pub fn target_spec(&self, target: &str) -> anyhow::Result<TargetSpec> {
        TargetSpec::parse(target, self.protocol_mode(), self.traceroute)
    }

    pub fn trace_target(&self) -> anyhow::Result<TargetSpec> {
        anyhow::ensure!(
            self.targets.len() == 1,
            "traceroute mode requires exactly one target"
        );
        let input = self
            .targets
            .first()
            .ok_or_else(|| anyhow::anyhow!("traceroute requires a target"))?;
        self.target_spec(input)
    }

    pub fn ping_size(&self) -> usize {
        self.size.unwrap_or(DEFAULT_PING_SIZE)
    }

    pub fn with_config(&self, config: &crate::config::Config) -> Self {
        let mut cli = self.clone();
        let overrides = cli.overrides;
        if !overrides.theme {
            cli.theme = Some(config.theme.unwrap_or_default());
        }
        cli.background = Some(config.background.unwrap_or(true));

        if cli.traceroute {
            let defaults = TracerouteArgs::default().to_cli(config);
            if !overrides.trace_max_hops {
                cli.max_hops = defaults.max_hops;
            }
            if !overrides.trace_size {
                cli.size = defaults.size;
            }
            if !overrides.trace_timeout {
                cli.timeout = defaults.timeout;
            }
        } else if !cli.geo {
            let defaults = PingArgs::default().to_cli(config);
            if !overrides.ping_count {
                cli.count = defaults.count;
            }
            if !overrides.ping_interval {
                cli.interval = defaults.interval;
            }
            if !overrides.ping_timeout {
                cli.timeout = defaults.timeout;
            }
            if !overrides.ping_deadline {
                cli.deadline = defaults.deadline;
            }
            if !overrides.ping_ttl {
                cli.ttl = defaults.ttl;
            }
            if !overrides.ping_size {
                cli.size = defaults.size;
            }
            if !overrides.ping_sort {
                cli.sort = defaults.sort;
            }
            if !overrides.ping_timestamp {
                cli.timestamp = defaults.timestamp;
            }
            if !overrides.ping_timestamp_format {
                cli.timestamp_format = defaults.timestamp_format;
            }
            if !overrides.ping_headers {
                cli.headers = defaults.headers;
            }
        }
        cli
    }
}

impl PingArgs {
    pub fn to_cli(&self, config: &crate::config::Config) -> Cli {
        let ping = &config.ping;
        let timestamp = if self.no_timestamp {
            false
        } else if self.timestamp {
            true
        } else {
            ping.timestamp.unwrap_or(false)
        };
        Cli {
            targets: self.targets.clone(),
            count: self.count.or(ping.count),
            interval: self
                .interval
                .or_else(|| ping.interval.map(duration_from_seconds))
                .unwrap_or_else(|| Duration::from_secs(1)),
            timeout: self
                .timeout
                .or_else(|| ping.timeout.map(duration_from_seconds))
                .unwrap_or_else(|| Duration::from_secs(1)),
            deadline: self
                .deadline
                .or_else(|| ping.deadline.map(duration_from_seconds)),
            ttl: self.ttl.or(ping.ttl).unwrap_or(64),
            size: self.size.or(ping.size),
            quiet: self.quiet,
            sort: self.sort.or(ping.sort).unwrap_or_default(),
            timestamp,
            timestamp_format: self.timestamp_format.or(ping.timestamp_format),
            interface: self.interface.clone(),
            ipv4: self.ipv4,
            ipv6: self.ipv6,
            tcp: self.tcp,
            udp: self.udp,
            http: self.http,
            headers: self
                .headers
                .clone()
                .or_else(|| ping.header.clone())
                .unwrap_or_default(),
            geo: false,
            fetch_geo: false,
            output: self
                .output
                .or(config.output)
                .or(Some(OutputMode::default())),
            theme: self.theme.or(config.theme).or(Some(ThemeName::default())),
            background: Some(config.background.unwrap_or(true)),
            traceroute: false,
            max_hops: DEFAULT_TRACEROUTE_MAX_HOPS,
            overrides: CliOverrides {
                output: self.output.is_some(),
                theme: self.theme.is_some(),
                ping_count: self.count.is_some(),
                ping_interval: self.interval.is_some(),
                ping_timeout: self.timeout.is_some(),
                ping_deadline: self.deadline.is_some(),
                ping_ttl: self.ttl.is_some(),
                ping_size: self.size.is_some(),
                ping_sort: self.sort.is_some(),
                ping_timestamp: self.timestamp || self.no_timestamp,
                ping_timestamp_format: self.timestamp_format.is_some(),
                ping_headers: self.headers.is_some(),
                ..Default::default()
            },
        }
    }
}

impl TracerouteArgs {
    pub fn to_cli(&self, config: &crate::config::Config) -> Cli {
        let trace = &config.traceroute;
        Cli {
            targets: vec![self.target.clone()],
            count: None,
            interval: self.interval.unwrap_or_else(|| Duration::from_secs(1)),
            timeout: self
                .timeout
                .or_else(|| trace.timeout.map(duration_from_seconds))
                .unwrap_or_else(|| Duration::from_secs(1)),
            deadline: None,
            ttl: 64,
            size: self.size.or(trace.size),
            quiet: false,
            sort: SortMode::Default,
            timestamp: false,
            timestamp_format: None,
            interface: self.interface.clone(),
            ipv4: self.ipv4,
            ipv6: self.ipv6,
            tcp: self.tcp,
            udp: self.udp,
            http: false,
            headers: Vec::new(),
            geo: false,
            fetch_geo: false,
            output: self
                .output
                .or(config.output)
                .or(Some(OutputMode::default())),
            theme: self.theme.or(config.theme).or(Some(ThemeName::default())),
            background: Some(config.background.unwrap_or(true)),
            traceroute: true,
            max_hops: self
                .max_hops
                .or(trace.max_hops)
                .unwrap_or(DEFAULT_TRACEROUTE_MAX_HOPS),
            overrides: CliOverrides {
                output: self.output.is_some(),
                theme: self.theme.is_some(),
                trace_max_hops: self.max_hops.is_some(),
                trace_size: self.size.is_some(),
                trace_timeout: self.timeout.is_some(),
                ..Default::default()
            },
        }
    }
}

impl GeoArgs {
    pub fn to_cli(&self, config: &crate::config::Config) -> Cli {
        Cli {
            targets: self.targets.clone(),
            count: None,
            interval: Duration::from_secs(1),
            timeout: Duration::from_secs(1),
            deadline: None,
            ttl: 64,
            size: None,
            quiet: false,
            sort: SortMode::Default,
            timestamp: false,
            timestamp_format: None,
            interface: self.interface.clone(),
            ipv4: false,
            ipv6: false,
            tcp: false,
            udp: false,
            http: false,
            headers: Vec::new(),
            geo: true,
            fetch_geo: false,
            output: self
                .output
                .or(config.output)
                .or(Some(OutputMode::default())),
            theme: self.theme.or(config.theme).or(Some(ThemeName::default())),
            background: Some(config.background.unwrap_or(true)),
            traceroute: false,
            max_hops: DEFAULT_TRACEROUTE_MAX_HOPS,
            overrides: CliOverrides {
                output: self.output.is_some(),
                theme: self.theme.is_some(),
                ..Default::default()
            },
        }
    }
}

fn duration_from_seconds(seconds: f64) -> Duration {
    Duration::try_from_secs_f64(seconds).expect("validated configuration duration")
}

pub(crate) fn parse_duration(arg: &str) -> Result<Duration, String> {
    let seconds = arg
        .parse::<f64>()
        .map_err(|e| format!("invalid duration: {e}"))?;
    if !seconds.is_finite() || seconds <= 0.0 {
        return Err("duration must be a finite, positive number".to_string());
    }
    let duration = Duration::try_from_secs_f64(seconds)
        .map_err(|error| format!("duration is out of range: {error}"))?;
    if duration.is_zero() {
        return Err("duration must be at least one nanosecond".to_string());
    }
    Ok(duration)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("pingx").chain(args.iter().copied()))
    }

    #[test]
    fn traceroute_accepts_network_options() {
        let cli = parse(&[
            "-r",
            "-4",
            "-I",
            "en0",
            "-W",
            "0.5",
            "--max-hops",
            "8",
            "example.com",
        ])
        .unwrap();
        assert!(cli.traceroute);
        assert!(cli.ipv4);
        assert_eq!(cli.max_hops, 8);
    }

    #[test]
    fn sort_requires_a_mode_and_accepts_space_or_equals() {
        assert_eq!(parse(&["example.com"]).unwrap().sort, SortMode::Default);
        assert_eq!(
            parse(&["-S", "loss", "example.com"]).unwrap().sort,
            SortMode::Loss
        );
        assert_eq!(
            parse(&["--sort", "avg", "example.com"]).unwrap().sort,
            SortMode::Avg
        );
        assert_eq!(
            parse(&["-S=mdev", "example.com"]).unwrap().sort,
            SortMode::Mdev
        );
        assert_eq!(
            parse(&["--sort=default", "example.com"]).unwrap().sort,
            SortMode::Default
        );
        assert!(parse(&["-S", "example.com"]).is_err());
        assert!(parse(&["--sort"]).is_err());
        assert!(parse(&["--sort=quality", "example.com"]).is_err());
    }

    #[test]
    fn traceroute_ports_follow_target_syntax() {
        for (args, expected) in [
            (vec!["-r", "1.1.1.1"], ("1.1.1.1", Protocol::Icmp)),
            (
                vec!["-r", "example.com:443"],
                ("example.com", Protocol::Tcp(443)),
            ),
            (
                vec!["-r", "-T", "1.1.1.1:443"],
                ("1.1.1.1", Protocol::Tcp(443)),
            ),
            (
                vec!["-r", "-U", "1.1.1.1:33450"],
                ("1.1.1.1", Protocol::Udp(33450)),
            ),
            (
                vec!["-r", "-U", "[::1]:33450"],
                ("::1", Protocol::Udp(33450)),
            ),
            (vec!["-r", "::1"], ("::1", Protocol::Icmp)),
            (
                vec!["-r", "-T", "example.com"],
                ("example.com", Protocol::Tcp(80)),
            ),
            (
                vec!["-r", "-U", "example.com"],
                ("example.com", Protocol::Udp(33434)),
            ),
        ] {
            let target = parse(&args).unwrap().trace_target().unwrap();
            assert_eq!((target.host.as_str(), target.protocol), expected);
        }
        for input in [
            "host:0",
            "host:65536",
            "host:abc",
            ":443",
            "[invalid]:443",
            "[::1:443",
        ] {
            assert!(
                parse(&["-r", input]).unwrap().trace_target().is_err(),
                "{input}"
            );
        }
        assert!(parse(&["-r", "--trace-protocol", "udp", "example.com"]).is_err());
    }

    #[test]
    fn traceroute_rejects_unrelated_modes_and_flags() {
        for args in [
            vec!["-r", "-g", "example.com"],
            vec!["-r", "-H", "example.com"],
        ] {
            assert!(parse(&args).is_err(), "unexpected success for {args:?}");
        }
    }

    #[test]
    fn theme_names_match_help_and_config() {
        let help = Invocation::command().render_help().to_string();
        let names: Vec<_> = ThemeName::value_variants()
            .iter()
            .map(|theme| theme.to_possible_value().unwrap().get_name().to_owned())
            .collect();
        assert!(help.contains("--theme"));
        assert!(names.iter().all(|name| help.contains(name)));
        assert_eq!(
            parse(&["example.com"]).unwrap().theme,
            Some(ThemeName::Default)
        );
        for &theme in ThemeName::value_variants() {
            let value = theme.to_possible_value().unwrap();
            let name = value.get_name();
            assert!(names.iter().any(|candidate| candidate == name));
            let cli = parse(&["--theme", name, "example.com"]).unwrap();
            assert_eq!(cli.theme, Some(theme));
            assert_eq!(cli.targets, ["example.com"]);
            let toml = format!(r#"theme = "{name}""#);
            assert_eq!(
                toml::from_str::<crate::config::Config>(&toml)
                    .unwrap()
                    .theme,
                Some(theme)
            );
        }
        assert!(parse(&["--theme=unknown", "example.com"]).is_err());
        assert!(parse(&["example.com", "--theme"]).is_err());
    }

    #[test]
    fn output_accepts_all_supported_modes() {
        assert_eq!(
            parse(&["-o", "tui", "example.com"]).unwrap().output,
            Some(OutputMode::Tui)
        );
        assert_eq!(
            parse(&["--output", "text", "example.com"]).unwrap().output,
            Some(OutputMode::Text)
        );
        assert_eq!(
            parse(&["--output=json", "example.com"]).unwrap().output,
            Some(OutputMode::Json)
        );
    }

    #[test]
    fn version_uses_a_lowercase_short_flag() {
        for flag in ["-v", "--version"] {
            let error = parse(&[flag]).unwrap_err();
            assert_eq!(error.kind(), clap::error::ErrorKind::DisplayVersion);
        }
        assert!(parse(&["-V"]).is_err());
    }

    #[test]
    fn output_value_does_not_consume_targets() {
        let cli = parse(&["-o", "json", "192.0.2.1", "192.0.2.2"]).unwrap();
        assert_eq!(cli.output, Some(OutputMode::Json));
        assert_eq!(cli.targets, ["192.0.2.1", "192.0.2.2"]);
        assert!(parse(&["--output", "xml", "192.0.2.1"]).is_err());
        assert!(parse(&["--json", "192.0.2.1"]).is_err());
        assert!(parse(&["--tui", "192.0.2.1"]).is_err());
        assert!(parse(&["--no-tui", "192.0.2.1"]).is_err());
    }

    #[test]
    fn timestamp_format_can_be_selected_independently() {
        let cli = parse(&["-D", "example.com"]).unwrap();
        assert!(cli.timestamp);
        assert_eq!(cli.timestamp_format, None);

        let cli = parse(&["-D", "--ts-fmt", "iso", "example.com"]).unwrap();
        assert_eq!(cli.timestamp_format, Some(TimestampFormat::Iso));
        assert_eq!(
            parse(&["--ts-fmt", "unix", "example.com"])
                .unwrap()
                .timestamp_format,
            Some(TimestampFormat::Unix)
        );
    }

    #[test]
    fn traceroute_rejects_ping_options() {
        for option in ["-c", "-q", "-D", "-S", "--header", "-w", "-t"] {
            assert!(parse(&["-r", option, "example.com"]).is_err(), "{option}");
        }
    }

    #[test]
    fn family_flags_allow_tcp_and_keep_unrelated_conflicts() {
        assert!(parse(&["-4", "-T", "example.com:443"]).is_ok());
        assert!(parse(&["-6", "-T", "[::1]:443"]).is_ok());
        assert!(parse(&["-r", "-4", "-T", "example.com"]).is_ok());
        assert!(parse(&["-6", "-H", "example.com"]).is_ok());
        assert!(parse(&["-4", "-U", "example.com"]).is_ok());
        assert!(parse(&["-T", "-U", "example.com"]).is_err());
    }

    #[test]
    fn size_keeps_its_normal_ping_default() {
        let cli = parse(&["example.com"]).unwrap();
        assert_eq!(cli.size, None);
        assert_eq!(cli.ping_size(), 56);
        assert_eq!(parse(&["-s", "32", "example.com"]).unwrap().ping_size(), 32);
    }

    #[test]
    fn traceroute_uses_size_and_requires_one_target() {
        let cli = parse(&["-r", "example.com"]).unwrap();
        assert_eq!(cli.targets, ["example.com"]);
        assert_eq!(cli.size, None);
        assert_eq!(cli.max_hops, DEFAULT_TRACEROUTE_MAX_HOPS);
        assert_eq!(
            parse(&["-r", "-s", "56", "example.com"]).unwrap().size,
            Some(56)
        );
        assert!(parse(&["-r", "example.com", "56"]).is_err());
    }

    #[test]
    fn help_lists_ping_and_subcommands() {
        let help = Invocation::command().render_help().to_string();
        assert!(help.contains("traceroute"));
        assert!(help.contains("geo"));
        assert!(help.contains("config"));
        assert!(help.contains("Ping Options"));
        assert!(!help.contains("--traceroute"));
        assert!(!help.contains("--fetch-geo"));
    }

    #[test]
    fn rejects_invalid_durations() {
        for value in ["nan", "inf", "0", "-1", "-inf", "1e-10", "1e300"] {
            assert!(parse(&["-W", value, "127.0.0.1"]).is_err());
        }
    }

    fn parse_invocation(args: &[&str]) -> Result<Invocation, clap::Error> {
        Invocation::try_parse_from(std::iter::once("pingx").chain(args.iter().copied()))
    }

    #[test]
    fn subcommands_and_short_flags_select_the_expected_mode() {
        assert!(
            parse_invocation(&["example.com"])
                .unwrap()
                .command
                .is_none()
        );
        assert!(matches!(
            parse_invocation(&["traceroute", "example.com"])
                .unwrap()
                .command,
            Some(Command::Traceroute(_))
        ));
        assert!(matches!(
            parse_invocation(&["-r", "example.com"]).unwrap().command,
            Some(Command::Traceroute(_))
        ));
        assert!(matches!(
            parse_invocation(&["geo", "1.1.1.1"]).unwrap().command,
            Some(Command::Geo(GeoArgs { action: None, .. }))
        ));
        assert!(matches!(
            parse_invocation(&["-g", "1.1.1.1"]).unwrap().command,
            Some(Command::Geo(GeoArgs { action: None, .. }))
        ));
    }

    #[test]
    fn config_and_geo_fetch_subcommands_parse_without_targets() {
        assert!(matches!(
            parse_invocation(&["config", "set", "ping.timeout", "2"])
                .unwrap()
                .command,
            Some(Command::Config(ConfigCommand {
                action: Some(ConfigAction::Set { .. }),
                ..
            }))
        ));
        assert!(matches!(
            parse_invocation(&["config", "get", "ping.timeout"])
                .unwrap()
                .command,
            Some(Command::Config(ConfigCommand {
                action: Some(ConfigAction::Get { .. }),
                ..
            }))
        ));
        assert!(matches!(
            parse_invocation(&["geo", "fetch"]).unwrap().command,
            Some(Command::Geo(GeoArgs {
                action: Some(GeoAction::Fetch(_)),
                ..
            }))
        ));
        assert!(parse_invocation(&["geo", "fetch", "1.1.1.1"]).is_err());
    }

    #[test]
    fn config_accepts_output_before_or_after_the_subcommand() {
        for (args, expected) in [
            (&["config"][..], None),
            (&["-o", "tui", "config"][..], Some(OutputMode::Tui)),
            (&["config", "--output=text"][..], Some(OutputMode::Text)),
        ] {
            let invocation = parse_invocation(args).unwrap();
            let Some(Command::Config(command)) = invocation.command else {
                panic!("expected config command");
            };
            assert!(command.action.is_none());
            assert_eq!(command.output.or(invocation.ping.output), expected);
        }
        assert!(parse_invocation(&["-W", "2", "config"]).is_err());
        assert!(parse_invocation(&["-o", "tui", "geo", "1.1.1.1"]).is_err());
    }

    #[test]
    fn old_mode_flags_are_not_part_of_the_public_parser() {
        for args in [
            vec!["-R", "example.com"],
            vec!["--traceroute", "example.com"],
            vec!["--geo", "1.1.1.1"],
            vec!["--fetch-geo"],
        ] {
            assert!(parse_invocation(&args).is_err(), "accepted {args:?}");
        }
        assert!(parse_invocation(&["--", "geo"]).unwrap().command.is_none());
    }
    #[test]
    fn public_parser_enforces_target_counts_and_mode_boundaries() {
        for args in [
            vec!["-c", "1"],
            vec!["traceroute"],
            vec!["-r"],
            vec!["geo"],
            vec!["traceroute", "one", "two"],
            vec!["-r", "one", "two"],
            vec!["-c", "1", "geo", "one"],
            vec!["-o", "json", "traceroute", "one"],
            vec!["geo", "-o", "json", "fetch"],
            vec!["geo", "fetch", "-o", "json"],
            vec!["geo", "one", "fetch"],
            vec!["-4", "-6", "one"],
            vec!["-r", "-4", "-6", "one"],
            vec!["-r", "-T", "-U", "one"],
            vec!["-T", "-H", "one"],
            vec!["-U", "-H", "one"],
            vec!["-D", "--no-timestamp", "one"],
            vec!["config", "set", "output", "json", "extra"],
        ] {
            assert!(parse_invocation(&args).is_err(), "accepted {args:?}");
        }
        for target in ["geo", "traceroute", "config", "helper"] {
            let invocation = parse_invocation(&["--", target]).unwrap();
            assert!(invocation.command.is_none());
            assert_eq!(invocation.ping.targets, [target]);
        }
        for args in [
            vec!["config", "ls"],
            vec!["config", "del", "ping.timeout"],
            vec!["geo", "fetch", "-I", "en0"],
        ] {
            assert!(parse_invocation(&args).is_ok(), "{args:?}");
        }
        #[cfg(target_os = "macos")]
        assert!(parse_invocation(&["helper", "status"]).is_ok());
        #[cfg(not(target_os = "macos"))]
        assert!(
            !Invocation::command()
                .get_subcommands()
                .any(|command| command.get_name() == "helper")
        );
    }

    #[test]
    fn explicit_cli_values_override_configuration_without_parser_defaults() {
        let config: crate::config::Config = toml::from_str(
            r#"
output = "json"
theme = "nord"
background = false
[ping]
count = 8
interval = 0.5
timeout = 2.0
deadline = 30.0
ttl = 42
size = 72
timestamp = true
timestamp_format = "iso"
sort = "loss"
header = ["User-Agent: configured"]
[traceroute]
max_hops = 48
size = 60
timeout = 3.0
[geo]
token = "secret"
"#,
        )
        .unwrap();
        let base = parse_invocation(&["example.com"]).unwrap().ping;
        assert!(base.timeout.is_none());
        assert!(base.output.is_none());
        let effective = base.to_cli(&config);
        assert_eq!(effective.interval, Duration::from_millis(500));
        assert_eq!(effective.timeout, Duration::from_secs(2));
        assert_eq!(effective.count, Some(8));
        assert_eq!(effective.ttl, 42);
        assert_eq!(effective.size, Some(72));
        assert!(effective.timestamp);
        assert_eq!(effective.timestamp_format, Some(TimestampFormat::Iso));
        assert_eq!(effective.output, Some(OutputMode::Json));
        assert_eq!(effective.theme, Some(ThemeName::Nord));
        assert_eq!(effective.background, Some(false));
        let cli = parse_invocation(&[
            "--timeout",
            "4",
            "--interval",
            "2",
            "--no-timestamp",
            "--header",
            "User-Agent: cli",
            "--theme",
            "default",
            "-o",
            "text",
            "example.com",
        ])
        .unwrap()
        .ping
        .to_cli(&config);
        assert_eq!(cli.timeout, Duration::from_secs(4));
        assert_eq!(cli.interval, Duration::from_secs(2));
        assert!(!cli.timestamp);
        assert_eq!(cli.headers, ["User-Agent: cli"]);
        assert_eq!(cli.theme, Some(ThemeName::Default));
        assert_eq!(cli.output, Some(OutputMode::Text));
        let Some(Command::Traceroute(trace)) =
            parse_invocation(&["-r", "example.com"]).unwrap().command
        else {
            panic!()
        };
        let trace = trace.to_cli(&config);
        assert_eq!(trace.size, Some(60));
        assert_eq!(trace.timeout, Duration::from_secs(3));
        assert_eq!(trace.max_hops, 48);
        assert!(!trace.timestamp);
        assert!(trace.headers.is_empty());
        let Some(Command::Geo(geo)) = parse_invocation(&["-g", "1.1.1.1"]).unwrap().command else {
            panic!()
        };
        let geo = geo.to_cli(&config);
        assert!(geo.geo);
        assert!(!geo.fetch_geo);
        assert_eq!(geo.output, Some(OutputMode::Json));
    }
}
