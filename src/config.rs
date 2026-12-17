use crate::cli::{OutputMode, ThemeName};
use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Config {
    pub token: Option<String>,
    pub ipv4_db: Option<String>,
    pub ipv6_db: Option<String>,
    #[serde(default)]
    pub output: OutputMode,
    #[serde(default)]
    pub theme: ThemeName,
    #[serde(default = "default_background")]
    pub background: bool,
}

fn default_background() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            token: None,
            ipv4_db: None,
            ipv6_db: None,
            output: OutputMode::default(),
            theme: ThemeName::default(),
            background: default_background(),
        }
    }
}

pub struct ConfigManager {
    config_path: PathBuf,
    pub config: Config,
}

impl ConfigManager {
    pub fn new() -> Result<Self> {
        let config_dir = dirs::home_dir()
            .ok_or_else(|| anyhow!("Could not find home directory"))?
            .join(".config")
            .join("pingx");

        if !config_dir.exists() {
            std::fs::create_dir_all(&config_dir).context("Failed to create config directory")?;
        }

        let config_path = config_dir.join("config.toml");
        let config = if config_path.exists() {
            let content =
                std::fs::read_to_string(&config_path).context("Failed to read config.toml")?;
            toml::from_str(&content).context("Failed to parse config.toml")?
        } else {
            Config::default()
        };

        Ok(Self {
            config_path,
            config,
        })
    }

    pub fn save(&self) -> Result<()> {
        let content = toml::to_string(&self.config).context("Failed to serialize config")?;
        std::fs::write(&self.config_path, content).context("Failed to write config.toml")?;
        Ok(())
    }

    pub fn save_theme(theme: ThemeName, background: bool) -> Result<()> {
        let mut manager = Self::new()?;
        manager.config.theme = theme;
        manager.config.background = background;
        manager.save()
    }

    pub fn get_config_dir(&self) -> PathBuf {
        self.config_path.parent().unwrap().to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_defaults() {
        let config = Config::default();
        assert!(config.token.is_none());
        assert!(config.ipv4_db.is_none());
        assert!(config.ipv6_db.is_none());
        assert_eq!(config.output, OutputMode::Tui);
        assert!(config.background);
    }

    #[test]
    fn test_config_toml_serialization() {
        let config = Config {
            token: Some("test_token".to_string()),
            ipv4_db: Some("v4.bin".to_string()),
            ipv6_db: None,
            output: OutputMode::Json,
            theme: ThemeName::CatppuccinMocha,
            background: false,
        };

        let toml_str = toml::to_string(&config).unwrap();
        assert!(toml_str.contains("token = \"test_token\""));
        assert!(toml_str.contains("ipv4_db = \"v4.bin\""));
        assert!(toml_str.contains("output = \"json\""));
        assert!(!toml_str.contains("ipv6_db")); // None fields are skipped by default or handled cleanly

        let loaded: Config = toml::from_str(&toml_str).unwrap();
        assert_eq!(loaded.token, Some("test_token".to_string()));
        assert_eq!(loaded.ipv4_db, Some("v4.bin".to_string()));
        assert_eq!(loaded.ipv6_db, None);
        assert_eq!(loaded.output, OutputMode::Json);
        assert_eq!(loaded.theme, ThemeName::CatppuccinMocha);
        assert!(!loaded.background);
        assert!(toml_str.contains(r#"theme = "catppuccin-mocha""#));
        assert!(toml_str.contains("background = false"));
    }

    #[test]
    fn theme_defaults_and_validation() {
        let old: Config = toml::from_str(r#"output = "text""#).unwrap();
        assert_eq!(old.theme, ThemeName::Default);
        assert!(old.background);
        assert!(toml::from_str::<Config>(r#"theme = "unknown""#).is_err());
    }

    #[test]
    fn config_without_output_defaults_to_tui() {
        let loaded: Config = toml::from_str("token = \"old\"\n").unwrap();
        assert_eq!(loaded.output, OutputMode::Tui);
    }

    #[test]
    fn legacy_tui_field_is_ignored() {
        let loaded: Config = toml::from_str("tui = true\n").unwrap();
        assert_eq!(loaded.output, OutputMode::Tui);
    }

    #[test]
    fn output_accepts_all_supported_modes() {
        for (value, expected) in [
            ("tui", OutputMode::Tui),
            ("text", OutputMode::Text),
            ("json", OutputMode::Json),
        ] {
            let loaded: Config = toml::from_str(&format!("output = \"{value}\"\n")).unwrap();
            assert_eq!(loaded.output, expected);
        }
    }
}
