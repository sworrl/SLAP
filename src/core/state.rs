use chrono::Local;
use serde::{Deserialize, Serialize};

use crate::parser::PenaltySlot;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameState {
    #[serde(rename = "home")]
    pub home_score: u32,
    #[serde(rename = "away")]
    pub away_score: u32,
    pub home_name: String,
    pub away_name: String,
    pub home_shots: u32,
    pub away_shots: u32,
    pub period: String,
    pub clock: String,
    pub clock_tenths: Option<String>,
    pub shot_clock: Option<String>,
    pub home_penalties: Vec<u32>,
    pub away_penalties: Vec<u32>,
    pub home_penalty_details: Vec<PenaltySlot>,
    pub away_penalty_details: Vec<PenaltySlot>,
    pub protocol_variant: Option<String>,
    pub last_goal: Option<String>,
    pub last_update: Option<String>,
}

impl Default for GameState {
    fn default() -> Self {
        Self {
            home_score: 0,
            away_score: 0,
            home_name: "HOME".to_string(),
            away_name: "AWAY".to_string(),
            home_shots: 0,
            away_shots: 0,
            period: "1".to_string(),
            clock: "20:00".to_string(),
            clock_tenths: None,
            shot_clock: None,
            home_penalties: Vec::new(),
            away_penalties: Vec::new(),
            home_penalty_details: Vec::new(),
            away_penalty_details: Vec::new(),
            protocol_variant: None,
            last_goal: None,
            last_update: None,
        }
    }
}

impl GameState {
    pub fn touch(&mut self) {
        self.last_update = Some(Local::now().to_rfc3339());
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemSnapshot {
    pub game: GameState,
    pub bug_visible: bool,
    pub replay_active: bool,
    pub serial_connected: bool,
    pub caspar_connected: bool,
    pub simulator_running: bool,
}

#[derive(Debug, Clone)]
pub struct SystemState {
    pub game: GameState,
    pub bug_visible: bool,
    pub replay_active: bool,
    pub serial_connected: bool,
    pub caspar_connected: bool,
    pub simulator_running: bool,
}

impl Default for SystemState {
    fn default() -> Self {
        Self {
            game: GameState::default(),
            bug_visible: true,
            replay_active: false,
            serial_connected: false,
            caspar_connected: false,
            simulator_running: false,
        }
    }
}

impl SystemState {
    pub fn snapshot(&self) -> SystemSnapshot {
        SystemSnapshot {
            game: self.game.clone(),
            bug_visible: self.bug_visible,
            replay_active: self.replay_active,
            serial_connected: self.serial_connected,
            caspar_connected: self.caspar_connected,
            simulator_running: self.simulator_running,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RosterPlayer {
    pub number: String,
    pub name: String,
    #[serde(default = "default_pos")]
    pub position: String,
    #[serde(default)]
    pub goals: u32,
    #[serde(default)]
    pub assists: u32,
}

fn default_pos() -> String { "F".to_string() }

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TeamRoster {
    #[serde(default)]
    pub players: Vec<RosterPlayer>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RosterData {
    #[serde(default)]
    pub home: TeamRoster,
    #[serde(default)]
    pub away: TeamRoster,
}

#[derive(Debug, Clone, Serialize)]
pub struct WsEvent {
    pub event: String,
    pub data: serde_json::Value,
}

impl WsEvent {
    pub fn new(event: impl Into<String>, data: impl Serialize) -> Self {
        Self {
            event: event.into(),
            data: serde_json::to_value(data).unwrap_or(serde_json::Value::Null),
        }
    }
}
