use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::core::app_state::{apply_mp70_packet, AppState, ReplayStatus};
use crate::parser::{MP70Parser, ProtocolMode, ETX, STX};

fn parse_ts_secs(ts: &str) -> Option<f64> {
    let (hms, ms_s) = ts.split_once('.')?;
    let mut parts = hms.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    let ms: f64 = ms_s.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s + ms / 1000.0)
}

fn parse_sniff_line(line: &str) -> Option<(f64, Vec<u8>)> {
    let trimmed = line.trim_start();
    if !trimmed.starts_with('[') {
        return None;
    }
    let close_br = trimmed.find(']')?;
    let ts = parse_ts_secs(&trimmed[1..close_br])?;

    let after_size = trimmed.find(')')?;
    let rest = &trimmed[after_size + 1..];
    let pipe = rest.find('|')?;
    let before_pipe = rest[..pipe].trim();

    // Skip optional "(+12.3ms ...)" gap block
    let hex_part = if before_size_paren(before_pipe) {
        if let Some(rp) = before_pipe.rfind(')') {
            before_pipe[rp + 1..].trim()
        } else {
            before_pipe
        }
    } else {
        before_pipe
    };

    let mut bytes = Vec::new();
    for tok in hex_part.split_whitespace() {
        if tok.len() == 2 {
            if let Ok(b) = u8::from_str_radix(tok, 16) {
                bytes.push(b);
            }
        }
    }
    if bytes.is_empty() {
        None
    } else {
        Some((ts, bytes))
    }
}

fn before_size_paren(s: &str) -> bool {
    s.starts_with('(')
}

pub fn load_capture_frames_from_bytes(raw: &[u8]) -> Vec<(f64, Vec<u8>)> {
    let head_len = raw.len().min(2048);
    let head = String::from_utf8_lossy(&raw[..head_len]);
    let is_hex_log = head.lines().any(|l| parse_sniff_line(l).is_some());

    let mut frames = Vec::new();
    if is_hex_log {
        let text = String::from_utf8_lossy(raw);
        let mut buf: Vec<u8> = Vec::new();
        let mut base_ts: Option<f64> = None;

        for line in text.lines() {
            let Some((ts, chunk)) = parse_sniff_line(line) else {
                continue;
            };
            let b0 = *base_ts.get_or_insert(ts);
            let rel_t = (ts - b0).max(0.0);
            buf.extend_from_slice(&chunk);
            extract_stx_etx_timed(&mut buf, rel_t, &mut frames);
        }
    } else {
        let mut buf = raw.to_vec();
        let mut t = 0.0f64;
        while let Some(stx) = buf.iter().position(|&b| b == STX) {
            if stx > 0 {
                buf.drain(..stx);
            }
            let Some(rel_etx) = buf[1..].iter().position(|&b| b == ETX) else {
                break;
            };
            let etx = 1 + rel_etx;
            if let Some(nested) = buf[1..etx].iter().position(|&b| b == STX) {
                buf.drain(..1 + nested);
                continue;
            }
            frames.push((t, buf[..=etx].to_vec()));
            buf.drain(..=etx);
            t += 0.05;
        }
    }
    frames
}

pub fn load_capture_frames(path: &Path) -> Result<Vec<(f64, Vec<u8>)>, String> {
    let raw = std::fs::read(path).map_err(|e| format!("Failed to read capture {:?}: {}", path, e))?;
    Ok(load_capture_frames_from_bytes(&raw))
}

fn extract_stx_etx_timed(buf: &mut Vec<u8>, rel_t: f64, out: &mut Vec<(f64, Vec<u8>)>) {
    while let Some(stx) = buf.iter().position(|&b| b == STX) {
        if stx > 0 {
            buf.drain(..stx);
        }
        let Some(rel_etx) = buf[1..].iter().position(|&b| b == ETX) else {
            break;
        };
        let etx = 1 + rel_etx;
        if let Some(nested) = buf[1..etx].iter().position(|&b| b == STX) {
            buf.drain(..1 + nested);
            continue;
        }
        out.push((rel_t, buf[..=etx].to_vec()));
        buf.drain(..=etx);
    }
}

pub fn find_action_frame_index(frames: &[(f64, Vec<u8>)]) -> usize {
    let mut probe = MP70Parser::new(ProtocolMode::Auto);
    let mut best_idx = 0usize;
    let mut best_score = -1i32;

    for (idx, (_, pkt)) in frames.iter().enumerate() {
        let Some(gd) = probe.parse(pkt) else { continue };
        let mut score = 0i32;
        if gd.home_score > 0 || gd.away_score > 0 {
            score += 2;
        }
        if !gd.home_penalties.is_empty() {
            score += 3 + gd.home_penalties.len() as i32;
        }
        if !gd.away_penalties.is_empty() {
            score += 3 + gd.away_penalties.len() as i32;
        }
        if gd.period != "1" {
            score += 1;
        }
        if score > best_score {
            best_score = score;
            best_idx = idx.saturating_sub(2);
        }
    }
    best_idx
}

