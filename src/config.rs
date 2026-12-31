use crate::cli::{OutputMode, SortMode, ThemeName, TimestampFormat};
use anyhow::{Context, Result, anyhow, bail};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum PingChartStyle {
    Line,
    #[default]
    Braille,
    Bar,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Config {
    pub theme: Option<ThemeName>,
    pub output: Option<OutputMode>,
    pub background: Option<bool>,
    pub ping: PingConfig,
    pub traceroute: TracerouteConfig,
    pub geo: GeoConfig,
    #[serde(flatten)]
    unknown: toml::Table,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct PingConfig {
    pub count: Option<u64>,
    pub interval: Option<f64>,
    pub deadline: Option<f64>,
    pub ttl: Option<u32>,
    pub timestamp: Option<bool>,
    pub timestamp_format: Option<TimestampFormat>,
    pub sort: Option<SortMode>,
    pub chart_style: Option<PingChartStyle>,
    pub header: Option<Vec<String>>,
    pub size: Option<usize>,
    pub timeout: Option<f64>,
    #[serde(flatten)]
    unknown: toml::Table,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct TracerouteConfig {
    pub max_hops: Option<u8>,
    pub size: Option<usize>,
    pub timeout: Option<f64>,
    #[serde(flatten)]
    unknown: toml::Table,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct GeoConfig {
    pub token: Option<String>,
    pub ipv4_db: Option<String>,
    pub ipv6_db: Option<String>,
    #[serde(flatten)]
    unknown: toml::Table,
}

pub(crate) const CONFIG_DEFAULTS: [(&str, &str); 20] = [
    ("theme", "default"),
    ("output", "tui"),
    ("background", "true"),
    ("ping.count", "unset"),
    ("ping.interval", "1.0"),
    ("ping.deadline", "unset"),
    ("ping.ttl", "64"),
    ("ping.timestamp", "false"),
    ("ping.timestamp_format", "unix"),
    ("ping.sort", "default"),
    ("ping.chart_style", "braille"),
    ("ping.header", "[]"),
    ("ping.size", "56"),
    ("ping.timeout", "1.0"),
    ("traceroute.max_hops", "32"),
    ("traceroute.size", "dynamic"),
    ("traceroute.timeout", "1.0"),
    ("geo.token", "unset"),
    ("geo.ipv4_db", "unset"),
    ("geo.ipv6_db", "unset"),
];

impl Config {
    pub(crate) fn value(&self, key: &str) -> Option<String> {
        match key {
            "theme" => self.theme.map(enum_name),
            "output" => self.output.map(enum_name),
            "background" => self.background.map(|value| value.to_string()),
            "ping.count" => self.ping.count.map(|value| value.to_string()),
            "ping.interval" => self.ping.interval.map(|value| value.to_string()),
            "ping.deadline" => self.ping.deadline.map(|value| value.to_string()),
            "ping.ttl" => self.ping.ttl.map(|value| value.to_string()),
            "ping.timestamp" => self.ping.timestamp.map(|value| value.to_string()),
            "ping.timestamp_format" => self.ping.timestamp_format.map(enum_name),
            "ping.sort" => self.ping.sort.map(enum_name),
            "ping.chart_style" => self.ping.chart_style.map(enum_name),
            "ping.header" => self.ping.header.as_deref().map(encode_headers),
            "ping.size" => self.ping.size.map(|value| value.to_string()),
            "ping.timeout" => self.ping.timeout.map(|value| value.to_string()),
            "traceroute.max_hops" => self.traceroute.max_hops.map(|value| value.to_string()),
            "traceroute.size" => self.traceroute.size.map(|value| value.to_string()),
            "traceroute.timeout" => self.traceroute.timeout.map(|value| value.to_string()),
            "geo.token" => self.geo.token.clone(),
            "geo.ipv4_db" => self.geo.ipv4_db.clone(),
            "geo.ipv6_db" => self.geo.ipv6_db.clone(),
            _ => unreachable!("unknown configuration field"),
        }
    }

    pub(crate) fn default_value(key: &str) -> &'static str {
        CONFIG_DEFAULTS
            .iter()
            .find(|(field, _)| *field == key)
            .expect("known configuration field")
            .1
    }

    pub fn warn_unknown_keys(&self) {
        for (prefix, fields) in [
            ("", &self.unknown),
            ("ping.", &self.ping.unknown),
            ("traceroute.", &self.traceroute.unknown),
            ("geo.", &self.geo.unknown),
        ] {
            for key in fields.keys() {
                eprintln!(
                    "pingx: warning: ignoring unknown configuration key '{prefix}{}'",
                    key.escape_debug()
                );
            }
        }
    }

    fn validate(&self) -> Result<()> {
        for (key, value) in [
            ("ping.interval", self.ping.interval),
            ("ping.timeout", self.ping.timeout),
            ("ping.deadline", self.ping.deadline),
            ("traceroute.timeout", self.traceroute.timeout),
        ] {
            if let Some(value) = value {
                parse_seconds(&value.to_string(), key)?;
            }
        }
        if self.traceroute.max_hops == Some(0) {
            bail!("traceroute.max_hops must be between 1 and 255");
        }
        for (key, value) in [
            ("geo.token", self.geo.token.as_deref()),
            ("geo.ipv4_db", self.geo.ipv4_db.as_deref()),
            ("geo.ipv6_db", self.geo.ipv6_db.as_deref()),
        ] {
            if let Some(value) = value {
                non_empty(value, key)?;
            }
        }
        if let Some(headers) = &self.ping.header {
            crate::utils::parse_headers(headers).context("invalid HTTP header in ping.header")?;
        }
        Ok(())
    }
}

fn load_config(config_path: &Path) -> Result<(Config, bool)> {
    let content = match std::fs::read_to_string(config_path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Config::default(), false));
        }
        Err(error) => {
            return Err(error).with_context(|| format!("Failed to read {}", config_path.display()));
        }
    };
    let table: toml::Table = toml::from_str(&content)
        .with_context(|| format!("Failed to parse {}", config_path.display()))?;
    let needs_migration = ["token", "ipv4_db", "ipv6_db", "tui"]
        .iter()
        .any(|key| table.contains_key(*key));
    let config: Config = if needs_migration {
        migrate_legacy(table)
    } else {
        table
            .try_into()
            .with_context(|| format!("Failed to parse {}", config_path.display()))?
    };
    config
        .validate()
        .with_context(|| format!("Invalid configuration in {}", config_path.display()))?;
    Ok((config, needs_migration))
}

