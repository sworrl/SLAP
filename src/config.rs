use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SerialConfig {
    #[serde(default = "default_serial_port")]
    pub port: String,
    #[serde(default = "default_baudrate")]
    pub baudrate: u32,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_protocol_mode")]
    pub protocol_mode: String,
}

fn default_serial_port() -> String {
    if cfg!(windows) {
        "COM3".to_string()
    } else {
        "/dev/ttyUSB0".to_string()
    }
}
fn default_baudrate() -> u32 { 9600 }
fn default_timeout_ms() -> u64 { 100 }
fn default_protocol_mode() -> String { "auto".to_string() }

impl Default for SerialConfig {
    fn default() -> Self {
        Self {
            port: default_serial_port(),
            baudrate: default_baudrate(),
            timeout_ms: default_timeout_ms(),
            protocol_mode: default_protocol_mode(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CasparConfig {
    #[serde(default = "default_caspar_host")]
    pub host: String,
    #[serde(default = "default_caspar_port")]
    pub port: u16,
    #[serde(default = "default_caspar_channel")]
    pub channel: u32,
    #[serde(default = "default_caspar_layer")]
    pub layer: u32,
    #[serde(default)]
    pub enabled: bool,
}

fn default_caspar_host() -> String { "127.0.0.1".to_string() }
fn default_caspar_port() -> u16 { 5250 }
fn default_caspar_channel() -> u32 { 1 }
fn default_caspar_layer() -> u32 { 10 }

impl Default for CasparConfig {
    fn default() -> Self {
        Self {
            host: default_caspar_host(),
            port: default_caspar_port(),
            channel: default_caspar_channel(),
            layer: default_caspar_layer(),
            enabled: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebConfig {
    #[serde(default = "default_web_host")]
    pub host: String,
    #[serde(default = "default_web_port")]
    pub port: u16,
    #[serde(default)]
    pub debug: bool,
}

fn default_web_host() -> String { "0.0.0.0".to_string() }
fn default_web_port() -> u16 { 8080 }

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            host: default_web_host(),
            port: default_web_port(),
            debug: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_period_seconds")]
    pub period_seconds: u32,
    #[serde(default = "default_goal_min")]
    pub goal_interval_min: u32,
    #[serde(default = "default_goal_max")]
    pub goal_interval_max: u32,
    #[serde(default = "default_speed_mult")]
    pub speed_multiplier: f64,
}

fn default_period_seconds() -> u32 { 1200 }
fn default_goal_min() -> u32 { 25 }
fn default_goal_max() -> u32 { 75 }
fn default_speed_mult() -> f64 { 10.0 }

impl Default for SimulatorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            period_seconds: default_period_seconds(),
            goal_interval_min: default_goal_min(),
            goal_interval_max: default_goal_max(),
            speed_multiplier: default_speed_mult(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamConfig {
    pub name: String,
    pub short_name: String,
    #[serde(default)]
    pub logo: String,
    #[serde(alias = "color", default = "default_primary")]
    pub primary_color: String,
    #[serde(default = "default_secondary")]
    pub secondary_color: String,
}

fn default_primary() -> String { "#1d6ce0".to_string() }
fn default_secondary() -> String { "#0f3f8f".to_string() }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamsPair {
    pub home: TeamConfig,
    pub away: TeamConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub serial: SerialConfig,
    #[serde(default)]
    pub caspar: CasparConfig,
    #[serde(default)]
    pub web: WebConfig,
    #[serde(default)]
    pub simulator: SimulatorConfig,
    #[serde(default = "default_home_team")]
    pub home_team: TeamConfig,
    #[serde(default = "default_away_team")]
    pub away_team: TeamConfig,
    #[serde(default)]
    pub debug: bool,
}

fn default_home_team() -> TeamConfig {
    TeamConfig {
        name: "HOME".to_string(),
        short_name: "HOM".to_string(),
        logo: "home.svg".to_string(),
        primary_color: "#1d6ce0".to_string(),
        secondary_color: "#0f3f8f".to_string(),
    }
}

fn default_away_team() -> TeamConfig {
    TeamConfig {
        name: "AWAY".to_string(),
        short_name: "AWY".to_string(),
        logo: "away.svg".to_string(),
        primary_color: "#dc2626".to_string(),
        secondary_color: "#8b1414".to_string(),
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            serial: SerialConfig::default(),
            caspar: CasparConfig::default(),
            web: WebConfig::default(),
            simulator: SimulatorConfig::default(),
            home_team: default_home_team(),
            away_team: default_away_team(),
            debug: false,
        }
    }
}

impl Config {
    pub fn load(path: Option<&Path>) -> Self {
        Self::load_with_root(path, Path::new("."))
    }

    pub fn load_with_root(path: Option<&Path>, root_dir: &Path) -> Self {
        let mut cfg = Config::default();
        if let Some(p) = path {
            if p.is_file() {
                if let Ok(raw) = std::fs::read_to_string(p) {
                    if let Ok(parsed) = serde_json::from_str::<Config>(&raw) {
                        cfg = parsed;
                    }
                }
            }
        } else if let Some(raw) = crate::embedded::read_config_str(root_dir, "default.json") {
            if let Ok(parsed) = serde_json::from_str::<Config>(&raw) {
                cfg = parsed;
            }
        }
        if cfg.serial.port.trim().is_empty()
            || (cfg!(not(windows)) && cfg.serial.port.trim().to_ascii_uppercase().starts_with("COM"))
        {
            cfg.serial.port = default_serial_port();
        }
        if let Ok(v) = std::env::var("SLAP_SERIAL_PORT") {
            if !v.is_empty() { cfg.serial.port = v; }
        }
        if let Ok(v) = std::env::var("SLAP_SERIAL_BAUDRATE") {
            if let Ok(b) = v.parse::<u32>() { cfg.serial.baudrate = b; }
        }
        if let Ok(v) = std::env::var("SLAP_PROTOCOL_MODE") {
            if !v.is_empty() { cfg.serial.protocol_mode = v; }
        }
        if let Ok(v) = std::env::var("SLAP_CASPAR_HOST") {
            if !v.is_empty() { cfg.caspar.host = v; }
        }
        if let Ok(v) = std::env::var("SLAP_CASPAR_PORT") {
            if let Ok(p) = v.parse::<u16>() { cfg.caspar.port = p; }
        }
        if let Ok(v) = std::env::var("SLAP_CASPAR_ENABLED") {
            cfg.caspar.enabled = matches!(v.to_lowercase().as_str(), "true" | "1" | "yes");
        }
        if let Ok(v) = std::env::var("SLAP_WEB_PORT") {
            if let Ok(p) = v.parse::<u16>() { cfg.web.port = p; }
        }
        if let Ok(v) = std::env::var("SLAP_SIMULATOR") {
            cfg.simulator.enabled = matches!(v.to_lowercase().as_str(), "true" | "1" | "yes");
        }
        if let Ok(v) = std::env::var("SLAP_DEBUG") {
            cfg.debug = matches!(v.to_lowercase().as_str(), "true" | "1" | "yes");
        }
        cfg
    }
}