pub fn stop_replay(app: &Arc<AppState>) -> ReplayStatus {
    let stop_flag = {
        let mut rep = app.replay.lock().unwrap();
        let f = rep.stop_flag.take();
        rep.status.active = false;
        rep.status.paused = false;
        f
    };
    if let Some(flag) = stop_flag {
        flag.store(true, Ordering::SeqCst);
    }
    {
        let mut sys = app.system.write().unwrap();
        sys.replay_active = false;
    }
    app.broadcast_state();
    app.replay.lock().unwrap().status.clone()
}

pub fn start_replay(
    app: Arc<AppState>,
    filepath: &Path,
    speed: f64,
    loop_replay: bool,
    jump_to_action: bool,
    paused: bool,
    protocol_mode: Option<ProtocolMode>,
) -> Result<ReplayStatus, String> {
    let frames = load_capture_frames(filepath)?;
    if frames.is_empty() {
        return Err(format!("No STX/ETX frames found in {:?}", filepath));
    }
    let filename = filepath
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "capture".to_string());
    start_replay_frames(app, filename, frames, speed, loop_replay, jump_to_action, paused, protocol_mode)
}

pub fn start_replay_from_bytes(
    app: Arc<AppState>,
    filename: impl Into<String>,
    raw: &[u8],
    speed: f64,
    loop_replay: bool,
    jump_to_action: bool,
    paused: bool,
    protocol_mode: Option<ProtocolMode>,
) -> Result<ReplayStatus, String> {
    let name = filename.into();
    let frames = load_capture_frames_from_bytes(raw);
    if frames.is_empty() {
        return Err(format!("No STX/ETX frames found in {}", name));
    }
    start_replay_frames(app, name, frames, speed, loop_replay, jump_to_action, paused, protocol_mode)
}

