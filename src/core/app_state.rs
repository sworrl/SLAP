use chrono::Utc;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;
use tokio::sync::broadcast;

use crate::config::Config;
use crate::core::hockey::{HockeyEvent, HockeyLogic};
use crate::core::state::{RosterData, SystemState, WsEvent};
use crate::db::Database;
use crate::output::CasparClient;
use crate::parser::{MP70Parser, PenaltySlot, ProtocolMode};

#[derive(Debug, Clone, Serialize, Default)]
pub struct ReplayStatus {
    pub active: bool,
    pub paused: bool,
    pub file: Option<String>,
    pub frame_index: usize,
    pub total_frames: usize,
    pub progress_pct: f64,
    pub speed: f64,
    pub loop_replay: bool,
    pub protocol_mode: String,
    pub detected_variant: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RecordingStatus {
    pub recording: bool,
    pub path: Option<String>,
    pub bytes_recorded: u64,
}

pub struct RecorderState {
    pub active: bool,
    pub path: Option<String>,
    pub bytes_recorded: u64,
    pub file: Option<File>,
}

impl Default for RecorderState {
    fn default() -> Self {
        Self {
            active: false,
            path: None,
            bytes_recorded: 0,
            file: None,
        }
    }
}

impl RecorderState {
    pub fn status(&self) -> RecordingStatus {
        RecordingStatus {
            recording: self.active,
            path: self.path.clone(),
            bytes_recorded: self.bytes_recorded,
        }
    }

    pub fn write_bytes(&mut self, data: &[u8]) {
        if self.active {
            if let Some(f) = &mut self.file {
                if f.write_all(data).is_ok() {
                    let _ = f.flush();
                    self.bytes_recorded += data.len() as u64;
                }
            }
        }
    }
}

pub struct ReplayRuntime {
    pub status: ReplayStatus,
    pub stop_flag: Option<Arc<AtomicBool>>,
    pub pause_flag: Option<Arc<AtomicBool>>,
    pub speed_bits: Option<Arc<Mutex<f64>>>,
    pub seek_req: Option<Arc<Mutex<Option<usize>>>>,
    pub frames: Vec<(f64, Vec<u8>)>,
}

impl Default for ReplayRuntime {
    fn default() -> Self {
        Self {
            status: ReplayStatus {
                speed: 1.0,
                loop_replay: true,
                protocol_mode: "auto".to_string(),
                ..Default::default()
            },
            stop_flag: None,
            pause_flag: None,
            speed_bits: None,
            seek_req: None,
            frames: Vec::new(),
        }
    }
}

pub struct SerialRuntime {
    pub stop_flag: Option<Arc<AtomicBool>>,
    pub reader_active: bool,
}

impl Default for SerialRuntime {
    fn default() -> Self {
        Self {
            stop_flag: None,
            reader_active: false,
        }
    }
}

pub struct SimRuntime {
    pub stop_flag: Option<Arc<AtomicBool>>,
}

impl Default for SimRuntime {
    fn default() -> Self {
        Self { stop_flag: None }
    }
}

pub struct FpsTracker {
    stamps: VecDeque<Instant>,
}

impl Default for FpsTracker {
    fn default() -> Self {
        Self {
            stamps: VecDeque::with_capacity(256),
        }
    }
}

impl FpsTracker {
    pub fn tick(&mut self) {
        let now = Instant::now();
        self.stamps.push_back(now);
        while let Some(&front) = self.stamps.front() {
            if now.duration_since(front).as_secs_f64() > 2.0 {
                self.stamps.pop_front();
            } else {
                break;
            }
        }
    }