fn migrate_legacy(mut table: toml::Table) -> Config {
    table.remove("tui");

    let mut config = Config {
        theme: take_valid(&mut table, "theme"),
        output: take_valid(&mut table, "output"),
        background: take_valid(&mut table, "background"),
        ..Config::default()
    };

    let mut ping = take_table(&mut table, "ping");
    config.ping.count = take_valid(&mut ping, "count");
    config.ping.interval = take_seconds(&mut ping, "interval");
    config.ping.deadline = take_seconds(&mut ping, "deadline");
    config.ping.ttl = take_valid(&mut ping, "ttl");
    config.ping.timestamp = take_valid(&mut ping, "timestamp");
    config.ping.timestamp_format = take_valid(&mut ping, "timestamp_format");
    config.ping.sort = take_valid(&mut ping, "sort");
    config.ping.chart_style = take_valid(&mut ping, "chart_style");
    if let Some(headers) = take_valid::<Vec<String>>(&mut ping, "header")
        && crate::utils::parse_headers(&headers).is_ok()
    {
        config.ping.header = Some(headers);
    }
    config.ping.size = take_valid(&mut ping, "size");
    config.ping.timeout = take_seconds(&mut ping, "timeout");

    let mut traceroute = take_table(&mut table, "traceroute");
    config.traceroute.max_hops = take_valid::<u8>(&mut traceroute, "max_hops")
        .filter(|max_hops| (1..=255).contains(max_hops));
    config.traceroute.size = take_valid(&mut traceroute, "size");
    config.traceroute.timeout = take_seconds(&mut traceroute, "timeout");

    let mut geo = take_table(&mut table, "geo");
    config.geo.token =
        take_non_empty_string(&mut geo, "token").or(take_non_empty_string(&mut table, "token"));
    config.geo.ipv4_db =
        take_non_empty_string(&mut geo, "ipv4_db").or(take_non_empty_string(&mut table, "ipv4_db"));
    config.geo.ipv6_db =
        take_non_empty_string(&mut geo, "ipv6_db").or(take_non_empty_string(&mut table, "ipv6_db"));
    config.unknown = table;
    config.ping.unknown = ping;
    config.traceroute.unknown = traceroute;
    config.geo.unknown = geo;
    config
}

fn take_valid<T: serde::de::DeserializeOwned>(table: &mut toml::Table, key: &str) -> Option<T> {
    table.remove(key)?.try_into().ok()
}

fn take_table(table: &mut toml::Table, key: &str) -> toml::Table {
    match table.remove(key) {
        Some(toml::Value::Table(section)) => section,
        _ => toml::Table::new(),
    }
}

fn take_seconds(table: &mut toml::Table, key: &str) -> Option<f64> {
    let seconds = take_valid::<f64>(table, key)?;
    crate::cli::parse_duration(&seconds.to_string()).ok()?;
    Some(seconds)
}

fn take_non_empty_string(table: &mut toml::Table, key: &str) -> Option<String> {
    take_valid::<String>(table, key).filter(|value| non_empty_string(value))
}

fn non_empty_string(value: &str) -> bool {
    !value.trim().is_empty()
}

#[derive(Debug, Clone)]
pub struct ConfigManager {
    config_path: PathBuf,
    pub config: Config,
}

impl ConfigManager {
    pub fn new() -> Result<Self> {
        Self::from_path(Self::default_path()?)
    }

    fn default_path() -> Result<PathBuf> {
        let home = dirs::home_dir().ok_or_else(|| anyhow!("Could not find home directory"))?;
        Ok(home.join(".config").join("pingx").join("config.toml"))
    }

    pub fn open_editor() -> Result<Self> {
        let config_path = Self::default_path()?;
        let (config, _) = load_config(&config_path)?;
        Ok(Self {
            config_path,
            config,
        })
    }

    pub fn path(&self) -> &Path {
        &self.config_path
    }

    pub fn from_path(config_path: PathBuf) -> Result<Self> {
        let (config, needs_migration) = load_config(&config_path)?;
        let mut manager = Self {
            config_path,
            config,
        };
        if needs_migration && let Err(error) = manager.update_with(|_| Ok(false)) {
            eprintln!("pingx: warning: could not persist configuration migration: {error:#}");
        }
        Ok(manager)
    }