#[allow(clippy::too_many_arguments)]
fn start_replay_frames(
    app: Arc<AppState>,
    filename: String,
    frames: Vec<(f64, Vec<u8>)>,
    speed: f64,
    loop_replay: bool,
    jump_to_action: bool,
    paused: bool,
    protocol_mode: Option<ProtocolMode>,
) -> Result<ReplayStatus, String> {
    stop_replay(&app);

    let total = frames.len();
    let clamped_speed = speed.clamp(0.25, 50.0);

    {
        let mut parser = app.parser.lock().unwrap();
        parser.reset_stats();
        if let Some(pm) = protocol_mode {
            parser.set_protocol_mode(pm);
        }
    }
    app.hockey.lock().unwrap().reset();

    let start_idx = if jump_to_action {
        find_action_frame_index(&frames)
    } else {
        0
    };

    // Prime state up through start_idx coherently
    let prime_end = (start_idx + 3).min(total);
    let warmup_start = start_idx.saturating_sub(20);
    for (i, (_, pkt)) in frames.iter().enumerate().take(prime_end) {
        if i < warmup_start {
            if pkt.len() > 1 && pkt[1] == b'C' {
                app.parser.lock().unwrap().parse(pkt);
            }
        } else {
            app.parser.lock().unwrap().record_raw_chunk(pkt);
            apply_mp70_packet(&app, pkt, false);
        }
    }

    // Ensure HockeyLogic matches primed score without firing stale goal splash
    {
        let sys = app.system.read().unwrap();
        app.hockey
            .lock()
            .unwrap()
            .sync(sys.game.home_score, sys.game.away_score, &sys.game.period);
    }

    let next_idx = prime_end.min(total.saturating_sub(1));
    let stop_flag = Arc::new(AtomicBool::new(false));
    let pause_flag = Arc::new(AtomicBool::new(paused));
    let speed_arc = Arc::new(Mutex::new(clamped_speed));
    let seek_arc = Arc::new(Mutex::new(None::<usize>));

    let proto_str = app.parser.lock().unwrap().protocol_mode().as_str().to_string();
    let variant = app.parser.lock().unwrap().detected_variant().map(|s| s.to_string());

    {
        let mut rep = app.replay.lock().unwrap();
        rep.frames = frames;
        rep.stop_flag = Some(stop_flag.clone());
        rep.pause_flag = Some(pause_flag.clone());
        rep.speed_bits = Some(speed_arc.clone());
        rep.seek_req = Some(seek_arc.clone());
        rep.status = ReplayStatus {
            active: true,
            paused,
            file: Some(filename),
            frame_index: next_idx,
            total_frames: total,
            progress_pct: ((next_idx as f64 / total as f64) * 1000.0).round() / 10.0,
            speed: clamped_speed,
            loop_replay,
            protocol_mode: proto_str,
            detected_variant: variant,
        };
    }
    {
        let mut sys = app.system.write().unwrap();
        sys.replay_active = true;
    }
    app.broadcast_state();

    let app_bg = app.clone();
    std::thread::spawn(move || {
        let mut idx = next_idx;
        while !stop_flag.load(Ordering::SeqCst) {
            // Check seek requests
            if let Some(target) = seek_arc.lock().unwrap().take() {
                let target_clamped = target.min(total.saturating_sub(1));
                let frames_snapshot = app_bg.replay.lock().unwrap().frames.clone();
                let warmup = target_clamped.saturating_sub(10);
                for (i, (_, pkt)) in frames_snapshot.iter().enumerate().take(target_clamped + 1) {
                    if i < warmup {
                        if pkt.len() > 1 && pkt[1] == b'C' {
                            app_bg.parser.lock().unwrap().parse(pkt);
                        }
                    } else {
                        app_bg.parser.lock().unwrap().record_raw_chunk(pkt);
                        apply_mp70_packet(&app_bg, pkt, false);
                    }
                }
                idx = (target_clamped + 1).min(total.saturating_sub(1));
                let mut rep = app_bg.replay.lock().unwrap();
                rep.status.frame_index = idx;
                rep.status.progress_pct = ((idx as f64 / total as f64) * 1000.0).round() / 10.0;
                rep.status.detected_variant = app_bg.parser.lock().unwrap().detected_variant().map(|s| s.to_string());
            }

            if pause_flag.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }

            if idx >= total {
                if loop_replay {
                    idx = 0;
                    app_bg.hockey.lock().unwrap().reset();
                } else {
                    break;
                }
            }

            let (ts_cur, ts_prev, pkt) = {
                let rep = app_bg.replay.lock().unwrap();
                let (t_c, p) = &rep.frames[idx];
                let t_p = if idx > 0 { rep.frames[idx - 1].0 } else { *t_c };
                (*t_c, t_p, p.clone())
            };

            let spd = *speed_arc.lock().unwrap();
            let dt = ((ts_cur - ts_prev).clamp(0.02, 0.8)) / spd;

            app_bg.parser.lock().unwrap().record_raw_chunk(&pkt);
            apply_mp70_packet(&app_bg, &pkt, true);

            idx += 1;
            {
                let mut rep = app_bg.replay.lock().unwrap();
                rep.status.frame_index = idx;
                rep.status.total_frames = total;
                rep.status.progress_pct = ((idx as f64 / total as f64) * 1000.0).round() / 10.0;
                rep.status.detected_variant = app_bg.parser.lock().unwrap().detected_variant().map(|s| s.to_string());
            }

            let mut slept = 0.0f64;
            while slept < dt && !stop_flag.load(Ordering::SeqCst) {
                if pause_flag.load(Ordering::SeqCst) {
                    break;
                }
                let step = (dt - slept).min(0.05);
                std::thread::sleep(Duration::from_secs_f64(step));
                slept += step;
            }
        }

        {
            let mut rep = app_bg.replay.lock().unwrap();
            rep.status.active = false;
            rep.status.paused = false;
        }
        {
            let mut sys = app_bg.system.write().unwrap();
            sys.replay_active = false;
        }
        app_bg.broadcast_state();
    });

    let status = app.replay.lock().unwrap().status.clone();
    Ok(status)
}

pub fn pause_replay(app: &Arc<AppState>, paused: Option<bool>) -> ReplayStatus {
    let mut rep = app.replay.lock().unwrap();
    let next = paused.unwrap_or(!rep.status.paused);
    rep.status.paused = next;
    if let Some(flag) = &rep.pause_flag {
        flag.store(next, Ordering::SeqCst);
    }
    rep.status.clone()
}

pub fn set_replay_speed(app: &Arc<AppState>, speed: f64) -> ReplayStatus {
    let clamped = speed.clamp(0.25, 50.0);
    let mut rep = app.replay.lock().unwrap();
    rep.status.speed = clamped;
    if let Some(s) = &rep.speed_bits {
        *s.lock().unwrap() = clamped;
    }
    rep.status.clone()
}

pub fn seek_replay(app: &Arc<AppState>, frame: Option<usize>, jump_to_action: bool) -> ReplayStatus {
    let mut rep = app.replay.lock().unwrap();
    if rep.frames.is_empty() {
        return rep.status.clone();
    }
    let target = if jump_to_action {
        find_action_frame_index(&rep.frames)
    } else {
        frame.unwrap_or(0).min(rep.frames.len().saturating_sub(1))
    };
    if let Some(req) = &rep.seek_req {
        *req.lock().unwrap() = Some(target);
    }
    rep.status.frame_index = target;
    rep.status.progress_pct = ((target as f64 / rep.frames.len() as f64) * 1000.0).round() / 10.0;
    rep.status.clone()
}
