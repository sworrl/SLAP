use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::Value;
use slap::config::Config;
use slap::core::app_state::AppState;
use slap::db::Database;
use slap::parser::{MP70Parser, ProtocolMode, ETX, STX};
use slap::serial::{find_action_frame_index, load_capture_frames};
use slap::web::build_router;
use std::io::Read;
use std::path::{Path, PathBuf};
use tempfile::tempdir;
use tower::ServiceExt;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

#[test]
fn test_parse_57byte_live_fixture() {
    let path = fixtures_dir().join("mp70_57byte_live.log");
    let frames = load_capture_frames(&path).expect("load 57B fixture");
    assert!(frames.len() >= 200, "expected >=200 frames, got {}", frames.len());

    let mut parser = MP70Parser::new(ProtocolMode::Auto);
    let mut max_home = 0u32;
    let mut max_away = 0u32;
    let mut saw_uncompacted_h2 = false;
    let mut saw_uncompacted_v2 = false;
    let mut periods = std::collections::HashSet::new();

    for (_, pkt) in &frames {
        if let Some(gd) = parser.parse(pkt) {
            max_home = max_home.max(gd.home_score);
            max_away = max_away.max(gd.away_score);
            periods.insert(gd.period.clone());
            if gd.home_penalty_details.len() == 1 && gd.home_penalty_details[0].slot == 2 {
                saw_uncompacted_h2 = true;
            }
            if gd.away_penalty_details.len() == 1 && gd.away_penalty_details[0].slot == 2 {
                saw_uncompacted_v2 = true;
            }
        }
    }

    let det = parser.get_detection_status();
    assert!(det.locked, "auto-detector should lock on 57B stream");
    assert_eq!(det.locked_strategy.as_deref(), Some("MP-70 Hockey 57-byte (3.08e+)"));
    assert_eq!(det.detected_variant.as_deref(), Some("mp70_hockey_57"));
    assert_eq!(max_home, 27);
    assert_eq!(max_away, 13);
    assert!(periods.contains("1") && periods.contains("2"));
    assert!(saw_uncompacted_h2, "expected uncompacted Home Slot 2 penalty");
    assert!(saw_uncompacted_v2, "expected uncompacted Visitor Slot 2 penalty");
    assert!(parser.last_h_frame.as_ref().map(|f| !f.fields.is_empty()).unwrap_or(false));
    assert!(parser.last_c_frame.as_ref().map(|f| !f.fields.is_empty()).unwrap_or(false));
}

#[test]
fn test_parse_55byte_live_fixture() {
    let path = fixtures_dir().join("mp70_55byte_live.log");
    let frames = load_capture_frames(&path).expect("load 55B fixture");
    assert_eq!(frames.len(), 12);

    let mut parser = MP70Parser::new(ProtocolMode::Auto);
    let mut last_gd = None;
    for (_, pkt) in &frames {
        if let Some(gd) = parser.parse(pkt) {
            last_gd = Some(gd);
        }
    }

    let det = parser.get_detection_status();
    assert!(det.locked);
    assert_eq!(det.locked_strategy.as_deref(), Some("MP-70 Hockey 55-byte (3.08d PDF)"));
    assert_eq!(det.detected_variant.as_deref(), Some("mp70_hockey_55"));
    let gd = last_gd.expect("final parsed 55B state");
    assert_eq!(gd.home_score, 3);
    assert_eq!(gd.away_score, 5);
    assert_eq!(gd.period, "3");
    assert_eq!(parser.last_shot_clock.as_deref(), Some("60"));
}