    fn save(&self) -> Result<()> {
        let parent = self.get_config_dir();
        std::fs::create_dir_all(&parent).context("Failed to create config directory")?;
        let mut temporary = tempfile::Builder::new()
            .prefix(".pingx-")
            .tempfile_in(&parent)?;
        set_private_permissions(temporary.path())?;
        temporary.write_all(render_config(&self.config).as_bytes())?;
        temporary.as_file().sync_all()?;
        temporary
            .persist(&self.config_path)
            .with_context(|| format!("Failed to replace {}", self.config_path.display()))?;
        Ok(())
    }

    fn acquire_update_lock(&self) -> Result<std::fs::File> {
        std::fs::create_dir_all(self.get_config_dir())
            .context("Failed to create config directory")?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        Ok(options.open(self.config_path.with_extension("toml.lock"))?)
    }

    // Serialize read-modify-write operations across processes. Lock a separate file
    // because atomic replacement changes the configuration file's inode.
    fn update_with(&mut self, change: impl FnOnce(&mut Self) -> Result<bool>) -> Result<bool> {
        let lock = self.acquire_update_lock()?;
        lock.lock().context("Failed to lock configuration")?;
        let (config, needs_migration) = load_config(&self.config_path)?;
        let mut latest = Self {
            config_path: self.config_path.clone(),
            config,
        };
        let changed = change(&mut latest)?;
        latest.config.validate()?;
        if changed || needs_migration {
            latest.save()?;
        }
        self.config = latest.config;
        Ok(changed)
    }

    pub fn update_value(&mut self, key: &str, value: Option<&str>) -> Result<bool> {
        self.update_values(&[(key, value)])
    }

    pub fn update_values(&mut self, changes: &[(&str, Option<&str>)]) -> Result<bool> {
        // Validate before creating a directory or acquiring the write lock.
        let mut candidate = self.clone();
        candidate.apply_values(changes)?;
        self.update_with(|latest| latest.apply_values(changes))
    }

    fn apply_values(&mut self, changes: &[(&str, Option<&str>)]) -> Result<bool> {
        let mut changed = false;
        for &(key, value) in changes {
            if let Some(value) = value {
                self.set_value(key, value)?;
                changed = true;
            } else {
                changed |= self.delete_value(key)?;
            }
        }
        Ok(changed)
    }

    pub fn save_theme(theme: ThemeName, background: bool) -> Result<()> {
        Self::new()?.update_with(|manager| {
            manager.config.theme = Some(theme);
            manager.config.background = Some(background);
            Ok(true)
        })?;
        Ok(())
    }

    pub fn get_config_dir(&self) -> PathBuf {
        self.config_path.parent().unwrap().to_path_buf()
    }

