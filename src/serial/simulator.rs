use rand::Rng;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::core::app_state::{apply_mp70_packet, AppState};
use crate::parser::{ETX, STX};

fn build_sim_c_frame(clock_secs: u32, period: u32) -> Vec<u8> {
    let mins = clock_secs / 60;
    let secs = clock_secs % 60;
    let p_ch = if period <= 3 { period.to_string() } else { "O".to_string() };
    let payload = format!("C{:2}{:02} {}10", mins, secs, p_ch);
    let mut out = Vec::with_capacity(11);
    out.push(STX);
    out.extend_from_slice(payload.as_bytes());
    out.push(ETX);
    out
}

fn build_sim_h_frame(home: u32, away: u32, home_sog: u32, away_sog: u32, h_pens: &[u32], a_pens: &[u32]) -> Vec<u8> {
    fn fmt_side(score: u32, sog: u32, pens: &[u32], players: [&str; 2]) -> String {
        let mut s = String::with_capacity(27);
        s.push_str("          ");
        s.push_str(&format!("{:2}", score.min(99)));
        s.push_str(&format!("{:2}", sog.min(99)));
        for idx in 0..2 {
            if let Some(&secs) = pens.get(idx) {
                if secs > 0 {
                    s.push_str(&format!("{:>2}{:2}{:02}", players[idx], secs / 60, secs % 60));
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
    out.extend_from_slice(fmt_side(home, home_sog, h_pens, ["19", "77"]).as_bytes());
    out.extend_from_slice(fmt_side(away, away_sog, a_pens, ["24", "54"]).as_bytes());
    out.push(ETX);
    out
}

pub fn stop_simulator(app: &Arc<AppState>) {
    let flag = {
        let mut sim = app.sim.lock().unwrap();
        sim.stop_flag.take()
    };
    if let Some(f) = flag {
        f.store(true, Ordering::SeqCst);
    }
    {
        let mut sys = app.system.write().unwrap();
        sys.simulator_running = false;
    }
    app.broadcast_state();
}

pub fn start_simulator(app: Arc<AppState>, speed_multiplier: f64) {
    stop_simulator(&app);
    let stop_flag = Arc::new(AtomicBool::new(false));
    {
        let mut sim = app.sim.lock().unwrap();
        sim.stop_flag = Some(stop_flag.clone());
    }
    {
        let mut sys = app.system.write().unwrap();
        sys.simulator_running = true;
    }
    app.broadcast_state();

    let app_bg = app.clone();
    std::thread::spawn(move || {
        let mut rng = rand::thread_rng();
        let mut home = 0u32;
        let mut away = 0u32;
        let mut home_sog = 0u32;
        let mut away_sog = 0u32;
        let mut period = 1u32;
        let mut clock_secs = 1200u32;
        let mut h_pens: Vec<u32> = Vec::new();
        let mut a_pens: Vec<u32> = Vec::new();
        let mut next_goal = rng.gen_range(20..50);
        let tick_ms = ((1000.0 / speed_multiplier.max(0.5)) as u64).max(40);

        while !stop_flag.load(Ordering::SeqCst) {
            if clock_secs > 0 {
                clock_secs -= 1;
            } else if period < 3 {
                period += 1;
                clock_secs = 1200;
            } else {
                home = 0;
                away = 0;
                home_sog = 0;
                away_sog = 0;
                period = 1;
                clock_secs = 1200;
                h_pens.clear();
                a_pens.clear();
            }

            h_pens.retain_mut(|p| {
                if *p > 1 { *p -= 1; true } else { false }
            });
            a_pens.retain_mut(|p| {
                if *p > 1 { *p -= 1; true } else { false }
            });

            if rng.gen_bool(0.08) {
                home_sog += 1;
            }
            if rng.gen_bool(0.08) {
                away_sog += 1;
            }

            if next_goal == 0 {
                if rng.gen_bool(0.5) {
                    home += 1;
                    home_sog = home_sog.max(home);
                } else {
                    away += 1;
                    away_sog = away_sog.max(away);
                }
                next_goal = rng.gen_range(25..65);
            } else {
                next_goal -= 1;
            }

            if rng.gen_bool(0.015) {
                if rng.gen_bool(0.5) && h_pens.len() < 2 {
                    h_pens.push(120);
                } else if a_pens.len() < 2 {
                    a_pens.push(120);
                }
            }

            let c_pkt = build_sim_c_frame(clock_secs, period);
            let h_pkt = build_sim_h_frame(home, away, home_sog, away_sog, &h_pens, &a_pens);

            {
                let mut parser = app_bg.parser.lock().unwrap();
                parser.record_raw_chunk(&c_pkt);
                parser.record_raw_chunk(&h_pkt);
            }
            apply_mp70_packet(&app_bg, &c_pkt, true);
            apply_mp70_packet(&app_bg, &h_pkt, true);

            std::thread::sleep(Duration::from_millis(tick_ms));
        }

        {
            let mut sys = app_bg.system.write().unwrap();
            sys.simulator_running = false;
        }
        app_bg.broadcast_state();
    });
}