#[test]
fn test_edge_cases_and_resync() {
    let mut parser = MP70Parser::new(ProtocolMode::Auto);

    // 1. Tenths clock frame (11 bytes): STX 'C' "  " "45" "2" "1" "15" ETX -> clock "0:45.2", tenths="2"
    let c_pkt = b"\x02C  452115\x03";
    assert!(parser.parse(c_pkt).is_none());
    assert_eq!(parser.last_clock, "0:45.2");
    assert_eq!(parser.last_period, "1");
    assert_eq!(parser.last_tenths.as_deref(), Some("2"));
    assert_eq!(parser.last_shot_clock.as_deref(), Some("15"));

    // 2. Nested-STX recovery in stream buffer
    let mut buf = b"\x02Ccorrupt\x02C  441210\x03".to_vec();
    let pkts = parser.extract_packets(&mut buf);
    assert_eq!(pkts.len(), 1);
    assert_eq!(pkts[0], b"\x02C  441210\x03");

    // 3. Explicit 55B vs 57B override
    let frames_55 = load_capture_frames(&fixtures_dir().join("mp70_55byte_live.log")).unwrap();
    let mut forced_57 = MP70Parser::new(ProtocolMode::Mp70Hockey57);
    for (_, pkt) in &frames_55 {
        if pkt[1] == b'H' {
            assert!(forced_57.parse(pkt).is_none(), "forced 57B should reject 55B H-frame");
        }
    }
    let mut forced_55 = MP70Parser::new(ProtocolMode::Mp70Hockey55);
    let parsed_h = frames_55.iter().filter_map(|(_, p)| forced_55.parse(p)).count();
    assert!(parsed_h >= 4);
}

#[test]
fn test_bin_capture_and_action_seek() {
    let dir = tempdir().unwrap();
    let bin_path = dir.path().join("sample.bin");
    let frames = load_capture_frames(&fixtures_dir().join("mp70_57byte_live.log")).unwrap();

    let mut raw = Vec::new();
    for (_, pkt) in &frames {
        raw.extend_from_slice(pkt);
    }
    std::fs::write(&bin_path, &raw).unwrap();

    let loaded = load_capture_frames(&bin_path).unwrap();
    assert_eq!(loaded.len(), frames.len());
    for (_, p) in &loaded {
        assert_eq!(p.first().copied(), Some(STX));
        assert_eq!(p.last().copied(), Some(ETX));
    }

    let action_idx = find_action_frame_index(&loaded);
    assert!(action_idx > 0 && action_idx < loaded.len());
}

#[test]
fn test_full_real_zip_capture_if_present() {
    let zip_path = Path::new(r"C:\Users\JustinEarl\Downloads\mp70-capture+doc.txt");
    if !zip_path.is_file() {
        return;
    }
    let file = std::fs::File::open(zip_path).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let mut entry = archive.by_name("capture.log").expect("capture.log in archive");
    let mut contents = Vec::new();
    entry.read_to_end(&mut contents).unwrap();

    let dir = tempdir().unwrap();
    let log_path = dir.path().join("full_capture.log");
    std::fs::write(&log_path, &contents).unwrap();

    let frames = load_capture_frames(&log_path).unwrap();
    assert_eq!(frames.len(), 9227, "expected all 9227 real frames");

    let mut parser = MP70Parser::new(ProtocolMode::Auto);
    for (_, pkt) in &frames {
        let _ = parser.parse(pkt);
    }
    assert_eq!(parser.stats.clock_packets, 6591);
    assert_eq!(parser.stats.score_packets, 2636);
    assert_eq!(parser.stats.invalid_packets, 0);
}

#[test]
fn test_sqlite_game_lifecycle() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("test_slap.db");
    let db = Database::open(Some(&db_path)).unwrap();

    let gid = db.create_game("FALCONS", "WOLVES", "Main Rink").unwrap();
    assert!(gid > 0);
    let cur = db.get_current_game().unwrap().expect("active game");
    assert_eq!(cur.home_team, "FALCONS");

    assert!(db.end_game(gid, "completed", 4, 2, 31, 22).unwrap());
    let games = db.get_recent_games(10).unwrap();
    assert_eq!(games.len(), 1);
    assert_eq!(games[0].home_score, 4);
    assert_eq!(games[0].away_score, 2);

    assert!(db.delete_game(gid).unwrap());
    assert!(db.get_recent_games(10).unwrap().is_empty());
}