    pub fn set_value(&mut self, key: &str, value: &str) -> Result<()> {
        match key {
            "theme" => self.config.theme = Some(parse_value_enum(value, "theme")?),
            "output" => self.config.output = Some(parse_value_enum(value, "output")?),
            "background" => self.config.background = Some(parse_bool(value, key)?),
            "ping.count" => self.config.ping.count = Some(parse_u64(value, key)?),
            "ping.interval" => self.config.ping.interval = Some(parse_seconds(value, key)?),
            "ping.deadline" => self.config.ping.deadline = Some(parse_seconds(value, key)?),
            "ping.ttl" => self.config.ping.ttl = Some(parse_u32(value, key)?),
            "ping.timestamp" => self.config.ping.timestamp = Some(parse_bool(value, key)?),
            "ping.timestamp_format" => {
                self.config.ping.timestamp_format = Some(parse_value_enum(value, key)?)
            }
            "ping.sort" => self.config.ping.sort = Some(parse_value_enum(value, key)?),
            "ping.chart_style" => {
                self.config.ping.chart_style = Some(parse_value_enum(value, key)?)
            }
            "ping.header" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Headers {
                    header: Vec<String>,
                }
                let headers = toml::from_str::<Headers>(&format!("header = {value}"))
                    .with_context(|| format!("{key} must be a TOML array of strings"))?
                    .header;
                for header in &headers {
                    crate::utils::parse_headers(std::slice::from_ref(header))
                        .with_context(|| format!("invalid HTTP header in {key}"))?;
                }
                self.config.ping.header = Some(headers);
            }
            "ping.size" => self.config.ping.size = Some(parse_usize(value, key)?),
            "ping.timeout" => self.config.ping.timeout = Some(parse_seconds(value, key)?),
            "traceroute.max_hops" => {
                let max_hops = parse_u8(value, key)?;
                if !(1..=255).contains(&max_hops) {
                    bail!("{key} must be between 1 and 255");
                }
                self.config.traceroute.max_hops = Some(max_hops);
            }
            "traceroute.size" => self.config.traceroute.size = Some(parse_usize(value, key)?),
            "traceroute.timeout" => {
                self.config.traceroute.timeout = Some(parse_seconds(value, key)?)
            }
            "geo.token" => self.config.geo.token = Some(non_empty(value, key)?),
            "geo.ipv4_db" => self.config.geo.ipv4_db = Some(non_empty(value, key)?),
            "geo.ipv6_db" => self.config.geo.ipv6_db = Some(non_empty(value, key)?),
            _ => bail!("unknown configuration key '{key}'"),
        }
        Ok(())
    }

    pub fn delete_value(&mut self, key: &str) -> Result<bool> {
        let was_set = match key {
            "theme" => self.config.theme.take().is_some(),
            "output" => self.config.output.take().is_some(),
            "background" => self.config.background.take().is_some(),
            "ping.count" => self.config.ping.count.take().is_some(),
            "ping.interval" => self.config.ping.interval.take().is_some(),
            "ping.deadline" => self.config.ping.deadline.take().is_some(),
            "ping.ttl" => self.config.ping.ttl.take().is_some(),
            "ping.timestamp" => self.config.ping.timestamp.take().is_some(),
            "ping.timestamp_format" => self.config.ping.timestamp_format.take().is_some(),
            "ping.sort" => self.config.ping.sort.take().is_some(),
            "ping.chart_style" => self.config.ping.chart_style.take().is_some(),
            "ping.header" => self.config.ping.header.take().is_some(),
            "ping.size" => self.config.ping.size.take().is_some(),
            "ping.timeout" => self.config.ping.timeout.take().is_some(),
            "traceroute.max_hops" => self.config.traceroute.max_hops.take().is_some(),
            "traceroute.size" => self.config.traceroute.size.take().is_some(),
            "traceroute.timeout" => self.config.traceroute.timeout.take().is_some(),
            "geo.token" => self.config.geo.token.take().is_some(),
            "geo.ipv4_db" => self.config.geo.ipv4_db.take().is_some(),
            "geo.ipv6_db" => self.config.geo.ipv6_db.take().is_some(),
            _ => bail!("unknown configuration key '{key}'"),
        };
        Ok(was_set)
    }

    pub fn display_all(&self) -> String {
        let mut output = format!("Config file: {}\n\n", self.config_path.display());
        let mut previous_section = None;
        for (key, default) in CONFIG_DEFAULTS {
            let (section, field) = match key.rsplit_once('.') {
                Some((section, field)) => (Some(section), field),
                None => (None, key),
            };
            if section != previous_section {
                output.push_str(&format!("\n[{}]\n", section.unwrap()));
                previous_section = section;
            }
            let raw = self.config.value(key);
            let value = match key {
                "geo.token" => redact(self.config.geo.token.as_deref()),
                "ping.header" => {
                    display_headers(self.config.ping.header.as_deref().unwrap_or_default())
                }
                "theme" | "output" | "ping.timestamp_format" | "ping.sort" | "ping.chart_style" => {
                    quoted(raw.as_deref().unwrap_or(default))
                }
                "geo.ipv4_db" | "geo.ipv6_db" => quoted_optional(raw.as_deref()),
                _ => raw.clone().unwrap_or_else(|| default.to_owned()),
            };
            output.push_str(&format!("{field} = {value} [{}]\n", source(raw.is_some())));
        }
        output
    }

    pub fn display_one(&self, key: &str) -> Result<String> {
        let (section, field) = match key.rsplit_once('.') {
            Some((section, field)) => (Some(section), field),
            None => (None, key),
        };
        let mut current_section = None;
        let prefix = format!("{field} = ");
        for line in self.display_all().lines() {
            if let Some(name) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
            {
                current_section = Some(name);
                continue;
            }
            if current_section == section && line.starts_with(&prefix) {
                return Ok(format!("{key}{}", &line[field.len()..]));
            }
        }
        Err(anyhow!("unknown configuration key '{key}'"))
    }
}

fn enum_name(value: impl ValueEnum) -> String {
    value.to_possible_value().unwrap().get_name().to_owned()
}

pub(crate) fn encode_headers(headers: &[String]) -> String {
    toml::Value::Array(headers.iter().cloned().map(toml::Value::String).collect()).to_string()
}

