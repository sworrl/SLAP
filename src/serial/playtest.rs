use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::TeamsPair;
use crate::core::app_state::{apply_mp70_packet, AppState};
use crate::core::state::RosterData;
use crate::parser::{ETX, STX};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaytestPenalty {
    pub player: String,
    pub seconds: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaytestAnchor {
    pub video_sec: f64,
    pub period: String,
    pub clock_sec: f64,
    #[serde(default)]
    pub running: bool,
    pub home: u32,
    pub away: u32,
    #[serde(default)]
    pub home_sog: u32,
    #[serde(default)]
    pub away_sog: u32,
    #[serde(default)]
    pub home_penalties: Vec<PlaytestPenalty>,
    #[serde(default)]
    pub away_penalties: Vec<PlaytestPenalty>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaytestChapter {
    pub label: String,
    pub video_sec: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaytestEvent {
    pub video_sec: f64,
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub team: Option<String>,
    #[serde(default)]
    pub number: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub assists: Option<Vec<String>>,
    #[serde(default)]
    pub period: Option<String>,
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub venue: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub stars: Option<Value>,
    #[serde(default)]
    pub duration: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaytestPack {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    pub archive_url: String,
    pub video_url: String,
    #[serde(default)]
    pub default_start_sec: f64,
    pub teams: TeamsPair,
    pub roster: RosterData,
    pub anchors: Vec<PlaytestAnchor>,
    #[serde(default)]
    pub chapters: Vec<PlaytestChapter>,
    #[serde(default)]
    pub events: Vec<PlaytestEvent>,
}

fn playtests_dir(root_dir: &Path) -> PathBuf {
    root_dir.join("config").join("playtests")
}

pub fn load_all_playtests(root_dir: &Path) -> Vec<PlaytestPack> {
    let dir = playtests_dir(root_dir);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();

    if let Ok(entries) = std::fs::read_dir(&dir) {
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if p.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Ok(raw) = std::fs::read_to_string(&p) {
                    if let Ok(pack) = serde_json::from_str::<PlaytestPack>(&raw) {
                        if seen.insert(pack.id.clone()) {
                            out.push(pack);
                        }
                    }
                }
            }
        }
    }

    for (_, raw) in crate::embedded::list_embedded_playtests() {
        if let Ok(pack) = serde_json::from_str::<PlaytestPack>(&raw) {
            if seen.insert(pack.id.clone()) {
                out.push(pack);
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub fn load_playtest_by_id(root_dir: &Path, id: &str) -> Result<PlaytestPack, String> {
    let safe_id: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if safe_id.is_empty() {
        return Err("Invalid playtest id".to_string());
    }
    let path = playtests_dir(root_dir).join(format!("{}.json", safe_id));
    if path.is_file() {
        let raw = std::fs::read_to_string(&path).map_err(|e| format!("Failed reading playtest: {}", e))?;
        return serde_json::from_str::<PlaytestPack>(&raw).map_err(|e| format!("Invalid playtest JSON: {}", e));
    }
    if let Some(raw) = crate::embedded::get_embedded_playtest_str(&safe_id) {
        return serde_json::from_str::<PlaytestPack>(&raw).map_err(|e| format!("Invalid embedded playtest JSON: {}", e));
    }
    Err(format!("Playtest not found: {}", safe_id))
}

pub fn build_mp70_c_packet(clock_sec: f64, period: &str) -> Vec<u8> {
    let p_ch = match period.trim().to_uppercase().as_str() {
        "OT" | "4" => "O".to_string(),
        s if s.len() == 1 => s.to_string(),
        _ => "1".to_string(),
    };

    let clamped = clock_sec.max(0.0);
    let payload = if clamped > 0.0 && clamped < 60.0 {
        let secs = clamped.floor() as u32;
        let tenths = ((clamped - clamped.floor()) * 10.0).floor() as u32 % 10;
        format!("C  {:02}{}{}  ", secs.min(59), tenths, p_ch)
    } else {
        let total = clamped.round() as u32;
        let mins = (total / 60).min(99);
        let secs = total % 60;
        format!("C{:2}{:02} {}  ", mins, secs, p_ch)
    };

    let mut out = Vec::with_capacity(11);
    out.push(STX);
    out.extend_from_slice(payload.as_bytes());
    out.push(ETX);
    out
}

pub fn build_mp70_h_57_packet(
    home: u32,
    away: u32,
    home_sog: u32,
    away_sog: u32,
    home_pens: &[PlaytestPenalty],
    away_pens: &[PlaytestPenalty],
) -> Vec<u8> {
    fn fmt_side(score: u32, sog: u32, pens: &[PlaytestPenalty]) -> String {
        let mut s = String::with_capacity(27);
        s.push_str("          ");
        s.push_str(&format!("{:2}", score.min(99)));
        s.push_str(&format!("{:2}", sog.min(99)));
        for idx in 0..2 {
            if let Some(p) = pens.get(idx) {
                if p.seconds > 0 {
                    let num: String = p.player.chars().filter(|c| c.is_ascii_digit()).take(2).collect();
                    let padded_num = format!("{:>2}", if num.is_empty() { "00" } else { &num });
                    s.push_str(&format!("{}{:2}{:02}", padded_num, p.seconds / 60, p.seconds % 60));
                    continue;
                }
            }
            s.push_str("      ");
        }
        s.push('2');
        s
    }

    let mut out = Vec::with_capacity(57);
    out.push(STX);
    out.push(b'H');
    out.extend_from_slice(fmt_side(home, home_sog, home_pens).as_bytes());
    out.extend_from_slice(fmt_side(away, away_sog, away_pens).as_bytes());
    out.push(ETX);
    out
}

pub struct EvaluatedPlaytestState {
    pub period: String,
    pub clock_sec: f64,
    pub home: u32,
    pub away: u32,
    pub home_sog: u32,
    pub away_sog: u32,
    pub home_penalties: Vec<PlaytestPenalty>,
    pub away_penalties: Vec<PlaytestPenalty>,
}

pub fn evaluate_playtest_at(pack: &PlaytestPack, video_sec: f64) -> EvaluatedPlaytestState {
    let fallback = PlaytestAnchor {
        video_sec: 0.0,
        period: "1".to_string(),
        clock_sec: 1200.0,
        running: false,
        home: 0,
        away: 0,
        home_sog: 0,
        away_sog: 0,
        home_penalties: Vec::new(),
        away_penalties: Vec::new(),
    };

    let mut anchor = pack.anchors.first().unwrap_or(&fallback);
    for a in &pack.anchors {
        if a.video_sec <= video_sec + 0.001 {
            anchor = a;
        } else {
            break;
        }
    }

    let dt = (video_sec - anchor.video_sec).max(0.0);
    let clock_sec = if anchor.running {
        (anchor.clock_sec - dt).max(0.0)
    } else {
        anchor.clock_sec.max(0.0)
    };

    let dec = |list: &[PlaytestPenalty]| -> Vec<PlaytestPenalty> {
        list.iter()
            .filter_map(|p| {
                let rem = if anchor.running {
                    p.seconds.saturating_sub(dt.floor() as u32)
                } else {
                    p.seconds
                };
                if rem > 0 {
                    Some(PlaytestPenalty {
                        player: p.player.clone(),
                        seconds: rem,
                    })
                } else {
                    None
                }
            })
            .collect()
    };

    EvaluatedPlaytestState {
        period: anchor.period.clone(),
        clock_sec,
        home: anchor.home,
        away: anchor.away,
        home_sog: anchor.home_sog,
        away_sog: anchor.away_sog,
        home_penalties: dec(&anchor.home_penalties),
        away_penalties: dec(&anchor.away_penalties),
    }
}

pub fn apply_playtest_sync(
    app: &Arc<AppState>,
    pack: &PlaytestPack,
    video_sec: f64,
    prev_sec: Option<f64>,
    trigger_events: bool,
) -> Value {
    let eval = evaluate_playtest_at(pack, video_sec);

    let c_pkt = build_mp70_c_packet(eval.clock_sec, &eval.period);
    let h_pkt = build_mp70_h_57_packet(
        eval.home,
        eval.away,
        eval.home_sog,
        eval.away_sog,
        &eval.home_penalties,
        &eval.away_penalties,
    );

    apply_mp70_packet(app, &c_pkt, false);
    apply_mp70_packet(app, &h_pkt, false);

    // Explicitly apply anchor SOG & period formatting cleanly
    {
        let mut sys = app.system.write().unwrap();
        sys.game.home_shots = eval.home_sog;
        sys.game.away_shots = eval.away_sog;
    }
    app.broadcast_state();

    if trigger_events {
        if let Some(prev) = prev_sec {
            for ev in &pack.events {
                if prev < ev.video_sec && ev.video_sec <= video_sec {
                    emit_playtest_event(app, ev, &eval);
                }
            }
        }
    }

    let snap = app.system.read().unwrap().snapshot();
    json!({
        "video_sec": video_sec,
        "game": snap.game,
    })
}

fn emit_playtest_event(app: &Arc<AppState>, ev: &PlaytestEvent, eval: &EvaluatedPlaytestState) {
    let dur = ev.duration.unwrap_or(5500);
    match ev.kind.as_str() {
        "goal" => {
            let team = ev.team.clone().unwrap_or_else(|| "home".to_string());
            let total_s = eval.clock_sec.round() as u32;
            let def_t = format!("{}:{:02}", total_s / 60, total_s % 60);
            let payload = json!({
                "team": team,
                "number": ev.number.as_deref().unwrap_or("00"),
                "name": ev.name.as_deref().unwrap_or("GOAL SCORER"),
                "assists": ev.assists.clone().unwrap_or_default(),
                "period": ev.period.as_deref().unwrap_or(&eval.period),
                "time": ev.time.as_deref().unwrap_or(&def_t),
                "duration": dur,
            });
            app.emit("goal", &payload);
            app.emit("horn", json!({ "kind": "goal", "team": team }));
        }
        "replay" => {
            app.emit(
                "replay",
                json!({
                    "text": ev.text.as_deref().unwrap_or("INSTANT REPLAY"),
                    "duration": ev.duration.unwrap_or(12000),
                }),
            );
        }
        "intro" => {
            app.emit(
                "game_intro",
                json!({
                    "venue": ev.venue.as_deref().unwrap_or("LIVE BROADCAST FEED"),
                    "duration": dur,
                }),
            );
        }
        "period_summary" => {
            app.emit(
                "period_summary",
                json!({
                    "homeScore": eval.home,
                    "awayScore": eval.away,
                    "homeShots": eval.home_sog,
                    "awayShots": eval.away_sog,
                    "period": eval.period,
                    "duration": dur,
                }),
            );
            app.emit("horn", json!({ "kind": "buzzer" }));
        }
        "stars" => {
            app.emit(
                "three_stars",
                json!({
                    "stars": ev.stars.clone().unwrap_or_else(|| json!([])),
                    "duration": dur,
                }),
            );
        }
        _ => {}
    }
}