#[tokio::test]
async fn test_http_router_smoke() {
    let dir = tempdir().unwrap();
    let db = Database::open(Some(&dir.path().join("http_test.db"))).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let app = AppState::new(Config::default(), db, root);
    let router = build_router(app);

    let res = router
        .clone()
        .oneshot(Request::builder().uri("/api/system/status").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["system"]["engine"], "Rust / Axum");

    let res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/serial/protocol")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"mode":"mp70_hockey_55"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let res = router
        .clone()
        .oneshot(Request::builder().uri("/scorebug").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    for uri in [
        "/remote",
        "/m",
        "/manifest.json",
        "/sw.js",
        "/css/remote.css",
        "/js/issue-reporter.js",
        "/api/system/components",
        "/api/system/install/status",
    ] {
        let r = router
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "failed route {}", uri);
    }

    let net_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/system/network").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(net_res.status(), StatusCode::OK);
    let net_body = net_res.into_body().collect().await.unwrap().to_bytes();
    let nv: Value = serde_json::from_slice(&net_body).unwrap();
    assert_eq!(nv["status"], "ok");
    assert!(nv["remote_url"].as_str().unwrap_or("").ends_with("/remote"));

    let qr_res = router
        .oneshot(Request::builder().uri("/api/system/qr.svg").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(qr_res.status(), StatusCode::OK);
    let ct = qr_res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.contains("image/svg+xml"), "unexpected QR content-type: {}", ct);
    let qr_body = String::from_utf8(qr_res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(qr_body.contains("<svg"), "expected SVG root element");
}

#[tokio::test]
async fn test_saved_team_database_api() {
    let dir = tempdir().unwrap();
    let db = Database::open(Some(&dir.path().join("teamdb_test.db"))).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let app = AppState::new(Config::default(), db, root);
    let router = build_router(app.clone());

    let res = router
        .clone()
        .oneshot(Request::builder().uri("/api/team-db").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&body).unwrap();
    let teams = v["teams"].as_array().unwrap();
    assert!(teams.len() >= 6, "expected seeded reusable teams");

    // Apply Detroit Red Wings (1988) to Home
    let det_id = teams
        .iter()
        .find(|t| t["short_name"] == "DET")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let apply_res = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/team-db/{}/apply", det_id))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"side":"home"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(apply_res.status(), StatusCode::OK);
    assert_eq!(app.config.read().unwrap().home_team.short_name, "DET");
}

#[tokio::test]
async fn test_playtest_pack_and_mp70_sync() {
    let dir = tempdir().unwrap();
    let db = Database::open(Some(&dir.path().join("playtest_test.db"))).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let app = AppState::new(Config::default(), db, root);
    let router = build_router(app.clone());

    let res = router
        .clone()
        .oneshot(Request::builder().uri("/api/playtests").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let load_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/playtest/load")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"id":"redwings_1988_g5_p3"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(load_res.status(), StatusCode::OK);

    // Sync at 2090s (Tim Higgins GWG, 4-3 Detroit, P3, 2:25 left)
    let sync_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/playtest/sync")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"id":"redwings_1988_g5_p3","video_time":2090.0,"trigger_events":false}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sync_res.status(), StatusCode::OK);
    let body = sync_res.into_body().collect().await.unwrap().to_bytes();
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["state"]["game"]["home"], 4);
    assert_eq!(v["state"]["game"]["away"], 3);
    assert_eq!(v["state"]["game"]["period"], "3");
    assert_eq!(v["state"]["game"]["clock"], "2:25");

    // Sync inside final minute (2290s -> tenths active)
    let sync_t = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/playtest/sync")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"id":"redwings_1988_g5_p3","video_time":2290.5,"trigger_events":false}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sync_t.status(), StatusCode::OK);
    let body_t = sync_t.into_body().collect().await.unwrap().to_bytes();
    let vt: Value = serde_json::from_slice(&body_t).unwrap();
    assert!(vt["state"]["game"]["clock_tenths"].is_string());
}

#[tokio::test]
async fn test_standalone_embedded_assets_without_repo_files() {
    let empty_root = tempdir().unwrap();
    let db = Database::open(Some(&empty_root.path().join("standalone.db"))).unwrap();
    let app = AppState::new(Config::default(), db, empty_root.path().to_path_buf());
    let router = build_router(app);

    for uri in [
        "/",
        "/remote",
        "/m",
        "/manifest.json",
        "/sw.js",
        "/scorebug",
        "/playtest",
        "/css/aero-theme.css",
        "/css/remote.css",
        "/css/overlays.css",
        "/js/slap-ws.js",
        "/js/issue-reporter.js",
        "/logos/home.svg",
        "/api/playtests",
        "/api/serial/replays",
        "/api/system/network",
        "/api/system/qr.svg",
        "/api/system/components",
        "/api/system/install/status",
        "/api/docs",
        "/docs/file/PROTOCOL_NOTES.md",
    ] {
        let res = router
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "embedded fallback failed for {}", uri);
    }

    // Also verify built-in embedded capture fixture can be started with zero repo files on disk
    let rep_res = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/serial/replay/start")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"file":"mp70_57byte_live.log","paused":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rep_res.status(), StatusCode::OK);
}