fn parse_value_enum<T>(value: &str, key: &str) -> Result<T>
where
    T: clap::ValueEnum,
{
    T::from_str(value, true).map_err(|error| anyhow!("invalid value for {key}: {error}"))
}
fn parse_bool(value: &str, key: &str) -> Result<bool> {
    value
        .parse()
        .with_context(|| format!("{key} must be true or false"))
}
fn parse_seconds(value: &str, key: &str) -> Result<f64> {
    let seconds: f64 = value
        .parse()
        .with_context(|| format!("{key} must be a number of seconds"))?;
    crate::cli::parse_duration(value).map_err(|error| anyhow!("{key}: {error}"))?;
    Ok(seconds)
}
fn parse_u64(value: &str, key: &str) -> Result<u64> {
    value
        .parse()
        .with_context(|| format!("{key} must be an integer"))
}
fn parse_u32(value: &str, key: &str) -> Result<u32> {
    value
        .parse()
        .with_context(|| format!("{key} must be an integer"))
}
fn parse_u8(value: &str, key: &str) -> Result<u8> {
    value
        .parse()
        .with_context(|| format!("{key} must be an integer"))
}
fn parse_usize(value: &str, key: &str) -> Result<usize> {
    value
        .parse()
        .with_context(|| format!("{key} must be an integer"))
}
fn non_empty(value: &str, key: &str) -> Result<String> {
    if value.trim().is_empty() {
        bail!("{key} must not be empty");
    }
    Ok(value.to_owned())
}
fn source(configured: bool) -> &'static str {
    if configured { "config" } else { "default" }
}
fn quoted(value: &str) -> String {
    serde_json::to_string(value).unwrap()
}
fn quoted_optional(value: Option<&str>) -> String {
    value.map(quoted).unwrap_or_else(|| "unset".to_owned())
}
fn redact(value: Option<&str>) -> String {
    value
        .map(|_| quoted("<redacted>"))
        .unwrap_or_else(|| "unset".to_owned())
}
fn display_headers(headers: &[String]) -> String {
    if headers.is_empty() {
        return "[]".to_owned();
    }
    let values = headers
        .iter()
        .map(|header| {
            if sensitive_header(header) {
                quoted("<redacted>")
            } else {
                quoted(header)
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{values}]")
}

pub(crate) fn sensitive_header(header: &str) -> bool {
    let name = header
        .split_once(':')
        .map(|(name, _)| name.trim().to_ascii_lowercase());
    matches!(
        name.as_deref(),
        Some(
            "authorization"
                | "proxy-authorization"
                | "cookie"
                | "set-cookie"
                | "x-api-key"
                | "api-key"
        )
    )
}

fn render_unknown(output: &mut String, fields: &toml::Table) {
    for (key, value) in fields {
        output.push_str(&format!("{} = {value}\n", quoted(key)));
    }
}

fn render_config(config: &Config) -> String {
    let mut output = String::new();
    output.push_str("# TUI color theme.\n");
    output.push_str(&format!(
        "{}theme = {}\n\n",
        if config.theme.is_some() { "" } else { "# " },
        quoted(
            config
                .theme
                .unwrap_or_default()
                .to_possible_value()
                .unwrap()
                .get_name()
        )
    ));
    output.push_str("# Output mode: \"tui\", \"text\", or \"json\".\n");
    output.push_str(&format!(
        "{}output = {}\n\n",
        if config.output.is_some() { "" } else { "# " },
        quoted(
            config
                .output
                .unwrap_or_default()
                .to_possible_value()
                .unwrap()
                .get_name()
        )
    ));
    output.push_str("# Enable the selected TUI theme's background colors.\n");
    output.push_str(&format!(
        "{}background = {}\n\n",
        if config.background.is_some() {
            ""
        } else {
            "# "
        },
        config.background.unwrap_or(true)
    ));
    render_unknown(&mut output, &config.unknown);
    output.push_str("[ping]\n");
    output.push_str(&render_field(
        "# Probes sent to each resolved address.\n",
        "count",
        config.ping.count.map(|v| v.to_string()),
        Some("4"),
    ));
    output.push_str(&render_field(
        "# Seconds between probes.\n",
        "interval",
        config.ping.interval.map(|v| v.to_string()),
        Some("1.0"),
    ));
    output.push_str(&render_field(
        "# Stop after this many seconds.\n",
        "deadline",
        config.ping.deadline.map(|v| v.to_string()),
        Some("30.0"),
    ));
    output.push_str(&render_field(
        "# IP Time to Live.\n",
        "ttl",
        config.ping.ttl.map(|v| v.to_string()),
        Some("64"),
    ));
    output.push_str(&render_field(
        "# Prefix each probe result with its print time.\n",
        "timestamp",
        config.ping.timestamp.map(|v| v.to_string()),
        Some("false"),
    ));
    output.push_str(&render_field(
        "# Timestamp format: \"unix\" or \"iso\".\n",
        "timestamp_format",
        config
            .ping
            .timestamp_format
            .map(|v| quoted(v.to_possible_value().unwrap().get_name())),
        Some(&quoted(
            TimestampFormat::default()
                .to_possible_value()
                .unwrap()
                .get_name(),
        )),
    ));
    output.push_str(&render_field(
        "# Final result sort order: \"default\", \"loss\", \"avg\", or \"mdev\".\n",
        "sort",
        config
            .ping
            .sort
            .map(|v| quoted(v.to_possible_value().unwrap().get_name())),
        Some(&quoted(
            SortMode::default().to_possible_value().unwrap().get_name(),
        )),
    ));
    output.push_str(&render_field(
        "# Single-target Ping chart style: \"line\", \"braille\", or \"bar\".\n",
        "chart_style",
        config
            .ping
            .chart_style
            .map(|v| quoted(v.to_possible_value().unwrap().get_name())),
        Some(&quoted(
            PingChartStyle::default()
                .to_possible_value()
                .unwrap()
                .get_name(),
        )),
    ));
    output.push_str(&render_field(
        "# HTTP headers. Add one string per header.\n",
        "header",
        config.ping.header.as_ref().map(|v| {
            format!(
                "[{}]",
                v.iter().map(|s| quoted(s)).collect::<Vec<_>>().join(", ")
            )
        }),
        Some("[]"),
    ));
    output.push_str(&render_field(
        "# ICMP and UDP payload size in bytes.\n",
        "size",
        config.ping.size.map(|v| v.to_string()),
        Some("56"),
    ));
    output.push_str(&render_field(
        "# Seconds to wait for each response.\n",
        "timeout",
        config.ping.timeout.map(|v| v.to_string()),
        Some("1.0"),
    ));
    render_unknown(&mut output, &config.ping.unknown);
    output.push_str("\n[traceroute]\n");
    output.push_str(&render_field(
        "# Maximum number of hops.\n",
        "max_hops",
        config.traceroute.max_hops.map(|v| v.to_string()),
        Some("32"),
    ));
    output.push_str("# Total IP packet size in bytes. The default depends on address family and protocol.\n# TCP traceroute has fixed packet-size requirements.\n");
    output.push_str(&render_field(
        "",
        "size",
        config.traceroute.size.map(|v| v.to_string()),
        Some("40"),
    ));
    output.push_str(&render_field(
        "# Seconds to wait for each response.\n",
        "timeout",
        config.traceroute.timeout.map(|v| v.to_string()),
        Some("1.0"),
    ));
    render_unknown(&mut output, &config.traceroute.unknown);
    output.push_str("\n[geo]\n");
    output.push_str(&render_field(
        "# IP2Location download token.\n",
        "token",
        config.geo.token.as_ref().map(|v| quoted(v)),
        None,
    ));
    output.push_str(&render_field(
        "# IPv4 database filename.\n",
        "ipv4_db",
        config.geo.ipv4_db.as_ref().map(|v| quoted(v)),
        None,
    ));
    output.push_str(&render_field(
        "# IPv6 database filename.\n",
        "ipv6_db",
        config.geo.ipv6_db.as_ref().map(|v| quoted(v)),
        None,
    ));
    render_unknown(&mut output, &config.geo.unknown);
    output
}

fn render_field(comment: &str, key: &str, value: Option<String>, default: Option<&str>) -> String {
    let (prefix, value) = match value {
        Some(value) => ("", value),
        None => ("# ", default.unwrap_or("\"\"").to_owned()),
    };
    format!("{comment}{prefix}{key} = {value}\n")
}

#[cfg(unix)]
fn set_private_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}
#[cfg(not(unix))]
fn set_private_permissions(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_toml_round_trips() {
        let config: Config = toml::from_str(
            r#"output = "json"
[ping]
interval = 0.5
timestamp = true
chart_style = "bar"
[traceroute]
max_hops = 48
[geo]
ipv4_db = "v4.bin""#,
        )
        .unwrap();
        assert_eq!(config.output, Some(OutputMode::Json));
        assert_eq!(config.ping.interval, Some(0.5));
        assert_eq!(config.ping.timestamp, Some(true));
        assert_eq!(config.ping.chart_style, Some(PingChartStyle::Bar));
        assert_eq!(config.traceroute.max_hops, Some(48));
        assert_eq!(config.geo.ipv4_db.as_deref(), Some("v4.bin"));
    }

    #[test]
    fn legacy_flat_config_is_migrated_and_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            r#"token = "legacy-token"
ipv4_db = "v4.bin"
ipv6_db = "v6.bin"
output = "json"
theme = "nord"
background = false
tui = true
"#,
        )
        .unwrap();

        let manager = ConfigManager::from_path(path.clone()).unwrap();
        assert_eq!(manager.config.geo.token.as_deref(), Some("legacy-token"));
        assert_eq!(manager.config.geo.ipv4_db.as_deref(), Some("v4.bin"));
        assert_eq!(manager.config.geo.ipv6_db.as_deref(), Some("v6.bin"));
        assert_eq!(manager.config.output, Some(OutputMode::Json));
        assert_eq!(manager.config.theme, Some(ThemeName::Nord));
        assert_eq!(manager.config.background, Some(false));
        assert_eq!(
            manager.display_one("geo.token").unwrap(),
            "geo.token = \"<redacted>\" [config]"
        );

        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("[geo]"));
        assert!(content.contains("# Probes sent to each resolved address."));
        assert!(!content.split("[geo]").next().unwrap().contains("token ="));
        assert!(!content.contains("tui ="));
        let reloaded = ConfigManager::from_path(path).unwrap();
        assert_eq!(reloaded.config.geo.token.as_deref(), Some("legacy-token"));
        assert_eq!(reloaded.config.geo.ipv4_db.as_deref(), Some("v4.bin"));
        assert_eq!(reloaded.config.geo.ipv6_db.as_deref(), Some("v6.bin"));
    }

    #[test]
    fn legacy_fields_merge_into_partially_migrated_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            r#"token = "legacy-token"