    pub fn rate(&mut self) -> f64 {
        let now = Instant::now();
        while let Some(&front) = self.stamps.front() {
            if now.duration_since(front).as_secs_f64() > 2.0 {
                self.stamps.pop_front();
            } else {
                break;
            }
        }
        (self.stamps.len() as f64) / 2.0
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PossessionTouch {
    pub team: String,
    pub number: String,
    pub name: String,
    pub source: String,
    pub confidence: f32,
    pub updated_at_ms: i64,
    #[serde(skip)]
    pub touched_instant: Option<Instant>,
}

pub struct PossessionTracker {
    pub enabled: bool,
    pub ttl_secs: u64,
    pub min_confidence: f32,
    pub current: Option<PossessionTouch>,
    pub recent_touches: VecDeque<PossessionTouch>,
}

impl Default for PossessionTracker {
    fn default() -> Self {
        Self {
            enabled: true,
            ttl_secs: 15,
            min_confidence: 0.50,
            current: None,
            recent_touches: VecDeque::with_capacity(8),
        }
    }
}

impl PossessionTracker {
    pub fn set_touch(
        &mut self,
        team: &str,
        number: &str,
        name: &str,
        source: &str,
        confidence: f32,
        ttl_override: Option<u64>,
    ) -> bool {
        let norm_team = team.trim().to_ascii_lowercase();
        if norm_team != "home" && norm_team != "away" {
            return false;
        }
        let norm_src = if source.trim().is_empty() {
            "manual".to_string()
        } else {
            source.trim().to_ascii_lowercase()
        };
        let clamped_conf = confidence.clamp(0.0, 1.0);
        if norm_src == "vision" && clamped_conf < self.min_confidence {
            return false;
        }
        if let Some(t) = ttl_override {
            self.ttl_secs = t.clamp(3, 120);
        }
        let touch = PossessionTouch {
            team: norm_team.clone(),
            number: number.trim().to_string(),
            name: name.trim().to_string(),
            source: norm_src,
            confidence: clamped_conf,
            updated_at_ms: Utc::now().timestamp_millis(),
            touched_instant: Some(Instant::now()),
        };

        let same_as_front = self
            .recent_touches
            .front()
            .map(|f| f.team == touch.team && f.number == touch.number)
            .unwrap_or(false);
        if same_as_front {
            if let Some(f) = self.recent_touches.front_mut() {
                *f = touch.clone();
            }
        } else {
            self.recent_touches.push_front(touch.clone());
            while self.recent_touches.len() > 6 {
                self.recent_touches.pop_back();
            }
        }
        self.current = Some(touch);
        true
    }

    pub fn clear(&mut self) {
        self.current = None;
        self.recent_touches.clear();
    }

    fn compute_assists(&self, team: &str, scorer_num: &str) -> Vec<String> {
        let assist_window = (self.ttl_secs + 12) as f64;
        let mut out = Vec::new();
        for t in &self.recent_touches {
            if t.team != team || t.number == scorer_num {
                continue;
            }
            if let Some(inst) = t.touched_instant {
                if inst.elapsed().as_secs_f64() > assist_window {
                    continue;
                }
            }
            let formatted = if t.name.is_empty() {
                format!("#{}", t.number)
            } else {
                format!("#{} {}", t.number, t.name)
            };
            if !out.contains(&formatted) {
                out.push(formatted);
            }
            if out.len() >= 2 {
                break;
            }
        }
        out
    }

    pub fn is_fresh_now(&self) -> (bool, f64) {
        let Some(cur) = &self.current else {
            return (false, 0.0);
        };
        let Some(inst) = cur.touched_instant else {
            return (false, 0.0);
        };
        let elapsed = inst.elapsed().as_secs_f64();
        let ttl = self.ttl_secs as f64;
        if elapsed <= ttl {
            (true, (ttl - elapsed).max(0.0))
        } else {
            (false, 0.0)
        }
    }

    pub fn snapshot(&self) -> Value {
        let (is_fresh, rem) = self.is_fresh_now();
        let assists = if is_fresh {
            if let Some(cur) = &self.current {
                self.compute_assists(&cur.team, &cur.number)
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        json!({
            "enabled": self.enabled,
            "ttl_secs": self.ttl_secs,
            "min_confidence": self.min_confidence,
            "is_fresh": is_fresh,
            "remaining_secs": (rem * 10.0).round() / 10.0,
            "current": self.current,
            "assists_preview": assists,
            "recent_touches": self.recent_touches
        })
    }

    pub fn resolve_goal_attribution(
        &mut self,
        scoring_team: &str,
    ) -> Option<(String, String, Vec<String>, String)> {
        if !self.enabled {
            return None;
        }
        let (is_fresh, _) = self.is_fresh_now();
        if !is_fresh {
            return None;
        }
        let cur = self.current.as_ref()?.clone();
        if cur.team != scoring_team {
            return None;
        }
        let assists = self.compute_assists(&cur.team, &cur.number);
        let res = (cur.number.clone(), cur.name.clone(), assists, cur.source.clone());
        self.clear();
        Some(res)
    }
}

pub struct AppState {
    pub config: RwLock<Config>,
    pub system: RwLock<SystemState>,
    pub parser: Mutex<MP70Parser>,
    pub hockey: Mutex<HockeyLogic>,
    pub possession: Mutex<PossessionTracker>,
    pub roster: RwLock<RosterData>,
    pub db: Mutex<Database>,
    pub caspar: Mutex<CasparClient>,
    pub ws_tx: broadcast::Sender<WsEvent>,
    pub replay: Mutex<ReplayRuntime>,
    pub serial: Mutex<SerialRuntime>,
    pub sim: Mutex<SimRuntime>,
    pub recorder: Mutex<RecorderState>,
    pub fps: Mutex<FpsTracker>,
    pub root_dir: PathBuf,
    pub shutdown_tx: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    pub shutdown_token: Mutex<Option<String>>,
}

impl AppState {
    pub fn new(config: Config, db: Database, root_dir: PathBuf) -> Arc<Self> {
        let (ws_tx, _) = broadcast::channel(256);
        let proto = ProtocolMode::from_str_opt(&config.serial.protocol_mode).unwrap_or(ProtocolMode::Auto);
        let roster = load_roster_from_root(&root_dir);
        let caspar = CasparClient::new(
            config.caspar.host.clone(),
            config.caspar.port,
            config.caspar.channel,
            config.caspar.layer,
            config.caspar.enabled,
        );
        let mut sys = SystemState::default();
        sys.game.home_name = config.home_team.name.clone();
        sys.game.away_name = config.away_team.name.clone();

        Arc::new(Self {
            config: RwLock::new(config),
            system: RwLock::new(sys),
            parser: Mutex::new(MP70Parser::new(proto)),
            hockey: Mutex::new(HockeyLogic::new()),
            possession: Mutex::new(PossessionTracker::default()),
            roster: RwLock::new(roster),
            db: Mutex::new(db),
            caspar: Mutex::new(caspar),
            ws_tx,
            replay: Mutex::new(ReplayRuntime::default()),
            serial: Mutex::new(SerialRuntime::default()),
            sim: Mutex::new(SimRuntime::default()),
            recorder: Mutex::new(RecorderState::default()),
            fps: Mutex::new(FpsTracker::default()),
            root_dir,
            shutdown_tx: Mutex::new(None),
            shutdown_token: Mutex::new(std::env::var("SLAP_SHUTDOWN_TOKEN").ok().filter(|s| !s.is_empty())),
        })
    }

    pub fn request_shutdown(&self) -> bool {
        if let Some(tx) = self.shutdown_tx.lock().unwrap().take() {
            let _ = tx.send(());
            true
        } else {
            false
        }
    }

    pub fn emit(&self, event: impl Into<String>, data: impl Serialize) {
        let _ = self.ws_tx.send(WsEvent::new(event, data));
    }

    pub fn broadcast_state(&self) {
        let snap = self.system.read().unwrap().snapshot();
        self.emit("state_update", snap);
    }

    pub fn lookup_player_name(&self, side: &str, number: &str) -> Option<String> {
        let roster = self.roster.read().unwrap();
        let team = if side == "home" { &roster.home } else { &roster.away };
        team.players
            .iter()
            .find(|p| p.number == number)
            .map(|p| p.name.clone())
    }
}

pub fn load_roster_from_root(root_dir: &Path) -> RosterData {
    let user_roster = crate::embedded::user_data_dir().join("roster.json");
    if user_roster.is_file() {
        if let Ok(raw) = std::fs::read_to_string(&user_roster) {
            if let Ok(r) = serde_json::from_str::<RosterData>(&raw) {
                return r;
            }
        }
    }
    if let Some(raw) = crate::embedded::read_config_str(root_dir, "roster.json") {
        if let Ok(r) = serde_json::from_str::<RosterData>(&raw) {
            return r;
        }
    }
    RosterData::default()
}

pub fn load_roster_from_disk(path: &Path) -> RosterData {
    if path.is_file() {
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Ok(r) = serde_json::from_str::<RosterData>(&raw) {
                return r;
            }
        }
    }
    RosterData::default()
}

pub fn save_roster_to_disk(path: &Path, roster: &RosterData) -> Result<(), String> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(roster).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

#[derive(Serialize)]
struct OverlayPenaltyItem {
    slot: u8,
    number: String,
    name: String,
    #[serde(rename = "type")]
    pen_type: String,
    #[serde(rename = "timeRemaining")]
    time_remaining: u32,
}

fn enrich_penalties(app: &AppState, side: &str, details: &[PenaltySlot]) -> Vec<OverlayPenaltyItem> {
    details
        .iter()
        .filter(|d| d.seconds > 0)
        .map(|d| {
            let num = d.player.clone().unwrap_or_else(|| "00".to_string());
            let name = d
                .player
                .as_deref()
                .and_then(|n| app.lookup_player_name(side, n))
                .unwrap_or_else(|| {
                    if let Some(n) = &d.player {
                        format!("Player #{}", n)
                    } else {
                        "Penalty".to_string()
                    }
                });
            OverlayPenaltyItem {
                slot: d.slot,
                number: num,
                name,
                pen_type: "PENALTY".to_string(),
                time_remaining: d.seconds,
            }
        })
        .collect()
}

pub fn apply_mp70_packet(app: &AppState, packet: &[u8], emit_goal_splash: bool) {
    if let Ok(mut fps) = app.fps.lock() {
        fps.tick();
    }

    let (parsed, clock_changed, c_clock, c_period, c_tenths, c_sc, recent_top) = {
        let mut parser = app.parser.lock().unwrap();
        let prev_top_time = parser.recent_frames.front().map(|f| (f.time.clone(), f.summary.clone()));
        let gd = parser.parse(packet);
        let new_top = parser.recent_frames.front().cloned();
        let changed_entry = match (prev_top_time, &new_top) {
            (Some(old), Some(cur)) if old == (cur.time.clone(), cur.summary.clone()) => None,
            _ => new_top,
        };
        (
            gd,
            parser.clock_changed,
            parser.last_clock.clone(),
            parser.last_period.clone(),
            parser.last_tenths.clone(),
            parser.last_shot_clock.clone(),
            changed_entry,
        )
    };

    if let Some(entry) = recent_top {
        app.emit("serial_frame", entry);
    }

    let Some(gd) = parsed else {
        if clock_changed {
            {
                let mut sys = app.system.write().unwrap();
                sys.game.clock = c_clock;
                sys.game.period = c_period;
                sys.game.clock_tenths = c_tenths;
                sys.game.shot_clock = c_sc;
                sys.game.touch();
            }
            app.broadcast_state();
        }
        return;
    };

    let goal_side: Option<&'static str> = {
        let mut hk = app.hockey.lock().unwrap();
        match hk.process_update(gd.home_score, gd.away_score, &gd.period) {
            Some(HockeyEvent::GoalHome) => Some("HOME"),
            Some(HockeyEvent::GoalAway) => Some("AWAY"),
            _ => None,
        }
    };

    let (home_name, away_name, home_shots, away_shots) = {
        let mut sys = app.system.write().unwrap();
        sys.game.home_score = gd.home_score;
        sys.game.away_score = gd.away_score;
        sys.game.period = gd.period.clone();
        sys.game.clock = gd.clock.clone();
        sys.game.clock_tenths = gd.clock_tenths.clone();
        sys.game.shot_clock = gd.shot_clock.clone();
        sys.game.home_penalties = gd.home_penalties.clone();
        sys.game.away_penalties = gd.away_penalties.clone();
        sys.game.home_penalty_details = gd.home_penalty_details.clone();
        sys.game.away_penalty_details = gd.away_penalty_details.clone();
        sys.game.protocol_variant = gd.protocol_variant.clone();
        if let Some(hs) = gd.home_shots {
            sys.game.home_shots = hs;
        }
        if let Some(aws) = gd.away_shots {
            sys.game.away_shots = aws;
        }
        if let Some(side) = goal_side {
            sys.game.last_goal = Some(side.to_string());
        }
        sys.game.touch();
        (
            sys.game.home_name.clone(),
            sys.game.away_name.clone(),
            sys.game.home_shots,
            sys.game.away_shots,
        )
    };

    app.broadcast_state();

    if gd.home_shots.is_some() || gd.away_shots.is_some() {
        app.emit(
            "shots",
            serde_json::json!({ "home": home_shots, "away": away_shots }),
        );
    }

    app.emit(
        "penalties",
        serde_json::json!({
            "home": enrich_penalties(app, "home", &gd.home_penalty_details),
            "away": enrich_penalties(app, "away", &gd.away_penalty_details),
            "homeTeamName": home_name,
            "awayTeamName": away_name,
        }),
    );

    if emit_goal_splash {
        if let Some(side) = goal_side {
            let team_lc = side.to_lowercase();
            let team_cfg = {
                let cfg = app.config.read().unwrap();
                if team_lc == "away" { cfg.away_team.clone() } else { cfg.home_team.clone() }
            };
            let attributed = app
                .possession
                .lock()
                .ok()
                .and_then(|mut p| p.resolve_goal_attribution(&team_lc));
            let (scorer_num, scorer_name, assists, attr_source) = match attributed {
                Some((num, nm, ast, src)) => {
                    let display_name = if nm.is_empty() {
                        app.lookup_player_name(&team_lc, &num).unwrap_or_else(|| team_cfg.name.clone())
                    } else {
                        nm
                    };
                    (num, display_name, ast, src)
                }
                None => ("00".to_string(), team_cfg.name.clone(), Vec::new(), "scoreboard".to_string()),
            };
            let poss_snap = app.possession.lock().unwrap().snapshot();
            app.emit("possession_update", poss_snap);
            app.emit(
                "goal",
                serde_json::json!({
                    "team": team_lc,
                    "team_name": team_cfg.name,
                    "logo": team_cfg.logo,
                    "primary_color": team_cfg.primary_color,
                    "secondary_color": team_cfg.secondary_color,
                    "number": scorer_num,
                    "name": scorer_name,
                    "assists": assists,
                    "attribution_source": attr_source,
                    "period": gd.period,
                    "time": gd.clock,
                    "duration": 5000
                }),
            );
            if let Ok(mut caspar) = app.caspar.lock() {
                if caspar.is_connected() {
                    caspar.trigger_goal(side);
                }
            }
        }
    }

    if let Ok(mut caspar) = app.caspar.lock() {
        if caspar.is_connected() {
            let snap = app.system.read().unwrap().game.clone();
            if let Ok(js) = serde_json::to_string(&snap) {
                caspar.update_scorebug(&js);
            }
        }
    }
}