#[test]
fn test_cross_platform_default_serial_and_embedded_fixture() {
    let empty_root = tempdir().unwrap();
    let cfg = Config::load_with_root(None, empty_root.path());
    if cfg!(windows) {
        assert_eq!(cfg.serial.port, "COM3");
    } else {
        assert_eq!(cfg.serial.port, "/dev/ttyUSB0");
    }
    let bytes = slap::embedded::get_embedded_fixture_bytes("mp70_57byte_live.log");
    assert!(bytes.is_some(), "embedded fixture mp70_57byte_live.log must exist");
}

#[tokio::test]
async fn test_component_detection_install_and_issue_dry_run() {
    let dir = tempdir().unwrap();
    let db = Database::open(Some(&dir.path().join("comp_test.db"))).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let app = AppState::new(Config::default(), db, root);
    let router = build_router(app);

    let comp_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/system/components").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(comp_res.status(), StatusCode::OK);
    let comp_json: Value =
        serde_json::from_slice(&comp_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let ids: Vec<&str> = comp_json["components"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    for expected in [
        "usb_serial",
        "obs_studio",
        "obs_scene",
        "desktop_shortcuts",
        "lan_remote",
        "app_browser",
        "sqlite_db",
        "casparcg",
    ] {
        assert!(ids.contains(&expected), "missing component {}", expected);
    }

    let bad_inst = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/system/install")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"action":"not_a_real_action"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_inst.status(), StatusCode::BAD_REQUEST);

    // 1x1 transparent PNG base64
    let tiny_png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let rep_res = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/system/report-issue")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "title": "Test automated diagnostic report",
                        "description": "Integration check",
                        "trigger": "test",
                        "screenshot_data_url": tiny_png,
                        "dry_run": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rep_res.status(), StatusCode::OK);
    let rep_json: Value =
        serde_json::from_slice(&rep_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(rep_json["screenshot_saved"], true);
    assert!(rep_json["prefill_url"]
        .as_str()
        .unwrap_or("")
        .contains("github.com/sworrl/SLAP/issues/new"));
    assert!(rep_json["report_markdown"]
        .as_str()
        .unwrap_or("")
        .contains("Detected Components"));
}

#[tokio::test]
async fn test_device_acl_lan_enforcement() {
    use axum::extract::ConnectInfo;
    use std::net::SocketAddr;

    let dir = tempdir().unwrap();
    let db = Database::open(Some(&dir.path().join("acl_test.db"))).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let app = AppState::new(Config::default(), db, root);
    let router = build_router(app);

    let lan_addr: SocketAddr = "192.168.1.99:54321".parse().unwrap();

    // 1. Unauthenticated LAN POST /api/goal must be blocked (403)
    let unauth = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/goal")
                .header("content-type", "application/json")
                .extension(ConnectInfo(lan_addr))
                .body(Body::from(r#"{"side":"HOME"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::FORBIDDEN);

    // 2. Unauthenticated LAN cannot read localhost-only /api/acl/devices
    let lan_devs = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/acl/devices")
                .extension(ConnectInfo(lan_addr))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(lan_devs.status(), StatusCode::FORBIDDEN);

    // 3. Wrong PIN fails
    let bad_pin = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/acl/pair")
                .header("content-type", "application/json")
                .extension(ConnectInfo(lan_addr))
                .body(Body::from(r#"{"code":"000000","device_name":"Rogue Phone"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_pin.status(), StatusCode::FORBIDDEN);

    // 4. Localhost reads real 6-digit PIN
    let host_devs = router
        .clone()
        .oneshot(Request::builder().uri("/api/acl/devices").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(host_devs.status(), StatusCode::OK);
    let dev_json: Value =
        serde_json::from_slice(&host_devs.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let pin = dev_json["pairing"]["pin"].as_str().unwrap().to_string();

    // 5. LAN phone pairs using real PIN -> receives Set-Cookie slap_device_token
    let pair_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/acl/pair")
                .header("content-type", "application/json")
                .extension(ConnectInfo(lan_addr))
                .body(Body::from(
                    serde_json::json!({ "code": pin, "device_name": "Justin iPhone" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pair_res.status(), StatusCode::OK);
    let set_cookie = pair_res
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let cookie_kv = set_cookie.split(';').next().unwrap().to_string();
    let pair_json: Value =
        serde_json::from_slice(&pair_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let dev_id = pair_json["device_id"].as_i64().unwrap();

    // 6. Paired LAN phone CAN control /api/goal
    let ok_goal = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/goal")
                .header("content-type", "application/json")
                .header("cookie", &cookie_kv)
                .extension(ConnectInfo(lan_addr))
                .body(Body::from(r#"{"side":"HOME"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_goal.status(), StatusCode::OK);

    // 7. Paired LAN phone CANNOT call localhost-only admin actions
    let lan_revoke = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/acl/revoke-all")
                .header("cookie", &cookie_kv)
                .extension(ConnectInfo(lan_addr))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(lan_revoke.status(), StatusCode::FORBIDDEN);

    // 8. Localhost revokes that phone
    let host_rev = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/acl/revoke/{}", dev_id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(host_rev.status(), StatusCode::OK);

    // 9. Revoked phone cookie is immediately blocked (403)
    let revoked_goal = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/goal")
                .header("content-type", "application/json")
                .header("cookie", &cookie_kv)
                .extension(ConnectInfo(lan_addr))
                .body(Body::from(r#"{"side":"HOME"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked_goal.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_possession_auto_goal_attribution_and_assist_chain() {
    use slap::core::app_state::apply_mp70_packet;
    use slap::core::state::RosterPlayer;
    use slap::serial::build_mp70_h_57_packet;

    let dir = tempdir().unwrap();
    let db = Database::open(Some(&dir.path().join("poss_test.db"))).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let app = AppState::new(Config::default(), db, root);
    {
        let mut r = app.roster.write().unwrap();
        r.home.players = vec![
            RosterPlayer { number: "24".into(), name: "PROBERT".into(), position: "F".into(), goals: 0, assists: 0 },
            RosterPlayer { number: "19".into(), name: "YZERMAN".into(), position: "C".into(), goals: 0, assists: 0 },
        ];
    }
    let router = build_router(app.clone());
    let mut rx = app.ws_tx.subscribe();

    // 1. Primary pass #24, then puck carrier #19 from Vision API (0.92 confidence)
    let res1 = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/possession")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"team":"home","number":"24","source":"manual"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res1.status(), StatusCode::OK);

    let res2 = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/possession")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"team":"home","number":"19","source":"vision","confidence":0.92}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res2.status(), StatusCode::OK);

    // Low-confidence noise update should be rejected cleanly without overwriting #19
    let noise = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/possession")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"team":"away","number":"99","source":"vision","confidence":0.20}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    let nj: Value = serde_json::from_slice(&noise.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(nj["accepted"], false);
    assert_eq!(nj["possession"]["current"]["number"], "19");

    // 2. Feed baseline 0-0 MP-70 packet, then 1-0 HOME packet -> must auto-attribute #19 YZERMAN + #24 PROBERT assist!
    apply_mp70_packet(&app, &build_mp70_h_57_packet(0, 0, 0, 0, &[], &[]), true);
    apply_mp70_packet(&app, &build_mp70_h_57_packet(1, 0, 0, 0, &[], &[]), true);

    let mut found_goal = None;
    while let Ok(evt) = rx.try_recv() {
        if evt.event == "goal" {
            found_goal = Some(evt.data);
        }
    }
    let goal_ev = found_goal.expect("expected automatic MP-70 goal event");
    assert_eq!(goal_ev["number"], "19");
    assert_eq!(goal_ev["name"], "YZERMAN");
    assert_eq!(goal_ev["attribution_source"], "vision");
    assert!(goal_ev["assists"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a.as_str().unwrap_or("").contains("24")));

    // 3. Subsequent MP-70 goal without fresh possession falls back cleanly to #00 Team Goal
    apply_mp70_packet(&app, &build_mp70_h_57_packet(2, 0, 0, 0, &[], &[]), true);
    let mut fallback_goal = None;
    while let Ok(evt) = rx.try_recv() {
        if evt.event == "goal" {
            fallback_goal = Some(evt.data);
        }
    }
    let fb = fallback_goal.expect("expected fallback MP-70 goal event");
    assert_eq!(fb["number"], "00");
    assert_eq!(fb["attribution_source"], "scoreboard");
}

#[tokio::test]
async fn test_scoreboard_capture_submission_and_wire_analysis() {
    let dir = tempdir().unwrap();
    let db = Database::open(Some(&dir.path().join("capture_sub.db"))).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let app = AppState::new(Config::default(), db, root);
    let router = build_router(app);

    // 1. Uploaded Daktronics-style RTD packet (SOH + STX + payload + ETX + EOT)
    let fake_rtd: &[u8] = b"\x0100421\x02HOME 02 AWAY 01\x03\x04\x0100421\x02HOME 03 AWAY 01\x03\x04";
    const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::new();
    for chunk in fake_rtd.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        b64.push(TBL[((n >> 18) & 63) as usize] as char);
        b64.push(TBL[((n >> 12) & 63) as usize] as char);
        b64.push(if chunk.len() > 1 { TBL[((n >> 6) & 63) as usize] as char } else { '=' });
        b64.push(if chunk.len() > 2 { TBL[(n & 63) as usize] as char } else { '=' });
    }

    let sub_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/system/submit-capture")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "manufacturer": "Daktronics",
                        "model": "All Sport 5000",
                        "sport": "Hockey",
                        "connection_type": "RS-232",
                        "baud_rate": "19200",
                        "serial_framing": "8N1",
                        "timeline_notes": "Home goal 2 -> 3 midway through capture",
                        "contact": "sworrl",
                        "can_test_builds": true,
                        "source_mode": "upload",
                        "filename": "allsport5000.bin",
                        "capture_base64": b64,
                        "dry_run": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sub_res.status(), StatusCode::OK);
    let sub_json: Value =
        serde_json::from_slice(&sub_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(sub_json["status"], "ok");
    assert_eq!(sub_json["analysis"]["total_bytes"], fake_rtd.len());
    assert_eq!(sub_json["analysis"]["soh_count"], 2);
    assert_eq!(sub_json["analysis"]["stx_count"], 2);
    assert_eq!(sub_json["analysis"]["eot_count"], 2);
    let hints = sub_json["analysis"]["detected_hints"].as_array().unwrap();
    assert!(hints
        .iter()
        .any(|h| h.as_str().unwrap_or("").contains("Daktronics")));
    assert!(sub_json["prefill_url"]
        .as_str()
        .unwrap_or("")
        .contains("scoreboard-support"));
    let saved_cap = sub_json["capture_file_path"].as_str().expect("capture file written");
    assert!(PathBuf::from(saved_cap).exists(), "saved capture file must exist");

    // 2. Request-only mode (no raw bytes yet)
    let req_only = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/system/submit-capture")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "manufacturer": "OES",
                        "model": "ISC9000",
                        "sport": "Hockey",
                        "source_mode": "request_only",
                        "timeline_notes": "Rink has OES console on wall, cable coming next week",
                        "dry_run": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(req_only.status(), StatusCode::OK);
    let req_json: Value =
        serde_json::from_slice(&req_only.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(req_json["analysis"]["total_bytes"], 0);

    // 3. List saved local submissions via REST
    let list_res = router
        .oneshot(
            Request::builder()
                .uri("/api/system/captures/submissions")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_res.status(), StatusCode::OK);
    let list_json: Value =
        serde_json::from_slice(&list_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert!(list_json["submissions"].as_array().unwrap().len() >= 2);
}

#[tokio::test]
async fn test_scoreboard_catalog_and_beta_decoders() {
    let dir = tempdir().unwrap();
    let db = Database::open(Some(&dir.path().join("catalog.db"))).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let app = AppState::new(Config::default(), db, root);
    let router = build_router(app);

    // 1. Scoreboard database endpoint & embedded compatibility tracker markdown
    let cat_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/scoreboards").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(cat_res.status(), StatusCode::OK);
    let cat_json: Value =
        serde_json::from_slice(&cat_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let systems = cat_json["systems"].as_array().unwrap();
    assert!(systems.len() >= 18, "expected >= 18 cataloged systems");
    assert_eq!(cat_json["min_accuracy_threshold"], 70);

    let doc_res = router
        .oneshot(
            Request::builder()
                .uri("/docs/file/SUPPORTED_SCOREBOARDS.md")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(doc_res.status(), StatusCode::OK);

    // 2. Stramatel 54-byte hockey frame decoder (0xF8 ... 0x0D) in Auto + explicit modes
    let mut strat = vec![b' '; 54];
    strat[0] = 0xF8;
    strat[1] = 0x30;
    strat[2] = 0x30;
    strat[3] = 0x30;
    strat[4..8].copy_from_slice(b"1234"); // 12:34 clock
    strat[9..11].copy_from_slice(b"04"); // Home score 4
    strat[12..14].copy_from_slice(b"02"); // Away score 2
    strat[14] = b'3'; // Period 3
    strat[15] = b'1';
    strat[16] = b'0';
    strat[19] = b'0';
    strat[53] = 0x0D;

    let mut parser = MP70Parser::new(ProtocolMode::Auto);
    let mut buf = strat.clone();
    let pkts = parser.extract_packets(&mut buf);
    assert_eq!(pkts.len(), 1);
    let gd = parser.parse(&pkts[0]).expect("expected Stramatel 54B decode in auto mode");
    assert_eq!(gd.home_score, 4);
    assert_eq!(gd.away_score, 2);
    assert_eq!(gd.period, "3");
    assert_eq!(gd.clock, "12:34");
    assert_eq!(gd.protocol_variant.as_deref(), Some("stramatel_hockey_54"));

    // 3. Daktronics All Sport Enhanced RTD decoder (SOH ... STX payload ETX EOT)
    let rtd_pkt = b"\x0100421\x0214:22  HOME 03  AWAY 01  P2  SOG 18-11\x03\x04";
    let mut rtd_parser = MP70Parser::new(ProtocolMode::DaktronicsRtd);
    let mut rbuf = rtd_pkt.to_vec();
    let rpkts = rtd_parser.extract_packets(&mut rbuf);
    assert_eq!(rpkts.len(), 1);
    let rgd = rtd_parser.parse(&rpkts[0]).expect("expected Daktronics RTD decode");
    assert_eq!(rgd.home_score, 3);
    assert_eq!(rgd.away_score, 1);
    assert_eq!(rgd.period, "2");
    assert_eq!(rgd.clock, "14:22");
    assert_eq!(rgd.protocol_variant.as_deref(), Some("daktronics_rtd"));
}