[ping]
interval = 0.5
chart_style = "braille"
[geo]
ipv4_db = "v4.bin"
"#,
        )
        .unwrap();

        let manager = ConfigManager::from_path(path).unwrap();
        assert_eq!(manager.config.ping.interval, Some(0.5));
        assert_eq!(
            manager.config.ping.chart_style,
            Some(PingChartStyle::Braille)
        );
        assert_eq!(manager.config.geo.token.as_deref(), Some("legacy-token"));
        assert_eq!(manager.config.geo.ipv4_db.as_deref(), Some("v4.bin"));
    }

    #[test]
    fn legacy_migration_discards_unusable_fields_and_prefers_current_sections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            r#"token = "legacy-token"
ipv4_db = 123
ipv6_db = "   "
output = "invalid"
unknown = true
[ping]
interval = 0.5
timeout = -1.0
unknown_ping = "ignored"
[traceroute]
max_hops = 0
timeout = 2.0
[geo]
token = "current-token"
unknown_geo = true
"#,
        )
        .unwrap();

        let manager = ConfigManager::from_path(path.clone()).unwrap();
        assert_eq!(manager.config.output, None);
        assert_eq!(manager.config.ping.interval, Some(0.5));
        assert_eq!(manager.config.ping.timeout, None);
        assert_eq!(manager.config.traceroute.max_hops, None);
        assert_eq!(manager.config.traceroute.timeout, Some(2.0));
        assert_eq!(manager.config.geo.token.as_deref(), Some("current-token"));
        assert_eq!(manager.config.geo.ipv4_db, None);
        assert_eq!(manager.config.geo.ipv6_db, None);

        let content = std::fs::read_to_string(&path).unwrap();
        assert!(!content.contains("legacy-token"));
        let migrated: toml::Table = toml::from_str(&content).unwrap();
        assert_eq!(migrated["unknown"].as_bool(), Some(true));
        assert_eq!(migrated["ping"]["unknown_ping"].as_str(), Some("ignored"));
        assert_eq!(migrated["geo"]["unknown_geo"].as_bool(), Some(true));
        assert!(ConfigManager::from_path(path).is_ok());
    }

    #[test]
    fn unknown_fields_survive_read_set_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let content = r#""future.key" = [1, 2]
[ping]
interval = 0.5
unknown = true
[traceroute.more]
extra = 123
[geo]
custom = "private"
[[future]]
value = 1
"#;
        std::fs::write(&path, content).unwrap();
        let mut manager = ConfigManager::from_path(path.clone()).unwrap();
        assert!(manager.display_all().contains("interval = 0.5 [config]"));
        assert!(!manager.display_all().contains("private"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
        manager
            .update_value("ping.chart_style", Some("bar"))
            .unwrap();
        manager.update_value("ping.chart_style", None).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            toml::from_str::<toml::Table>(&written).unwrap(),
            toml::from_str::<toml::Table>(content).unwrap()
        );
    }

    #[test]
    fn valid_current_config_is_not_rewritten_on_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let content = "# custom comment\noutput = \"text\"\n[ping]\ninterval = 0.5\n";
        std::fs::write(&path, content).unwrap();
        let manager = ConfigManager::from_path(path.clone()).unwrap();
        assert_eq!(manager.config.output, Some(OutputMode::Text));
        assert_eq!(std::fs::read_to_string(path).unwrap(), content);
    }

    #[test]
    fn unknown_only_flat_config_is_not_migrated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "obsolete = true\n").unwrap();
        let manager = ConfigManager::from_path(path.clone()).unwrap();
        assert_eq!(manager.config.output, None);
        let content = std::fs::read_to_string(path).unwrap();
        assert_eq!(content, "obsolete = true\n");
    }

    #[test]
    fn set_and_delete_validate_keys() {
        let path = std::env::temp_dir().join(format!("pingx-config-{}.toml", std::process::id()));
        let mut manager = ConfigManager::from_path(path.clone()).unwrap();
        manager.set_value("ping.timeout", "2").unwrap();
        assert_eq!(manager.config.ping.timeout, Some(2.0));
        manager.delete_value("ping.timeout").unwrap();
        assert_eq!(manager.config.ping.timeout, None);
        assert!(manager.set_value("unknown", "1").is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn migration_write_failure_does_not_block_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "ipv4_db = 'old.bin'").unwrap();
        std::fs::create_dir(path.with_extension("toml.lock")).unwrap();
        let mut manager = ConfigManager::from_path(path).unwrap();
        assert_eq!(manager.config.geo.ipv4_db.as_deref(), Some("old.bin"));
        assert!(manager.update_value("ping.count", Some("5")).is_err());
    }

    #[test]
    fn template_keeps_examples_for_optional_values() {
        let template = render_config(&Config::default());
        assert!(template.contains("# count = 4"));
        assert!(template.contains("# deadline = 30.0"));
        assert!(template.contains("# size = 40"));
        assert!(template.contains("# chart_style = \"braille\""));
    }
    #[test]
    fn missing_file_is_read_only_and_lists_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/config.toml");
        let mut manager = ConfigManager::from_path(path.clone()).unwrap();
        assert!(manager.display_all().contains(&path.display().to_string()));
        assert_eq!(
            manager.display_one("ping.timeout").unwrap(),
            "ping.timeout = 1.0 [default]"
        );
        assert_eq!(
            manager.display_one("ping.chart_style").unwrap(),
            "ping.chart_style = \"braille\" [default]"
        );
        assert_eq!(
            manager.display_one("traceroute.size").unwrap(),
            "traceroute.size = dynamic [default]"
        );
        assert!(manager.display_one("ping.count").unwrap().contains("unset"));
        assert!(!path.exists());
        assert!(!manager.update_value("ping.timeout", None).unwrap());
        assert!(!path.exists());
    }

    #[test]
    fn all_fields_survive_template_write_and_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/config.toml");
        let mut manager = ConfigManager::from_path(path.clone()).unwrap();
        let values = [
            ("theme", "nord"),
            ("output", "json"),
            ("background", "false"),
            ("ping.count", "8"),
            ("ping.interval", "0.5"),
            ("ping.deadline", "30"),
            ("ping.ttl", "42"),
            ("ping.timestamp", "true"),
            ("ping.timestamp_format", "iso"),
            ("ping.sort", "mdev"),
            ("ping.chart_style", "braille"),
            ("ping.header", r#"["User-Agent: pingx", "Accept: */*"]"#),
            ("ping.size", "72"),
            ("ping.timeout", "2"),
            ("traceroute.max_hops", "48"),
            ("traceroute.size", "60"),
            ("traceroute.timeout", "3"),
            ("geo.token", "private-token"),
            ("geo.ipv4_db", "v4.bin"),
            ("geo.ipv6_db", "v6.bin"),
        ];
        for (key, value) in values {
            manager.update_value(key, Some(value)).unwrap();
            let loaded = ConfigManager::from_path(path.clone()).unwrap();
            assert!(
                loaded.display_one(key).unwrap().ends_with("[config]"),
                "{key}"
            );
        }
        let loaded = ConfigManager::from_path(path.clone()).unwrap();
        assert_eq!(
            loaded.config.ping.timestamp_format,
            Some(TimestampFormat::Iso)
        );
        assert_eq!(loaded.config.ping.header.as_ref().unwrap().len(), 2);
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("# Maximum number of hops."));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        manager.update_value("ping.header", Some("[]")).unwrap();
        assert_eq!(manager.config.ping.header, Some(Vec::new()));
        for (key, _) in values {
            assert!(manager.update_value(key, None).unwrap());
            assert!(
                ConfigManager::from_path(path.clone())
                    .unwrap()
                    .display_one(key)
                    .unwrap()
                    .ends_with("[default]")
            );
        }
    }

    #[test]
    fn invalid_values_do_not_change_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut manager = ConfigManager::from_path(path.clone()).unwrap();
        manager.update_value("ping.timeout", Some("2")).unwrap();
        let before = std::fs::read(&path).unwrap();
        for (key, value) in [
            ("ping.timeout", "nan"),
            ("ping.interval", "1e300"),
            ("ping.deadline", "1e-10"),
            ("traceroute.timeout", "0"),
            ("ping.count", "-1"),
            ("ping.ttl", "1.5"),
            ("ping.size", "no"),
            ("traceroute.max_hops", "0"),
            ("traceroute.max_hops", "256"),
            ("output", "yaml"),
            ("theme", "unknown"),
            ("ping.sort", "unknown"),
            ("ping.chart_style", "sparkline"),
            ("background", "yes"),
            ("geo.token", " "),
            ("geo.ipv4_db", ""),
            ("ping.header", "[1]"),
            ("ping.header", r#"["bad header"]"#),
            ("quiet", "true"),
        ] {
            assert!(
                manager.update_value(key, Some(value)).is_err(),
                "{key}={value}"
            );
            assert_eq!(std::fs::read(&path).unwrap(), before);
        }
        assert!(manager.update_value("unknown", None).is_err());
    }

    #[test]
    fn manually_edited_values_receive_semantic_validation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for content in [
            "[ping]\ninterval = nan",
            "[ping]\ntimeout = -1.0",
            "[ping]\ndeadline = 1e300",
            "[ping]\ninterval = 1e-10",
            "[traceroute]\nmax_hops = 0",
            "[geo]\ntoken = \"\"",
            "[ping]\nheader = [\"invalid\"]",
            "[ping]\nchart_style = \"sparkline\"",
        ] {
            std::fs::write(&path, content).unwrap();
            assert!(ConfigManager::from_path(path.clone()).is_err(), "{content}");
        }
    }

    #[test]
    fn sensitive_values_are_redacted_in_both_views() {
        let dir = tempfile::tempdir().unwrap();
        let mut manager = ConfigManager::from_path(dir.path().join("config.toml")).unwrap();
        manager.set_value("geo.token", "token-secret").unwrap();
        manager.set_value("ping.header", r#"["authorization: Bearer auth-secret", "Cookie: cookie-secret", "Proxy-Authorization: proxy-secret", "User-Agent: visible"]"#).unwrap();
        let all = manager.display_all();
        let one = manager.display_one("ping.header").unwrap();
        for text in [&all, &one] {
            for secret in [
                "token-secret",
                "auth-secret",
                "cookie-secret",
                "proxy-secret",
            ] {
                assert!(!text.contains(secret), "{secret}");
            }
            assert!(text.contains("<redacted>"));
            assert!(text.contains("User-Agent: visible"));
        }
        assert_eq!(
            manager.display_one("geo.token").unwrap(),
            "geo.token = \"<redacted>\" [config]"
        );
    }

    #[test]
    fn concurrent_updates_preserve_distinct_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let handles = [
            ("ping.timeout", "2"),
            ("ping.interval", "0.5"),
            ("geo.token", "secret"),
        ]
        .into_iter()
        .map(|(key, value)| {
            let path = path.clone();
            std::thread::spawn(move || {
                ConfigManager::from_path(path)
                    .unwrap()
                    .update_value(key, Some(value))
                    .unwrap();
            })
        })
        .collect::<Vec<_>>();
        for handle in handles {
            handle.join().unwrap();
        }
        let config = ConfigManager::from_path(path).unwrap().config;
        assert_eq!(config.ping.timeout, Some(2.0));
        assert_eq!(config.ping.interval, Some(0.5));
        assert_eq!(config.geo.token.as_deref(), Some("secret"));
    }

    #[test]
    fn failed_atomic_replacement_cleans_up_the_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut manager = ConfigManager::from_path(path.clone()).unwrap();
        manager.set_value("output", "text").unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("sentinel"), "unchanged").unwrap();
        assert!(manager.save().is_err());
        assert_eq!(
            std::fs::read_to_string(path.join("sentinel")).unwrap(),
            "unchanged"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
