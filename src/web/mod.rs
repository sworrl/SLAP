use axum::{
    body::Body,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        ConnectInfo, Extension, Multipart, Path as AxumPath, Query, Request, State,
    },
    http::{header, HeaderMap, Method, Response, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Json},
    routing::{delete, get, post},
    Router,
};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tower_http::cors::CorsLayer;

use crate::acl::{
    current_pairing_info, generate_token_hex, is_loopback_ip, rotate_pairing_code, sha256_hex,
    verify_pairing_secret, verify_request_control_auth,
};
use crate::config::TeamConfig;
use crate::core::app_state::{save_roster_to_disk, AppState};
use crate::core::state::{RosterPlayer, WsEvent};
use crate::embedded::{
    get_embedded_fixture_bytes, list_embedded_fixtures, list_embedded_logos, mime_for_path,
    read_config_str, read_web_asset, user_data_dir, PROTOCOL_NOTES_MD, SUPPORTED_SCOREBOARDS_MD,
};
use crate::parser::{PenaltySlot, ProtocolMode};
use crate::serial::{
    apply_playtest_sync, list_serial_ports, load_all_playtests, load_playtest_by_id, pause_replay,
    seek_replay, set_replay_speed, start_recording, start_replay, start_replay_from_bytes,
    start_serial_reader, start_simulator, stop_recording, stop_replay, stop_serial_reader,
    stop_simulator,
};
use crate::setup::{
    detect_all_components, detect_lan_ipv4, get_install_status, list_capture_submissions,
    submit_issue_report, submit_scoreboard_capture, trigger_install_action,
    CaptureSubmissionRequest, IssueReportRequest,
};

pub fn build_router(app: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(serve_index))
        .route("/remote", get(serve_remote_page))
        .route("/m", get(serve_remote_page))
        .route("/manifest.json", get(serve_manifest))
        .route("/sw.js", get(serve_service_worker))
        .route("/docs", get(serve_docs_page))
        .route("/scorebug", get(serve_scorebug))
        .route("/overlay", get(serve_scorebug))
        .route("/overlay/{name}", get(serve_overlay))
        .route("/ws", get(ws_handler))
        // State & Game Controls
        .route("/api/state", get(get_state).post(update_state))
        .route("/api/goal", post(trigger_goal))
        .route("/api/possession", get(api_get_possession).post(api_set_possession))
        .route("/api/possession/clear", post(api_clear_possession))
        .route("/api/possession/config", post(api_config_possession))
        .route("/api/penalty", post(add_penalty))
        .route("/api/penalty/clear", post(clear_penalties))
        .route("/api/bug/show", post(show_bug))
        .route("/api/bug/hide", post(hide_bug))
        .route("/api/horn", post(trigger_horn))
        // Teams & Logos & Reusable Team Database
        .route("/api/teams", get(get_teams).post(update_teams))
        .route("/api/teams/logos", get(list_logos))
        .route("/api/teams/logo/upload", post(upload_logo))
        .route("/api/team-db", get(api_list_saved_teams).post(api_upsert_saved_team))
        .route("/api/team-db/save-current", post(api_save_current_team))
        .route("/api/team-db/{id}", delete(api_delete_saved_team))
        .route("/api/team-db/{id}/apply", post(api_apply_saved_team))
        // Rosters
        .route("/api/roster", get(get_all_rosters))
        .route("/api/roster/reset", post(reset_roster_stats))
        .route("/api/roster/{team}", get(get_team_roster).post(update_team_roster))
        .route("/api/roster/{team}/player", post(add_roster_player))
        .route("/api/roster/{team}/player/{number}", delete(remove_roster_player))
        .route("/api/roster/{team}/player/{number}/stats", post(update_player_stats))
        // Overlays
        .route("/api/overlays", get(list_overlays))
        .route("/api/overlay/goal", post(overlay_goal))
        .route("/api/overlay/goal/hide", post(overlay_goal_hide))
        .route("/api/overlay/shots", post(overlay_shots))
        .route("/api/overlay/penalty", post(overlay_penalty))
        .route("/api/overlay/penalty/add", post(overlay_penalty_add))
        .route("/api/overlay/player", post(overlay_player))
        .route("/api/overlay/player/hide", post(overlay_player_hide))
        .route("/api/overlay/period", post(overlay_period))
        .route("/api/overlay/period/hide", post(overlay_period_hide))
        .route("/api/overlay/intro", post(overlay_intro))
        .route("/api/overlay/intro/hide", post(overlay_intro_hide))
        .route("/api/overlay/goalie", post(overlay_goalie))
        .route("/api/overlay/goalie/hide", post(overlay_goalie_hide))
        .route("/api/overlay/powerplay", post(overlay_powerplay))
        .route("/api/overlay/powerplay/hide", post(overlay_powerplay_hide))
        .route("/api/overlay/stars", post(overlay_stars))
        .route("/api/overlay/stars/hide", post(overlay_stars_hide))
        .route("/api/overlay/replay", post(overlay_replay))
        .route("/api/overlay/replay/hide", post(overlay_replay_hide))
        .route("/api/overlay/ticker", post(overlay_ticker))
        .route("/api/overlay/ticker/hide", post(overlay_ticker_hide))
        // Serial, Protocol & Capture Replay
        .route("/api/serial/ports", get(api_serial_ports))
        .route("/api/serial/status", get(api_serial_status))
        .route("/api/serial/config", post(api_serial_config))
        .route("/api/serial/connect", post(api_serial_connect))
        .route("/api/serial/disconnect", post(api_serial_disconnect))
        .route("/api/serial/protocol", get(api_get_protocol).post(api_set_protocol))
        .route("/api/serial/replays", get(api_list_replays))
        .route("/api/serial/replay/upload", post(api_upload_replay))
        .route("/api/serial/replay/start", post(api_start_replay))
        .route("/api/serial/replay/pause", post(api_pause_replay))
        .route("/api/serial/replay/seek", post(api_seek_replay))
        .route("/api/serial/replay/speed", post(api_speed_replay))
        .route("/api/serial/replay/stop", post(api_stop_replay))
        .route("/api/serial/replay/status", get(api_replay_status))
        .route("/api/system/serial/data", get(api_serial_data))
        .route("/api/system/serial/record/start", post(api_record_start))
        .route("/api/system/serial/record/stop", post(api_record_stop))
        // Simulator & Video Playtest
        .route("/playtest", get(serve_playtest_page))
        .route("/api/playtests", get(api_list_playtests))
        .route("/api/playtest/load", post(api_load_playtest))
        .route("/api/playtest/sync", post(api_sync_playtest))
        .route("/api/simulator/start", post(api_sim_start))
        .route("/api/simulator/stop", post(api_sim_stop))
        .route("/api/simulator/reset", post(api_sim_reset))
        // CasparCG & System & Docs
        .route("/api/caspar/status", get(api_caspar_status))
        .route("/api/caspar/connect", post(api_caspar_connect))
        .route("/api/caspar/disconnect", post(api_caspar_disconnect))
        .route("/api/system/status", get(api_system_status))
        .route("/api/system/network", get(api_system_network))
        .route("/api/system/qr.svg", get(api_system_qr_svg))
        .route("/api/system/components", get(api_system_components))
        .route("/api/system/install", post(api_system_install))
        .route("/api/system/install/status", get(api_system_install_status))
        .route("/api/system/report-issue", post(api_report_issue))
        .route("/api/system/submit-capture", post(api_submit_capture))
        .route("/api/system/captures/submissions", get(api_list_capture_submissions))
        .route("/api/system/serial/record/download", get(api_download_last_recording))
        .route("/api/scoreboards", get(api_list_scoreboards))
        .route("/api/system/shutdown", post(api_system_shutdown))
        .route("/api/acl/status", get(api_acl_status))
        .route("/api/acl/pair", post(api_acl_pair))
        .route("/api/acl/request", post(api_acl_request))
        .route("/api/acl/devices", get(api_acl_list_devices))
        .route("/api/acl/rotate", post(api_acl_rotate))
        .route("/api/acl/approve/{id}", post(api_acl_approve))
        .route("/api/acl/revoke/{id}", post(api_acl_revoke))
        .route("/api/acl/revoke-all", post(api_acl_revoke_all))
        .route("/api/docs", get(api_list_docs))
        // Games & Stats DB
        .route("/api/games", get(api_list_games).post(api_create_game))
        .route("/api/games/current", get(api_current_game))
        .route("/api/games/{id}", get(api_get_game).delete(api_delete_game))
        .route("/api/games/{id}/end", post(api_end_game))
        .route("/api/games/{id}/events", get(api_game_events))
        .route("/api/games/{id}/goal", post(api_log_goal))
        .route("/api/games/{id}/penalty", post(api_log_penalty))
        .route("/api/stats/leaders", get(api_stat_leaders))
        // Static & embedded assets
        .route("/img/{*path}", get(serve_img_asset))
        .route("/logos/{*path}", get(serve_logo_asset))
        .route("/css/{*path}", get(serve_css_asset))
        .route("/js/{*path}", get(serve_js_asset))
        .route("/docs/file/{*path}", get(serve_doc_file))
        .layer(middleware::from_fn_with_state(app.clone(), acl_guard_middleware))
        .layer(CorsLayer::permissive())
        .with_state(app)
}

#[derive(Clone, Copy)]
struct PeerIp(Option<IpAddr>);

async fn acl_guard_middleware(
    State(app): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Response<Body> {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let peer_ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip());
    req.extensions_mut().insert(PeerIp(peer_ip));

    let is_acl_admin_path = path == "/api/acl/devices"
        || path == "/api/acl/rotate"
        || path.starts_with("/api/acl/approve/")
        || path.starts_with("/api/acl/revoke/")
        || path == "/api/acl/revoke-all";

    if is_acl_admin_path {
        if !is_loopback_ip(peer_ip) {
            return Response::builder()
                .status(StatusCode::FORBIDDEN)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"error":"Host localhost access required for ACL administration.","acl_required":true}"#,
                ))
                .unwrap();
        }
        return next.run(req).await;
    }

    if method == Method::GET || method == Method::HEAD || method == Method::OPTIONS {
        return next.run(req).await;
    }

    if path == "/api/acl/pair" || path == "/api/acl/request" {
        return next.run(req).await;
    }

    if path.starts_with("/api/") {
        let auth = verify_request_control_auth(&app, peer_ip, req.headers());
        if !auth.is_authorized() {
            return Response::builder()
                .status(StatusCode::FORBIDDEN)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"error":"Device not authorized. Scan QR code, enter pairing PIN, or request host approval.","acl_required":true}"#,
                ))
                .unwrap();
        }
    }

    next.run(req).await
}

fn serve_embedded_or_disk(root_dir: &Path, rel_path: &str) -> Response<Body> {
    match read_web_asset(root_dir, rel_path) {
        Some((bytes, mime)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime)
            .body(Body::from(bytes))
            .unwrap(),
        None => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from(format!("Missing asset: {}", rel_path)))
            .unwrap(),
    }
}

async fn read_html_rel(app: &AppState, rel_path: &str) -> axum::response::Response {
    match read_web_asset(&app.root_dir, rel_path) {
        Some((bytes, _)) => Html(String::from_utf8_lossy(&bytes).to_string()).into_response(),
        None => (StatusCode::NOT_FOUND, format!("Missing HTML page: {}", rel_path)).into_response(),
    }
}

async fn serve_img_asset(State(app): State<Arc<AppState>>, AxumPath(path): AxumPath<String>) -> Response<Body> {
    serve_embedded_or_disk(&app.root_dir, &format!("img/{}", path))
}
async fn serve_logo_asset(State(app): State<Arc<AppState>>, AxumPath(path): AxumPath<String>) -> Response<Body> {
    serve_embedded_or_disk(&app.root_dir, &format!("logos/{}", path))
}
async fn serve_css_asset(State(app): State<Arc<AppState>>, AxumPath(path): AxumPath<String>) -> Response<Body> {
    serve_embedded_or_disk(&app.root_dir, &format!("css/{}", path))
}
async fn serve_js_asset(State(app): State<Arc<AppState>>, AxumPath(path): AxumPath<String>) -> Response<Body> {
    serve_embedded_or_disk(&app.root_dir, &format!("js/{}", path))
}
async fn serve_doc_file(State(app): State<Arc<AppState>>, AxumPath(path): AxumPath<String>) -> Response<Body> {
    let clean = path.trim_start_matches(['/', '\\']).replace('\\', "/");
    if !clean.is_empty() && !clean.split('/').any(|s| s == "..") {
        let disk = app.root_dir.join("docs").join(&clean);
        if disk.is_file() {
            if let Ok(bytes) = tokio::fs::read(&disk).await {
                return Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, mime_for_path(&clean))
                    .body(Body::from(bytes))
                    .unwrap();
            }
        }
        if clean == "PROTOCOL_NOTES.md" {
            return Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                .body(Body::from(PROTOCOL_NOTES_MD.as_bytes()))
                .unwrap();
        }
        if clean == "SUPPORTED_SCOREBOARDS.md" {
            return Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                .body(Body::from(SUPPORTED_SCOREBOARDS_MD.as_bytes()))
                .unwrap();
        }
    }
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .body(Body::from("Document not found"))
        .unwrap()
}

async fn serve_index(State(app): State<Arc<AppState>>) -> impl IntoResponse {
    read_html_rel(&app, "index.html").await
}

async fn serve_docs_page(State(app): State<Arc<AppState>>) -> impl IntoResponse {
    read_html_rel(&app, "docs.html").await
}

async fn serve_scorebug(State(app): State<Arc<AppState>>) -> impl IntoResponse {
    read_html_rel(&app, "scorebug.html").await
}

async fn serve_playtest_page(State(app): State<Arc<AppState>>) -> impl IntoResponse {
    read_html_rel(&app, "playtest.html").await
}

async fn serve_remote_page(State(app): State<Arc<AppState>>) -> impl IntoResponse {
    read_html_rel(&app, "remote.html").await
}

async fn serve_manifest(State(app): State<Arc<AppState>>) -> Response<Body> {
    match read_web_asset(&app.root_dir, "manifest.json") {
        Some((bytes, _)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/manifest+json; charset=utf-8")
            .body(Body::from(bytes))
            .unwrap(),
        None => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from("Missing manifest.json"))
            .unwrap(),
    }
}

async fn serve_service_worker(State(app): State<Arc<AppState>>) -> Response<Body> {
    match read_web_asset(&app.root_dir, "sw.js") {
        Some((bytes, _)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/javascript; charset=utf-8")
            .header("Service-Worker-Allowed", "/")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::from(bytes))
            .unwrap(),
        None => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from("Missing sw.js"))
            .unwrap(),
    }
}

async fn serve_overlay(
    State(app): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
) -> impl IntoResponse {
    let valid = [
        "goal", "shots", "penalty", "player", "period", "intro", "goalie", "powerplay", "stars",
        "replay", "ticker",
    ];
    if !valid.contains(&name.as_str()) {
        return (StatusCode::NOT_FOUND, Json(json!({"error": "Unknown overlay"}))).into_response();
    }
    read_html_rel(&app, &format!("overlays/{}.html", name)).await
}

// ============ WebSocket ============

async fn ws_handler(
    ws: WebSocketUpgrade,
    Extension(PeerIp(peer_ip)): Extension<PeerIp>,
    headers: HeaderMap,
    State(app): State<Arc<AppState>>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, app, peer_ip, headers))
}

async fn handle_socket(
    socket: WebSocket,
    app: Arc<AppState>,
    peer_ip: Option<IpAddr>,
    headers: HeaderMap,
) {
    let (mut sender, mut receiver) = socket.split();
    let mut rx = app.ws_tx.subscribe();

    // Send initial state, teams, and roster immediately
    let init_events = {
        let snap = app.system.read().unwrap().snapshot();
        let cfg = app.config.read().unwrap();
        let teams = json!({ "home": cfg.home_team, "away": cfg.away_team });
        let roster = app.roster.read().unwrap().clone();
        let poss = app.possession.lock().unwrap().snapshot();
        vec![
            WsEvent::new("state_update", snap),
            WsEvent::new("teams_update", teams),
            WsEvent::new("roster_update", roster),
            WsEvent::new("possession_update", poss),
        ]
    };

    for evt in init_events {
        if let Ok(txt) = serde_json::to_string(&evt) {
            if sender.send(Message::Text(txt.into())).await.is_err() {
                return;
            }
        }
    }

    let send_task = tokio::spawn(async move {
        while let Ok(evt) = rx.recv().await {
            if let Ok(txt) = serde_json::to_string(&evt) {
                if sender.send(Message::Text(txt.into())).await.is_err() {
                    break;
                }
            }
        }
    });

    let app_in = app.clone();
    let recv_task = tokio::spawn(async move {
        while let Some(Ok(msg)) = receiver.next().await {
            if let Message::Text(txt) = msg {
                if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                    let ev = val.get("event").and_then(|v| v.as_str()).unwrap_or("");
                    let data = val.get("data").cloned().unwrap_or(Value::Null);
                    if ev == "request_state" {
                        app_in.broadcast_state();
                        continue;
                    }
                    if !verify_request_control_auth(&app_in, peer_ip, &headers).is_authorized() {
                        continue;
                    }
                    match ev {
                        "update_score" => {
                            let mut sys = app_in.system.write().unwrap();
                            if let Some(h) = data.get("home").and_then(|v| v.as_u64()) {
                                sys.game.home_score = h as u32;
                            }
                            if let Some(a) = data.get("away").and_then(|v| v.as_u64()) {
                                sys.game.away_score = a as u32;
                            }
                            sys.game.touch();
                            drop(sys);
                            app_in.broadcast_state();
                        }
                        "update_clock" => {
                            if let Some(c) = data.get("clock").and_then(|v| v.as_str()) {
                                let mut sys = app_in.system.write().unwrap();
                                sys.game.clock = c.to_string();
                                sys.game.touch();
                                drop(sys);
                                app_in.broadcast_state();
                            }
                        }
                        "update_period" => {
                            if let Some(p) = data.get("period").and_then(|v| v.as_str()) {
                                let mut sys = app_in.system.write().unwrap();
                                sys.game.period = p.to_string();
                                sys.game.touch();
                                drop(sys);
                                app_in.broadcast_state();
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    });

    tokio::select! {
        _ = send_task => {},
        _ = recv_task => {},
    }
}

// ============ State & Manual Game Controls ============

async fn get_state(State(app): State<Arc<AppState>>) -> Json<Value> {
    let snap = app.system.read().unwrap().snapshot();
    Json(json!(snap))
}

async fn update_state(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    {
        let mut sys = app.system.write().unwrap();
        if let Some(v) = data.get("home").and_then(|v| v.as_u64()) {
            sys.game.home_score = v as u32;
        }
        if let Some(v) = data.get("away").and_then(|v| v.as_u64()) {
            sys.game.away_score = v as u32;
        }
        if let Some(v) = data.get("home_shots").and_then(|v| v.as_u64()) {
            sys.game.home_shots = v as u32;
        }
        if let Some(v) = data.get("away_shots").and_then(|v| v.as_u64()) {
            sys.game.away_shots = v as u32;
        }
        if let Some(v) = data.get("home_name").and_then(|v| v.as_str()) {
            sys.game.home_name = v.to_string();
        }
        if let Some(v) = data.get("away_name").and_then(|v| v.as_str()) {
            sys.game.away_name = v.to_string();
        }
        if let Some(v) = data.get("period").and_then(|v| v.as_str()) {
            sys.game.period = v.to_string();
        }
        if let Some(v) = data.get("clock").and_then(|v| v.as_str()) {
            sys.game.clock = v.to_string();
        }
        if let Some(arr) = data.get("home_penalties").and_then(|v| v.as_array()) {
            sys.game.home_penalties = arr.iter().filter_map(|x| x.as_u64().map(|n| n as u32)).collect();
        }
        if let Some(arr) = data.get("away_penalties").and_then(|v| v.as_array()) {
            sys.game.away_penalties = arr.iter().filter_map(|x| x.as_u64().map(|n| n as u32)).collect();
        }
        sys.game.touch();
    }
    let (hs, aws) = {
        let sys = app.system.read().unwrap();
        (sys.game.home_shots, sys.game.away_shots)
    };
    app.broadcast_state();
    app.emit("shots", json!({ "home": hs, "away": aws }));
    let snap = app.system.read().unwrap().snapshot();
    Json(json!({ "status": "ok", "state": snap }))
}

async fn trigger_goal(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> impl IntoResponse {
    let side = data
        .get("side")
        .and_then(|v| v.as_str())
        .unwrap_or("HOME")
        .to_uppercase();
    if side != "HOME" && side != "AWAY" {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "side must be HOME or AWAY"}))).into_response();
    }

    let (team_name, team_logo, prim_col, sec_col, period, clock) = {
        let mut sys = app.system.write().unwrap();
        if side == "HOME" {
            sys.game.home_score += 1;
        } else {
            sys.game.away_score += 1;
        }
        sys.game.last_goal = Some(side.clone());
        sys.game.touch();
        let cfg = app.config.read().unwrap();
        let tc = if side == "HOME" { &cfg.home_team } else { &cfg.away_team };
        (
            tc.name.clone(),
            tc.logo.clone(),
            tc.primary_color.clone(),
            tc.secondary_color.clone(),
            sys.game.period.clone(),
            sys.game.clock.clone(),
        )
    };
    let num = data.get("number").and_then(|v| v.as_str()).unwrap_or("00");
    let resolved_name = data
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| app.lookup_player_name(&side.to_lowercase(), num))
        .unwrap_or_else(|| team_name.clone());
    app.broadcast_state();
    app.emit(
        "goal",
        json!({
            "team": side.to_lowercase(),
            "team_name": team_name,
            "logo": team_logo,
            "primary_color": prim_col,
            "secondary_color": sec_col,
            "number": num,
            "name": resolved_name,
            "assists": data.get("assists").cloned().unwrap_or_else(|| json!([])),
            "period": period,
            "time": clock,
            "duration": 5000
        }),
    );
    app.emit("horn", json!({ "kind": "goal", "team": side.to_lowercase() }));
    if let Ok(mut c) = app.caspar.lock() {
        if c.is_connected() {
            c.trigger_goal(&side);
        }
    }
    Json(json!({ "status": "ok", "side": side })).into_response()
}

async fn add_penalty(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> impl IntoResponse {
    let side = data
        .get("side")
        .and_then(|v| v.as_str())
        .unwrap_or("HOME")
        .to_uppercase();
    let duration = data.get("duration").and_then(|v| v.as_u64()).unwrap_or(120) as u32;
    let player = data
        .get("player")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if side != "HOME" && side != "AWAY" {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Invalid side"}))).into_response();
    }

    {
        let mut sys = app.system.write().unwrap();
        let g = &mut sys.game;
        let (pens, details) = if side == "HOME" {
            (&mut g.home_penalties, &mut g.home_penalty_details)
        } else {
            (&mut g.away_penalties, &mut g.away_penalty_details)
        };
        if pens.len() < 2 {
            pens.push(duration);
            details.push(PenaltySlot {
                slot: pens.len() as u8,
                player,
                seconds: duration,
                time: format!("{}:{:02}", duration / 60, duration % 60),
            });
            g.touch();
        }
    }
    app.broadcast_state();
    Json(json!({ "status": "ok" })).into_response()
}

async fn clear_penalties(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    let side = data
        .get("side")
        .and_then(|v| v.as_str())
        .unwrap_or("ALL")
        .to_uppercase();
    {
        let mut sys = app.system.write().unwrap();
        if side == "HOME" || side == "ALL" {
            sys.game.home_penalties.clear();
            sys.game.home_penalty_details.clear();
        }
        if side == "AWAY" || side == "ALL" {
            sys.game.away_penalties.clear();
            sys.game.away_penalty_details.clear();
        }
        sys.game.touch();
    }
    app.broadcast_state();
    Json(json!({ "status": "ok" }))
}

async fn show_bug(State(app): State<Arc<AppState>>) -> Json<Value> {
    app.system.write().unwrap().bug_visible = true;
    app.broadcast_state();
    if let Ok(mut c) = app.caspar.lock() {
        if c.is_connected() {
            c.show_scorebug();
        }
    }
    Json(json!({ "status": "ok" }))
}

async fn hide_bug(State(app): State<Arc<AppState>>) -> Json<Value> {
    app.system.write().unwrap().bug_visible = false;
    app.broadcast_state();
    if let Ok(mut c) = app.caspar.lock() {
        if c.is_connected() {
            c.hide_scorebug();
        }
    }
    Json(json!({ "status": "ok" }))
}

async fn trigger_horn(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    let kind = data.get("kind").and_then(|v| v.as_str()).unwrap_or("goal");
    app.emit("horn", json!({ "kind": kind }));
    Json(json!({ "status": "ok", "kind": kind }))
}

// ============ Teams & Logos ============

async fn get_teams(State(app): State<Arc<AppState>>) -> Json<Value> {
    let cfg = app.config.read().unwrap();
    Json(json!({ "home": cfg.home_team, "away": cfg.away_team }))
}

async fn update_teams(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    {
        let mut cfg = app.config.write().unwrap();
        if let Some(h) = data.get("home") {
            apply_team_patch(&mut cfg.home_team, h);
        }
        if let Some(a) = data.get("away") {
            apply_team_patch(&mut cfg.away_team, a);
        }
    }
    {
        let cfg = app.config.read().unwrap();
        let mut sys = app.system.write().unwrap();
        sys.game.home_name = cfg.home_team.name.clone();
        sys.game.away_name = cfg.away_team.name.clone();
        sys.game.touch();
    }
    let teams_json = {
        let cfg = app.config.read().unwrap();
        json!({ "home": cfg.home_team, "away": cfg.away_team })
    };
    app.emit("teams_update", teams_json);
    app.broadcast_state();
    Json(json!({ "status": "ok", "message": "Teams updated" }))
}

fn apply_team_patch(target: &mut TeamConfig, v: &Value) {
    if let Some(s) = v.get("name").and_then(|x| x.as_str()) { target.name = s.to_string(); }
    if let Some(s) = v.get("short_name").and_then(|x| x.as_str()) { target.short_name = s.to_string(); }
    if let Some(s) = v.get("logo").and_then(|x| x.as_str()) { target.logo = s.to_string(); }
    if let Some(s) = v.get("primary_color").or_else(|| v.get("color")).and_then(|x| x.as_str()) {
        target.primary_color = s.to_string();
    }
    if let Some(s) = v.get("secondary_color").and_then(|x| x.as_str()) {
        target.secondary_color = s.to_string();
    }
}

async fn list_logos(State(app): State<Arc<AppState>>) -> Json<Value> {
    let mut set = HashSet::new();
    for dir in [
        app.root_dir.join("web").join("logos"),
        user_data_dir().join("logos"),
    ] {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                    if matches!(ext.to_lowercase().as_str(), "png" | "jpg" | "jpeg" | "svg" | "gif" | "webp") {
                        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                            set.insert(name.to_string());
                        }
                    }
                }
            }
        }
    }
    for name in list_embedded_logos() {
        set.insert(name);
    }
    let mut logos: Vec<String> = set.into_iter().collect();
    logos.sort();
    Json(json!({ "logos": logos }))
}

async fn upload_logo(State(app): State<Arc<AppState>>, mut multipart: Multipart) -> impl IntoResponse {
    let dir = if app.root_dir.join("web").join("index.html").is_file() {
        app.root_dir.join("web").join("logos")
    } else {
        user_data_dir().join("logos")
    };
    let _ = std::fs::create_dir_all(&dir);
    while let Ok(Some(field)) = multipart.next_field().await {
        if field.name() != Some("file") {
            continue;
        }
        let Some(raw_name) = field.file_name().map(|s| s.to_string()) else {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": "No file selected"}))).into_response();
        };
        let safe_name = Path::new(&raw_name)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let ext = Path::new(&safe_name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "svg" | "gif" | "webp") {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": "Invalid logo file type"}))).into_response();
        }
        let Ok(bytes) = field.bytes().await else {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": "Failed to read upload"}))).into_response();
        };
        let dest = dir.join(&safe_name);
        if std::fs::write(&dest, &bytes).is_err() {
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "Write failed"}))).into_response();
        }
        return Json(json!({ "status": "ok", "filename": safe_name })).into_response();
    }
    (StatusCode::BAD_REQUEST, Json(json!({"error": "No file field provided"}))).into_response()
}

// ============ Rosters ============

async fn get_all_rosters(State(app): State<Arc<AppState>>) -> Json<Value> {
    let r = app.roster.read().unwrap().clone();
    Json(json!(r))
}

async fn get_team_roster(State(app): State<Arc<AppState>>, AxumPath(team): AxumPath<String>) -> impl IntoResponse {
    let r = app.roster.read().unwrap().clone();
    match team.as_str() {
        "home" => Json(json!(r.home)).into_response(),
        "away" => Json(json!(r.away)).into_response(),
        _ => (StatusCode::BAD_REQUEST, Json(json!({"error": "Invalid team"}))).into_response(),
    }
}

async fn update_team_roster(
    State(app): State<Arc<AppState>>,
    AxumPath(team): AxumPath<String>,
    Json(data): Json<Value>,
) -> impl IntoResponse {
    if team != "home" && team != "away" {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Invalid team"}))).into_response();
    }
    let parsed: crate::core::state::TeamRoster = match serde_json::from_value(data) {
        Ok(v) => v,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({"error": e.to_string()}))).into_response(),
    };
    let roster_snapshot = {
        let mut r = app.roster.write().unwrap();
        if team == "home" { r.home = parsed; } else { r.away = parsed; }
        r.clone()
    };
    let _ = save_roster_to_disk(&app.root_dir.join("config").join("roster.json"), &roster_snapshot);
    app.emit("roster_update", &roster_snapshot);
    Json(json!({ "status": "ok" })).into_response()
}

async fn add_roster_player(
    State(app): State<Arc<AppState>>,
    AxumPath(team): AxumPath<String>,
    Json(data): Json<Value>,
) -> impl IntoResponse {
    if team != "home" && team != "away" {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Invalid team"}))).into_response();
    }
    let Some(num) = data.get("number").and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Player number required"}))).into_response();
    };
    let player = RosterPlayer {
        number: num.clone(),
        name: data.get("name").and_then(|v| v.as_str()).unwrap_or("PLAYER").to_uppercase(),
        position: data.get("position").and_then(|v| v.as_str()).unwrap_or("F").to_uppercase(),
        goals: data.get("goals").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
        assists: data.get("assists").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
    };

    let roster_snapshot = {
        let mut r = app.roster.write().unwrap();
        let list = if team == "home" { &mut r.home.players } else { &mut r.away.players };
        if let Some(existing) = list.iter_mut().find(|p| p.number == num) {
            *existing = player.clone();
        } else {
            list.push(player.clone());
        }
        list.sort_by_key(|p| p.number.parse::<u32>().unwrap_or(999));
        r.clone()
    };
    let _ = save_roster_to_disk(&app.root_dir.join("config").join("roster.json"), &roster_snapshot);
    app.emit("roster_update", &roster_snapshot);
    Json(json!({ "status": "ok", "player": player })).into_response()
}

async fn remove_roster_player(
    State(app): State<Arc<AppState>>,
    AxumPath((team, number)): AxumPath<(String, String)>,
) -> impl IntoResponse {
    if team != "home" && team != "away" {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Invalid team"}))).into_response();
    }
    let roster_snapshot = {
        let mut r = app.roster.write().unwrap();
        let list = if team == "home" { &mut r.home.players } else { &mut r.away.players };
        list.retain(|p| p.number != number);
        r.clone()
    };
    let _ = save_roster_to_disk(&app.root_dir.join("config").join("roster.json"), &roster_snapshot);
    app.emit("roster_update", &roster_snapshot);
    Json(json!({ "status": "ok" })).into_response()
}

async fn update_player_stats(
    State(app): State<Arc<AppState>>,
    AxumPath((team, number)): AxumPath<(String, String)>,
    Json(data): Json<Value>,
) -> impl IntoResponse {
    if team != "home" && team != "away" {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Invalid team"}))).into_response();
    }
    let mut updated = None;
    let roster_snapshot = {
        let mut r = app.roster.write().unwrap();
        let list = if team == "home" { &mut r.home.players } else { &mut r.away.players };
        if let Some(p) = list.iter_mut().find(|p| p.number == number) {
            if data.get("add_goal").and_then(|v| v.as_bool()).unwrap_or(false) {
                p.goals += 1;
            }
            if data.get("add_assist").and_then(|v| v.as_bool()).unwrap_or(false) {
                p.assists += 1;
            }
            if let Some(g) = data.get("goals").and_then(|v| v.as_u64()) {
                p.goals = g as u32;
            }
            if let Some(a) = data.get("assists").and_then(|v| v.as_u64()) {
                p.assists = a as u32;
            }
            updated = Some(p.clone());
        }
        r.clone()
    };
    let Some(player) = updated else {
        return (StatusCode::NOT_FOUND, Json(json!({"error": "Player not found"}))).into_response();
    };
    let _ = save_roster_to_disk(&app.root_dir.join("config").join("roster.json"), &roster_snapshot);
    app.emit("roster_update", &roster_snapshot);
    Json(json!({ "status": "ok", "player": player })).into_response()
}

async fn reset_roster_stats(State(app): State<Arc<AppState>>) -> Json<Value> {
    let roster_snapshot = {
        let mut r = app.roster.write().unwrap();
        let roster = &mut *r;
        for p in roster.home.players.iter_mut().chain(roster.away.players.iter_mut()) {
            p.goals = 0;
            p.assists = 0;
        }
        roster.clone()
    };
    let _ = save_roster_to_disk(&app.root_dir.join("config").join("roster.json"), &roster_snapshot);
    app.emit("roster_update", &roster_snapshot);
    Json(json!({ "status": "ok" }))
}

// ============ Overlays ============

async fn list_overlays(State(app): State<Arc<AppState>>) -> Json<Value> {
    let port = app.config.read().unwrap().web.port;
    let base = format!("http://localhost:{}", port);
    Json(json!({
        "overlays": [
            {"name": "scorebug", "description": "Main scorebug", "url": format!("{}/overlay", base)},
            {"name": "goal", "description": "Goal celebration splash", "url": format!("{}/overlay/goal", base)},
            {"name": "shots", "description": "Shot on goal counter", "url": format!("{}/overlay/shots", base)},
            {"name": "penalty", "description": "Penalty box display", "url": format!("{}/overlay/penalty", base)},
            {"name": "player", "description": "Player card lower third", "url": format!("{}/overlay/player", base)},
            {"name": "period", "description": "Period summary", "url": format!("{}/overlay/period", base)},
            {"name": "intro", "description": "Game intro matchup", "url": format!("{}/overlay/intro", base)},
            {"name": "goalie", "description": "Goalie statistics", "url": format!("{}/overlay/goalie", base)},
            {"name": "powerplay", "description": "Power play graphic", "url": format!("{}/overlay/powerplay", base)},
            {"name": "stars", "description": "Three stars of the game", "url": format!("{}/overlay/stars", base)},
            {"name": "replay", "description": "Replay bug indicator", "url": format!("{}/overlay/replay", base)},
            {"name": "ticker", "description": "Scores ticker crawl", "url": format!("{}/overlay/ticker", base)}
        ]
    }))
}

async fn overlay_goal(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    let (period, clock) = {
        let sys = app.system.read().unwrap();
        (sys.game.period.clone(), sys.game.clock.clone())
    };
    let team = data.get("team").and_then(|v| v.as_str()).unwrap_or("home").to_lowercase();
    let team_cfg = {
        let cfg = app.config.read().unwrap();
        if team == "away" { cfg.away_team.clone() } else { cfg.home_team.clone() }
    };
    let num = data.get("number").and_then(|v| v.as_str()).unwrap_or("00");
    let resolved_name = data
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .or_else(|| app.lookup_player_name(&team, num))
        .unwrap_or_else(|| team_cfg.name.clone());

    let payload = json!({
        "team": team,
        "team_name": data.get("team_name").and_then(|v| v.as_str()).unwrap_or(&team_cfg.name),
        "logo": data.get("logo").and_then(|v| v.as_str()).unwrap_or(&team_cfg.logo),
        "primary_color": data.get("primary_color").and_then(|v| v.as_str()).unwrap_or(&team_cfg.primary_color),
        "secondary_color": data.get("secondary_color").and_then(|v| v.as_str()).unwrap_or(&team_cfg.secondary_color),
        "number": num,
        "name": resolved_name,
        "assists": data.get("assists").cloned().unwrap_or_else(|| json!([])),
        "period": data.get("period").and_then(|v| v.as_str()).unwrap_or(&period),
        "time": data.get("time").and_then(|v| v.as_str()).unwrap_or(&clock),
        "duration": data.get("duration").and_then(|v| v.as_u64()).unwrap_or(5000)
    });
    app.emit("goal", &payload);
    app.emit("horn", json!({ "kind": "goal", "team": team }));
    Json(json!({ "status": "ok", "data": payload }))
}

async fn overlay_goal_hide(State(app): State<Arc<AppState>>) -> Json<Value> {
    app.emit("hide_goal", json!({}));
    Json(json!({ "status": "ok" }))
}
async fn overlay_shots(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    app.emit("shots", &data);
    Json(json!({ "status": "ok", "data": data }))
}
async fn overlay_penalty(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    app.emit("penalties", &data);
    Json(json!({ "status": "ok" }))
}
async fn overlay_penalty_add(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    app.emit("add_penalty", &data);
    Json(json!({ "status": "ok" }))
}
async fn overlay_player(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    app.emit("show_player", &data);
    Json(json!({ "status": "ok" }))
}
async fn overlay_player_hide(State(app): State<Arc<AppState>>) -> Json<Value> {
    app.emit("hide_player", json!({}));
    Json(json!({ "status": "ok" }))
}
async fn overlay_period(State(app): State<Arc<AppState>>, mut data: Json<Value>) -> Json<Value> {
    let (hs, aws, per) = {
        let sys = app.system.read().unwrap();
        (sys.game.home_score, sys.game.away_score, sys.game.period.clone())
    };
    if let Some(obj) = data.0.as_object_mut() {
        obj.entry("homeScore").or_insert(json!(hs));
        obj.entry("awayScore").or_insert(json!(aws));
        obj.entry("period").or_insert(json!(per));
    }
    app.emit("period_summary", &data.0);
    Json(json!({ "status": "ok" }))
}
async fn overlay_period_hide(State(app): State<Arc<AppState>>) -> Json<Value> {
    app.emit("hide_period_summary", json!({}));
    Json(json!({ "status": "ok" }))
}
async fn overlay_intro(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    app.emit("game_intro", &data);
    Json(json!({ "status": "ok" }))
}
async fn overlay_intro_hide(State(app): State<Arc<AppState>>) -> Json<Value> {
    app.emit("hide_game_intro", json!({}));
    Json(json!({ "status": "ok" }))
}
async fn overlay_goalie(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    app.emit("show_goalie", &data);
    Json(json!({ "status": "ok" }))
}
async fn overlay_goalie_hide(State(app): State<Arc<AppState>>) -> Json<Value> {
    app.emit("hide_goalie", json!({}));
    Json(json!({ "status": "ok" }))
}
async fn overlay_powerplay(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    app.emit("power_play", &data);
    app.emit("horn", json!({ "kind": "pp" }));
    Json(json!({ "status": "ok" }))
}
async fn overlay_powerplay_hide(State(app): State<Arc<AppState>>) -> Json<Value> {
    app.emit("hide_power_play", json!({}));
    Json(json!({ "status": "ok" }))
}
async fn overlay_stars(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    app.emit("three_stars", &data);
    Json(json!({ "status": "ok" }))
}
async fn overlay_stars_hide(State(app): State<Arc<AppState>>) -> Json<Value> {
    app.emit("hide_three_stars", json!({}));
    Json(json!({ "status": "ok" }))
}
async fn overlay_replay(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    app.emit("replay", &data);
    Json(json!({ "status": "ok" }))
}
async fn overlay_replay_hide(State(app): State<Arc<AppState>>) -> Json<Value> {
    app.emit("hide_replay", json!({}));
    Json(json!({ "status": "ok" }))
}
async fn overlay_ticker(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    app.emit("ticker", &data);
    Json(json!({ "status": "ok" }))
}
async fn overlay_ticker_hide(State(app): State<Arc<AppState>>) -> Json<Value> {
    app.emit("hide_ticker", json!({}));
    Json(json!({ "status": "ok" }))
}

// ============ Serial, Protocol & Capture Replay ============

fn replay_dirs(app: &AppState) -> Vec<PathBuf> {
    let fixtures = app.root_dir.join("tests").join("fixtures");
    let data_logs = dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("slap")
        .join("logs");
    vec![fixtures, data_logs.join("replays"), data_logs]
}

fn resolve_replay_path(app: &AppState, file_ref: &str) -> Result<PathBuf, String> {
    let req_name = Path::new(file_ref)
        .file_name()
        .ok_or_else(|| "Invalid file reference".to_string())?;
    for dir in replay_dirs(app) {
        let candidate = dir.join(req_name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    let p = PathBuf::from(file_ref);
    if p.is_file() {
        if let Ok(canon) = p.canonicalize() {
            for dir in replay_dirs(app) {
                if let Ok(d_canon) = dir.canonicalize() {
                    if canon.starts_with(&d_canon) {
                        return Ok(canon);
                    }
                }
            }
        }
    }
    Err(format!("Capture file not found: {}", file_ref))
}

async fn api_serial_ports() -> Json<Value> {
    Json(json!({ "ports": list_serial_ports() }))
}

async fn api_serial_status(State(app): State<Arc<AppState>>) -> Json<Value> {
    let cfg = app.config.read().unwrap().clone();
    let sys = app.system.read().unwrap().snapshot();
    let det = app.parser.lock().unwrap().get_detection_status();
    let reader_active = app.serial.lock().unwrap().reader_active;
    let replay = app.replay.lock().unwrap().status.clone();
    Json(json!({
        "configured_port": cfg.serial.port,
        "baudrate": cfg.serial.baudrate,
        "protocol_mode": cfg.serial.protocol_mode,
        "detected_protocol": det.detected_variant,
        "detection": det,
        "connected": sys.serial_connected,
        "reader_active": reader_active,
        "simulator_mode": cfg.simulator.enabled,
        "replay": replay,
    }))
}

async fn api_serial_config(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    let mut cfg = app.config.write().unwrap();
    if let Some(p) = data.get("port").and_then(|v| v.as_str()) {
        cfg.serial.port = p.to_string();
    }
    if let Some(b) = data.get("baudrate").and_then(|v| v.as_u64()) {
        cfg.serial.baudrate = b as u32;
    }
    if let Some(m) = data.get("protocol_mode").and_then(|v| v.as_str()) {
        if let Some(pm) = ProtocolMode::from_str_opt(m) {
            cfg.serial.protocol_mode = pm.as_str().to_string();
            app.parser.lock().unwrap().set_protocol_mode(pm);
        }
    }
    Json(json!({
        "status": "ok",
        "port": cfg.serial.port,
        "baudrate": cfg.serial.baudrate,
        "protocol_mode": cfg.serial.protocol_mode,
    }))
}

async fn api_serial_connect(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> impl IntoResponse {
    {
        let mut cfg = app.config.write().unwrap();
        if let Some(p) = data.get("port").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            cfg.serial.port = p.to_string();
        }
        if let Some(b) = data.get("baudrate").and_then(|v| v.as_u64()) {
            cfg.serial.baudrate = b as u32;
        }
        if let Some(m) = data.get("protocol_mode").and_then(|v| v.as_str()) {
            if let Some(pm) = ProtocolMode::from_str_opt(m) {
                cfg.serial.protocol_mode = pm.as_str().to_string();
                app.parser.lock().unwrap().set_protocol_mode(pm);
            }
        }
    }

    stop_replay(&app);
    stop_simulator(&app);

    let (port, baud) = {
        let cfg = app.config.read().unwrap();
        (cfg.serial.port.clone(), cfg.serial.baudrate)
    };
    if port.is_empty() {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "No serial port configured"}))).into_response();
    }
    match start_serial_reader(app, &port, baud) {
        Ok(()) => Json(json!({ "status": "ok", "message": format!("Connected to {} @ {}", port, baud), "port": port, "baudrate": baud })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_serial_disconnect(State(app): State<Arc<AppState>>) -> Json<Value> {
    stop_serial_reader(&app);
    Json(json!({ "status": "ok", "message": "Serial port disconnected" }))
}

async fn api_get_protocol(State(app): State<Arc<AppState>>) -> Json<Value> {
    let det = app.parser.lock().unwrap().get_detection_status();
    Json(json!({ "status": "ok", "protocol_mode": det.protocol_mode, "detection": det }))
}

async fn api_set_protocol(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> impl IntoResponse {
    let mode_str = data.get("mode").and_then(|v| v.as_str()).unwrap_or("auto");
    let Some(pm) = ProtocolMode::from_str_opt(mode_str) else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": format!("Invalid protocol mode: {}", mode_str)}))).into_response();
    };
    app.config.write().unwrap().serial.protocol_mode = pm.as_str().to_string();
    let det = {
        let mut p = app.parser.lock().unwrap();
        p.set_protocol_mode(pm);
        p.get_detection_status()
    };
    app.replay.lock().unwrap().status.protocol_mode = pm.as_str().to_string();
    Json(json!({ "status": "ok", "protocol_mode": pm.as_str(), "label": pm.label(), "detection": det })).into_response()
}

async fn api_list_replays(State(app): State<Arc<AppState>>) -> Json<Value> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for (idx, dir) in replay_dirs(&app).into_iter().enumerate() {
        let source = if idx == 0 { "built-in" } else { "recorded" };
        if let Ok(entries) = std::fs::read_dir(&dir) {
            let mut batch: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            batch.sort();
            for p in batch {
                if !p.is_file() {
                    continue;
                }
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
                if !matches!(ext.as_str(), "log" | "bin" | "txt") {
                    continue;
                }
                let name = p.file_name().unwrap().to_string_lossy().to_string();
                if seen.insert(name.clone()) {
                    let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                    files.push(json!({ "id": name, "name": name, "source": source, "size": size }));
                }
            }
        }
    }
    for (name, size) in list_embedded_fixtures() {
        if seen.insert(name.clone()) {
            files.push(json!({ "id": name, "name": name, "source": "built-in", "size": size }));
        }
    }
    let replay = app.replay.lock().unwrap().status.clone();
    Json(json!({ "status": "ok", "files": files, "replay": replay }))
}

async fn api_upload_replay(State(app): State<Arc<AppState>>, mut multipart: Multipart) -> impl IntoResponse {
    let dir = replay_dirs(&app)[1].clone();
    let _ = std::fs::create_dir_all(&dir);
    while let Ok(Some(field)) = multipart.next_field().await {
        if field.name() != Some("file") {
            continue;
        }
        let Some(raw_name) = field.file_name().map(|s| s.to_string()) else {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": "No file selected"}))).into_response();
        };
        let safe_name = Path::new(&raw_name)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let ext = Path::new(&safe_name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        if !matches!(ext.as_str(), "log" | "bin" | "txt") {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": "Allowed extensions: .log, .bin, .txt"}))).into_response();
        }
        let Ok(bytes) = field.bytes().await else {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": "Failed to read file"}))).into_response();
        };
        let dest = dir.join(&safe_name);
        if std::fs::write(&dest, &bytes).is_err() {
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "Save failed"}))).into_response();
        }
        return Json(json!({ "status": "ok", "id": safe_name, "name": safe_name, "size": bytes.len() })).into_response();
    }
    (StatusCode::BAD_REQUEST, Json(json!({"error": "No file provided"}))).into_response()
}

async fn api_start_replay(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> impl IntoResponse {
    let file_ref = data.get("file").and_then(|v| v.as_str()).unwrap_or("mp70_57byte_live.log");
    let speed = data.get("speed").and_then(|v| v.as_f64()).unwrap_or(1.0);
    let loop_rep = data.get("loop").and_then(|v| v.as_bool()).unwrap_or(true);
    let jump = data.get("jump_to_action").and_then(|v| v.as_bool()).unwrap_or(false);
    let paused = data.get("paused").and_then(|v| v.as_bool()).unwrap_or(false);
    let proto = data
        .get("protocol_mode")
        .and_then(|v| v.as_str())
        .and_then(ProtocolMode::from_str_opt);

    if let Ok(path) = resolve_replay_path(&app, file_ref) {
        stop_serial_reader(&app);
        stop_simulator(&app);
        return match start_replay(app, &path, speed, loop_rep, jump, paused, proto) {
            Ok(st) => Json(json!({ "status": "ok", "replay": st })).into_response(),
            Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
        };
    }

    if let Some(raw) = get_embedded_fixture_bytes(file_ref) {
        let name = Path::new(file_ref)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "capture.log".to_string());
        stop_serial_reader(&app);
        stop_simulator(&app);
        return match start_replay_from_bytes(app, name, raw, speed, loop_rep, jump, paused, proto) {
            Ok(st) => Json(json!({ "status": "ok", "replay": st })).into_response(),
            Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
        };
    }

    (StatusCode::NOT_FOUND, Json(json!({"error": format!("Capture file not found: {}", file_ref)}))).into_response()
}

async fn api_pause_replay(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    let paused = data.get("paused").and_then(|v| v.as_bool());
    Json(json!({ "status": "ok", "replay": pause_replay(&app, paused) }))
}

async fn api_seek_replay(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    let jump = data.get("jump_to_action").and_then(|v| v.as_bool()).unwrap_or(false)
        || data.get("action").and_then(|v| v.as_str()) == Some("jump_to_action");
    let frame = data.get("frame").and_then(|v| v.as_u64()).map(|n| n as usize);
    Json(json!({ "status": "ok", "replay": seek_replay(&app, frame, jump) }))
}

async fn api_speed_replay(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> Json<Value> {
    let speed = data.get("speed").and_then(|v| v.as_f64()).unwrap_or(1.0);
    Json(json!({ "status": "ok", "replay": set_replay_speed(&app, speed) }))
}

async fn api_stop_replay(State(app): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({ "status": "ok", "replay": stop_replay(&app) }))
}

async fn api_replay_status(State(app): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({ "status": "ok", "replay": app.replay.lock().unwrap().status.clone() }))
}

async fn api_serial_data(State(app): State<Arc<AppState>>) -> Json<Value> {
    let sys = app.system.read().unwrap().snapshot();
    let reader_active = app.serial.lock().unwrap().reader_active;
    let replay = app.replay.lock().unwrap().status.clone();
    let recording = app.recorder.lock().unwrap().status();
    let rate = app.fps.lock().unwrap().rate();

    let (det, stats, recent, last_raw_hex, last_raw_ascii, last_c, last_h) = {
        let p = app.parser.lock().unwrap();
        (
            p.get_detection_status(),
            p.stats.clone(),
            p.recent_frames.iter().cloned().collect::<Vec<_>>(),
            p.last_raw_hex.clone(),
            p.last_raw_ascii.clone(),
            p.last_c_frame.clone(),
            p.last_h_frame.clone(),
        )
    };

    Json(json!({
        "status": "ok",
        "serial": {
            "connected": sys.serial_connected || replay.active,
            "reader_active": reader_active,
            "replay_active": replay.active,
            "protocol_mode": det.protocol_mode,
            "detection": det,
            "packets_per_sec": (rate * 10.0).round() / 10.0,
            "last_raw_data": last_raw_hex,
            "last_raw_ascii": last_raw_ascii,
            "last_c_frame": last_c,
            "last_h_frame": last_h,
            "recent_frames": recent,
            "packet_stats": stats,
            "recording": recording,
            "replay": replay,
        }
    }))
}

async fn api_record_start(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> impl IntoResponse {
    let path = data.get("filepath").and_then(|v| v.as_str()).map(|s| s.to_string());
    match start_recording(&app, path) {
        Ok(p) => Json(json!({ "status": "ok", "path": p })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_record_stop(State(app): State<Arc<AppState>>) -> Json<Value> {
    let st = stop_recording(&app);
    Json(json!({ "status": "ok", "recording": st }))
}

// ============ Simulator ============

async fn api_sim_start(State(app): State<Arc<AppState>>) -> Json<Value> {
    stop_replay(&app);
    stop_serial_reader(&app);
    let speed = app.config.read().unwrap().simulator.speed_multiplier;
    start_simulator(app, speed);
    Json(json!({ "status": "ok" }))
}

async fn api_sim_stop(State(app): State<Arc<AppState>>) -> Json<Value> {
    stop_simulator(&app);
    Json(json!({ "status": "ok" }))
}

async fn api_sim_reset(State(app): State<Arc<AppState>>) -> Json<Value> {
    {
        let mut sys = app.system.write().unwrap();
        sys.game.home_score = 0;
        sys.game.away_score = 0;
        sys.game.home_shots = 0;
        sys.game.away_shots = 0;
        sys.game.period = "1".to_string();
        sys.game.clock = "20:00".to_string();
        sys.game.home_penalties.clear();
        sys.game.away_penalties.clear();
        sys.game.home_penalty_details.clear();
        sys.game.away_penalty_details.clear();
        sys.game.last_goal = None;
        sys.game.touch();
    }
    app.hockey.lock().unwrap().reset();
    app.broadcast_state();
    Json(json!({ "status": "ok" }))
}

// ============ Historic Video Overlay Playtest ============

async fn api_list_playtests(State(app): State<Arc<AppState>>) -> Json<Value> {
    let list = load_all_playtests(&app.root_dir);
    Json(json!({ "status": "ok", "playtests": list }))
}

async fn api_load_playtest(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> impl IntoResponse {
    let id = data.get("id").and_then(|v| v.as_str()).unwrap_or("redwings_1988_g5_p3");
    let pack = match load_playtest_by_id(&app.root_dir, id) {
        Ok(p) => p,
        Err(e) => return (StatusCode::NOT_FOUND, Json(json!({ "error": e }))).into_response(),
    };

    stop_serial_reader(&app);
    stop_replay(&app);
    stop_simulator(&app);

    {
        let mut cfg = app.config.write().unwrap();
        cfg.home_team = pack.teams.home.clone();
        cfg.away_team = pack.teams.away.clone();
    }
    {
        let mut r = app.roster.write().unwrap();
        *r = pack.roster.clone();
    }
    {
        let mut p = app.parser.lock().unwrap();
        p.reset_stats();
        p.set_protocol_mode(ProtocolMode::Auto);
    }
    app.hockey.lock().unwrap().reset();
    {
        let mut sys = app.system.write().unwrap();
        sys.bug_visible = true;
        sys.game.home_name = pack.teams.home.name.clone();
        sys.game.away_name = pack.teams.away.name.clone();
    }

    let teams_json = json!({ "home": pack.teams.home, "away": pack.teams.away });
    app.emit("teams_update", &teams_json);
    app.emit("roster_update", &pack.roster);

    let start_sec = data.get("start_sec").and_then(|v| v.as_f64()).unwrap_or(pack.default_start_sec);
    let synced = apply_playtest_sync(&app, &pack, start_sec, None, false);

    Json(json!({
        "status": "ok",
        "playtest": pack,
        "synced": synced,
    })).into_response()
}

async fn api_sync_playtest(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> impl IntoResponse {
    let id = data.get("id").and_then(|v| v.as_str()).unwrap_or("redwings_1988_g5_p3");
    let pack = match load_playtest_by_id(&app.root_dir, id) {
        Ok(p) => p,
        Err(e) => return (StatusCode::NOT_FOUND, Json(json!({ "error": e }))).into_response(),
    };
    let video_time = data.get("video_time").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let prev_time = data.get("prev_time").and_then(|v| v.as_f64());
    let trigger_events = data.get("trigger_events").and_then(|v| v.as_bool()).unwrap_or(true);

    let state = apply_playtest_sync(&app, &pack, video_time, prev_time, trigger_events);
    Json(json!({ "status": "ok", "state": state })).into_response()
}

// ============ CasparCG, System & Docs ============

async fn api_caspar_status(State(app): State<Arc<AppState>>) -> Json<Value> {
    let st = app.caspar.lock().unwrap().status();
    Json(json!(st))
}

async fn api_caspar_connect(State(app): State<Arc<AppState>>) -> impl IntoResponse {
    let res = app.caspar.lock().unwrap().connect();
    match res {
        Ok(()) => {
            app.system.write().unwrap().caspar_connected = true;
            app.broadcast_state();
            Json(json!({ "status": "ok", "connected": true })).into_response()
        }
        Err(e) => {
            app.system.write().unwrap().caspar_connected = false;
            app.broadcast_state();
            (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"status": "error", "connected": false, "error": e}))).into_response()
        }
    }
}

async fn api_caspar_disconnect(State(app): State<Arc<AppState>>) -> Json<Value> {
    app.caspar.lock().unwrap().disconnect();
    app.system.write().unwrap().caspar_connected = false;
    app.broadcast_state();
    Json(json!({ "status": "ok", "connected": false }))
}

async fn api_system_status(State(app): State<Arc<AppState>>) -> Json<Value> {
    let cfg = app.config.read().unwrap().clone();
    Json(json!({
        "status": "ok",
        "system": {
            "platform": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "pid": std::process::id(),
            "engine": "Rust / Axum"
        },
        "slap": {
            "version": env!("CARGO_PKG_VERSION"),
            "protocol_mode": cfg.serial.protocol_mode,
            "simulator_enabled": cfg.simulator.enabled
        }
    }))
}

#[derive(Deserialize)]
struct QrQuery {
    target: Option<String>,
}

async fn api_system_network(
    Extension(PeerIp(peer_ip)): Extension<PeerIp>,
    State(app): State<Arc<AppState>>,
) -> Json<Value> {
    let local_host = is_loopback_ip(peer_ip);
    let cfg = app.config.read().unwrap().clone();
    let detected = detect_lan_ipv4();
    let has_lan_ip = detected.is_some();
    let lan_ip = detected.unwrap_or_else(|| "127.0.0.1".to_string());
    let port = cfg.web.port;
    let remote_url = format!("http://{}:{}/remote", lan_ip, port);
    let desktop_url = format!("http://{}:{}/?desktop=1", lan_ip, port);
    if local_host {
        let pairing = current_pairing_info();
        let pair_remote_url = format!("{}?pair={}", remote_url, pairing.qr_token);
        Json(json!({
            "status": "ok",
            "lan_ip": lan_ip,
            "has_lan_ip": has_lan_ip,
            "port": port,
            "bind_host": cfg.web.host,
            "remote_url": remote_url,
            "pair_remote_url": pair_remote_url,
            "desktop_url": desktop_url,
            "pairing_pin": pairing.pin,
            "pairing_expires_in": pairing.expires_in_secs,
            "qr_svg_url": "/api/system/qr.svg"
        }))
    } else {
        Json(json!({
            "status": "ok",
            "lan_ip": lan_ip,
            "has_lan_ip": has_lan_ip,
            "port": port,
            "bind_host": cfg.web.host,
            "remote_url": remote_url,
            "desktop_url": desktop_url,
            "qr_svg_url": "/api/system/qr.svg"
        }))
    }
}

async fn api_system_qr_svg(
    Extension(PeerIp(peer_ip)): Extension<PeerIp>,
    State(app): State<Arc<AppState>>,
    Query(q): Query<QrQuery>,
) -> Response<Body> {
    let cfg = app.config.read().unwrap().clone();
    let ip = detect_lan_ipv4().unwrap_or_else(|| "127.0.0.1".to_string());
    let url = if q.target.as_deref() == Some("desktop") {
        format!("http://{}:{}/?desktop=1", ip, cfg.web.port)
    } else if is_loopback_ip(peer_ip) {
        let pairing = current_pairing_info();
        format!("http://{}:{}/remote?pair={}", ip, cfg.web.port, pairing.qr_token)
    } else {
        format!("http://{}:{}/remote", ip, cfg.web.port)
    };
    let Ok(code) = qrcode::QrCode::with_error_correction_level(url.as_bytes(), qrcode::EcLevel::M) else {
        return Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .body(Body::from("QR encode error"))
            .unwrap();
    };
    let w = code.width();
    let quiet = 4usize;
    let total = w + quiet * 2;
    let mut svg = String::with_capacity(total * 64);
    use std::fmt::Write;
    let _ = write!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {0} {0}" shape-rendering="crispEdges"><rect width="{0}" height="{0}" fill="#ffffff"/><path fill="#04101e" d=""##,
        total
    );
    for y in 0..w {
        for x in 0..w {
            if code[(x, y)] == qrcode::Color::Dark {
                let _ = write!(svg, "M{},{}h1v1h-1z", x + quiet, y + quiet);
            }
        }
    }
    svg.push_str(r##""/></svg>"##);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/svg+xml; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(svg))
        .unwrap()
}

async fn api_system_components(State(app): State<Arc<AppState>>) -> Json<Value> {
    Json(detect_all_components(&app))
}

#[derive(Deserialize)]
struct InstallReq {
    action: String,
}

async fn api_system_install(
    State(app): State<Arc<AppState>>,
    Json(req): Json<InstallReq>,
) -> impl IntoResponse {
    match trigger_install_action(app, &req.action) {
        Ok(st) => Json(json!({ "status": "ok", "task": st })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

async fn api_system_install_status() -> Json<Value> {
    Json(json!({ "status": "ok", "task": get_install_status() }))
}

async fn api_report_issue(
    State(app): State<Arc<AppState>>,
    Json(req): Json<IssueReportRequest>,
) -> impl IntoResponse {
    match submit_issue_report(&app, req) {
        Ok(val) => Json(val).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
    }
}

async fn api_submit_capture(
    State(app): State<Arc<AppState>>,
    Json(req): Json<CaptureSubmissionRequest>,
) -> impl IntoResponse {
    match submit_scoreboard_capture(&app, req) {
        Ok(val) => Json(val).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

async fn api_list_capture_submissions() -> Json<Value> {
    Json(json!({ "status": "ok", "submissions": list_capture_submissions() }))
}

async fn api_download_last_recording(State(app): State<Arc<AppState>>) -> Response<Body> {
    let path_opt = app.recorder.lock().unwrap().path.clone();
    let Some(path_str) = path_opt else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"error":"No raw serial recording file created in this session yet."}"#))
            .unwrap();
    };
    let p = PathBuf::from(&path_str);
    let fname = p
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "slap_capture.bin".to_string());
    match std::fs::read(&p) {
        Ok(bytes) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", fname),
            )
            .body(Body::from(bytes))
            .unwrap(),
        Err(e) => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"error": format!("Failed reading {}: {}", fname, e)}).to_string()))
            .unwrap(),
    }
}

async fn api_list_scoreboards(State(app): State<Arc<AppState>>) -> Response<Body> {
    let Some(raw) = read_config_str(&app.root_dir, "scoreboard_catalog.json") else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"error":"scoreboard_catalog.json not found"}"#))
            .unwrap();
    };
    let Ok(mut val) = serde_json::from_str::<Value>(&raw) else {
        return Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"error":"Invalid scoreboard_catalog.json"}"#))
            .unwrap();
    };
    let empty = Vec::new();
    let systems = val.get("systems").and_then(|v| v.as_array()).unwrap_or(&empty);
    let total = systems.len();
    let verified = systems.iter().filter(|s| s["support_status"] == "verified").count();
    let beta = systems.iter().filter(|s| s["support_status"] == "beta_decoder").count();
    let ready = systems.iter().filter(|s| s["support_status"] == "protocol_ready").count();
    let capture_needed = systems.iter().filter(|s| s["support_status"] == "capture_needed").count();
    let bridge = systems.iter().filter(|s| s["support_status"] == "hardware_bridge_required").count();
    if let Some(obj) = val.as_object_mut() {
        obj.insert("status".to_string(), json!("ok"));
        obj.insert(
            "summary".to_string(),
            json!({
                "total": total,
                "verified": verified,
                "beta_decoder": beta,
                "protocol_ready": ready,
                "capture_needed": capture_needed,
                "hardware_bridge_required": bridge,
                "tracker_doc_url": "/docs/file/SUPPORTED_SCOREBOARDS.md"
            }),
        );
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(val.to_string()))
        .unwrap()
}

async fn api_system_shutdown(
    Extension(PeerIp(peer_ip)): Extension<PeerIp>,
    headers: HeaderMap,
    State(app): State<Arc<AppState>>,
) -> Response<Body> {
    if !is_loopback_ip(peer_ip) {
        return Response::builder()
            .status(StatusCode::FORBIDDEN)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"error":"Shutdown allowed from localhost only"}"#))
            .unwrap();
    }
    let expected = app.shutdown_token.lock().unwrap().clone();
    let Some(expected_tok) = expected else {
        return Response::builder()
            .status(StatusCode::FORBIDDEN)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"error":"No SLAP_SHUTDOWN_TOKEN configured"}"#))
            .unwrap();
    };
    let provided = headers
        .get("x-slap-shutdown-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if provided != expected_tok {
        return Response::builder()
            .status(StatusCode::FORBIDDEN)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"error":"Invalid shutdown token"}"#))
            .unwrap();
    }
    let triggered = app.request_shutdown();
    Json(json!({ "status": "ok", "shutting_down": triggered })).into_response()
}

// ============ Phone Remote Device ACL ============

async fn api_acl_status(
    Extension(PeerIp(peer_ip)): Extension<PeerIp>,
    headers: HeaderMap,
    State(app): State<Arc<AppState>>,
) -> Json<Value> {
    let auth = verify_request_control_auth(&app, peer_ip, &headers);
    Json(json!({
        "status": "ok",
        "authorized": auth.is_authorized(),
        "is_localhost": auth.is_localhost(),
        "device_status": auth.status_str(),
        "device_name": auth.device_name()
    }))
}

#[derive(Deserialize)]
struct PairReq {
    code: String,
    #[serde(default)]
    device_name: String,
}

async fn api_acl_pair(
    Extension(PeerIp(peer_ip)): Extension<PeerIp>,
    headers: HeaderMap,
    State(app): State<Arc<AppState>>,
    Json(req): Json<PairReq>,
) -> Response<Body> {
    if !verify_pairing_secret(&req.code) {
        return Response::builder()
            .status(StatusCode::FORBIDDEN)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"error":"Invalid or expired pairing PIN / QR code."}"#))
            .unwrap();
    }
    let ip_str = peer_ip
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .chars()
        .take(180)
        .collect::<String>();
    let name = if req.device_name.trim().is_empty() {
        format!("Phone ({})", ip_str)
    } else {
        req.device_name.trim().chars().take(64).collect()
    };
    let token = generate_token_hex();
    let hash = sha256_hex(token.as_bytes());
    let dev_id = match app.db.lock().unwrap().insert_device(&name, &hash, "approved", &ip_str, &ua) {
        Ok(id) => id,
        Err(e) => {
            return Response::builder()
                .status(StatusCode::INTERNAL_SERVER_ERROR)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "error": e }).to_string()))
                .unwrap();
        }
    };
    app.emit("acl_update", json!({ "event": "paired", "device_id": dev_id }));
    let cookie = format!("slap_device_token={}; HttpOnly; SameSite=Lax; Path=/; Max-Age=2592000", token);
    let body = json!({
        "status": "ok",
        "authorized": true,
        "device_id": dev_id,
        "device_name": name
    })
    .to_string();
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::SET_COOKIE, cookie)
        .body(Body::from(body))
        .unwrap()
}

#[derive(Deserialize)]
struct AccessRequestBody {
    #[serde(default)]
    device_name: String,
}

async fn api_acl_request(
    Extension(PeerIp(peer_ip)): Extension<PeerIp>,
    headers: HeaderMap,
    State(app): State<Arc<AppState>>,
    Json(req): Json<AccessRequestBody>,
) -> Response<Body> {
    let ip_str = peer_ip
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .chars()
        .take(180)
        .collect::<String>();
    let name = if req.device_name.trim().is_empty() {
        format!("Phone ({})", ip_str)
    } else {
        req.device_name.trim().chars().take(64).collect()
    };
    let token = generate_token_hex();
    let hash = sha256_hex(token.as_bytes());
    let dev_id = match app.db.lock().unwrap().insert_device(&name, &hash, "pending", &ip_str, &ua) {
        Ok(id) => id,
        Err(e) => {
            return Response::builder()
                .status(StatusCode::INTERNAL_SERVER_ERROR)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "error": e }).to_string()))
                .unwrap();
        }
    };
    app.emit("acl_update", json!({ "event": "requested", "device_id": dev_id, "device_name": name }));
    let cookie = format!("slap_device_token={}; HttpOnly; SameSite=Lax; Path=/; Max-Age=2592000", token);
    let body = json!({
        "status": "ok",
        "authorized": false,
        "device_status": "pending",
        "device_id": dev_id,
        "device_name": name
    })
    .to_string();
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::SET_COOKIE, cookie)
        .body(Body::from(body))
        .unwrap()
}

async fn api_acl_list_devices(State(app): State<Arc<AppState>>) -> impl IntoResponse {
    let pairing = current_pairing_info();
    let cfg = app.config.read().unwrap().clone();
    let ip = detect_lan_ipv4().unwrap_or_else(|| "127.0.0.1".to_string());
    let pair_url = format!("http://{}:{}/remote?pair={}", ip, cfg.web.port, pairing.qr_token);
    match app.db.lock().unwrap().list_devices() {
        Ok(devices) => Json(json!({
            "status": "ok",
            "pairing": pairing,
            "pair_remote_url": pair_url,
            "devices": devices
        }))
        .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
    }
}

async fn api_acl_rotate(State(app): State<Arc<AppState>>) -> Json<Value> {
    let pairing = rotate_pairing_code();
    app.emit("acl_update", json!({ "event": "rotated" }));
    Json(json!({ "status": "ok", "pairing": pairing }))
}

async fn api_acl_approve(
    State(app): State<Arc<AppState>>,
    AxumPath(id): AxumPath<i64>,
) -> impl IntoResponse {
    match app.db.lock().unwrap().set_device_status(id, "approved") {
        Ok(true) => {
            app.emit("acl_update", json!({ "event": "approved", "device_id": id }));
            Json(json!({ "status": "ok", "device_id": id })).into_response()
        }
        Ok(false) => (StatusCode::NOT_FOUND, Json(json!({ "error": "Device not found" }))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
    }
}

async fn api_acl_revoke(
    State(app): State<Arc<AppState>>,
    AxumPath(id): AxumPath<i64>,
) -> impl IntoResponse {
    match app.db.lock().unwrap().set_device_status(id, "revoked") {
        Ok(true) => {
            app.emit("acl_update", json!({ "event": "revoked", "device_id": id }));
            Json(json!({ "status": "ok", "device_id": id })).into_response()
        }
        Ok(false) => (StatusCode::NOT_FOUND, Json(json!({ "error": "Device not found" }))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
    }
}

async fn api_acl_revoke_all(State(app): State<Arc<AppState>>) -> impl IntoResponse {
    match app.db.lock().unwrap().revoke_all_devices() {
        Ok(n) => {
            app.emit("acl_update", json!({ "event": "revoked_all", "count": n }));
            Json(json!({ "status": "ok", "revoked": n })).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
    }
}

// ============ Live Puck Possession & Auto-Goal Attribution ============

#[derive(Deserialize)]
struct PossessionSetReq {
    team: String,
    number: String,
    name: Option<String>,
    source: Option<String>,
    confidence: Option<f32>,
    ttl_secs: Option<u64>,
}

#[derive(Deserialize)]
struct PossessionConfigReq {
    enabled: Option<bool>,
    ttl_secs: Option<u64>,
    min_confidence: Option<f32>,
}

async fn api_get_possession(State(app): State<Arc<AppState>>) -> Json<Value> {
    let snap = app.possession.lock().unwrap().snapshot();
    Json(snap)
}

async fn api_set_possession(
    State(app): State<Arc<AppState>>,
    Json(req): Json<PossessionSetReq>,
) -> impl IntoResponse {
    let team_lc = req.team.trim().to_ascii_lowercase();
    if team_lc != "home" && team_lc != "away" {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "team must be home or away" }))).into_response();
    }
    let resolved_name = req
        .name
        .as_deref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| app.lookup_player_name(&team_lc, req.number.trim()))
        .unwrap_or_default();
    let src = req.source.as_deref().unwrap_or("manual");
    let conf = req.confidence.unwrap_or(1.0);

    let accepted = {
        let mut p = app.possession.lock().unwrap();
        p.set_touch(&team_lc, &req.number, &resolved_name, src, conf, req.ttl_secs)
    };
    let snap = app.possession.lock().unwrap().snapshot();
    if accepted {
        app.emit("possession_update", snap.clone());
    }
    Json(json!({ "status": "ok", "accepted": accepted, "possession": snap })).into_response()
}

async fn api_clear_possession(State(app): State<Arc<AppState>>) -> Json<Value> {
    {
        app.possession.lock().unwrap().clear();
    }
    let snap = app.possession.lock().unwrap().snapshot();
    app.emit("possession_update", snap.clone());
    Json(json!({ "status": "ok", "possession": snap }))
}

async fn api_config_possession(
    State(app): State<Arc<AppState>>,
    Json(req): Json<PossessionConfigReq>,
) -> Json<Value> {
    {
        let mut p = app.possession.lock().unwrap();
        if let Some(en) = req.enabled {
            p.enabled = en;
        }
        if let Some(t) = req.ttl_secs {
            p.ttl_secs = t.clamp(3, 120);
        }
        if let Some(mc) = req.min_confidence {
            p.min_confidence = mc.clamp(0.0, 1.0);
        }
    }
    let snap = app.possession.lock().unwrap().snapshot();
    app.emit("possession_update", snap.clone());
    Json(json!({ "status": "ok", "possession": snap }))
}

async fn api_list_docs(State(app): State<Arc<AppState>>) -> Json<Value> {
    let dir = app.root_dir.join("docs");
    let mut docs = Vec::new();
    let mut seen = HashSet::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if !p.is_file() {
                continue;
            }
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
            if !matches!(ext.as_str(), "pdf" | "md" | "txt" | "html" | "log") {
                continue;
            }
            let fname = p.file_name().unwrap().to_string_lossy().to_string();
            let stem = p.file_stem().unwrap().to_string_lossy().replace(['_', '-'], " ");
            let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            seen.insert(fname.clone());
            docs.push(json!({
                "name": stem,
                "filename": fname,
                "type": ext,
                "size": size,
                "url": format!("/docs/file/{}", fname),
            }));
        }
    }
    if seen.insert("PROTOCOL_NOTES.md".to_string()) {
        docs.push(json!({
            "name": "PROTOCOL NOTES",
            "filename": "PROTOCOL_NOTES.md",
            "type": "md",
            "size": PROTOCOL_NOTES_MD.len(),
            "url": "/docs/file/PROTOCOL_NOTES.md",
        }));
    }
    Json(json!({ "status": "ok", "docs": docs }))
}

// ============ Games & Stats DB ============

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<i64>,
}

#[derive(Deserialize)]
struct LeaderQuery {
    stat: Option<String>,
    limit: Option<i64>,
}

async fn api_list_games(State(app): State<Arc<AppState>>, Query(q): Query<LimitQuery>) -> impl IntoResponse {
    let res = app.db.lock().unwrap().get_recent_games(q.limit.unwrap_or(20));
    match res {
        Ok(games) => Json(json!({ "status": "ok", "games": games })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_create_game(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> impl IntoResponse {
    let (def_h, def_a) = {
        let sys = app.system.read().unwrap();
        (sys.game.home_name.clone(), sys.game.away_name.clone())
    };
    let h = data.get("home_team").and_then(|v| v.as_str()).unwrap_or(&def_h);
    let a = data.get("away_team").and_then(|v| v.as_str()).unwrap_or(&def_a);
    let venue = data.get("venue").and_then(|v| v.as_str()).unwrap_or("");
    match app.db.lock().unwrap().create_game(h, a, venue) {
        Ok(id) => Json(json!({ "status": "ok", "game_id": id })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_current_game(State(app): State<Arc<AppState>>) -> impl IntoResponse {
    match app.db.lock().unwrap().get_current_game() {
        Ok(g) => Json(json!({ "status": "ok", "game": g })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_get_game(State(app): State<Arc<AppState>>, AxumPath(id): AxumPath<i64>) -> impl IntoResponse {
    match app.db.lock().unwrap().get_game(id) {
        Ok(Some(g)) => Json(json!({ "status": "ok", "game": g })).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, Json(json!({"error": "Game not found"}))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_end_game(
    State(app): State<Arc<AppState>>,
    AxumPath(id): AxumPath<i64>,
    Json(data): Json<Value>,
) -> impl IntoResponse {
    let status = data.get("status").and_then(|v| v.as_str()).unwrap_or("final");
    let (hs, aws, hsh, ash) = {
        let g = &app.system.read().unwrap().game;
        (g.home_score as i64, g.away_score as i64, g.home_shots as i64, g.away_shots as i64)
    };
    match app.db.lock().unwrap().end_game(id, status, hs, aws, hsh, ash) {
        Ok(true) => Json(json!({ "status": "ok" })).into_response(),
        Ok(false) => (StatusCode::NOT_FOUND, Json(json!({"error": "Game not found"}))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_delete_game(State(app): State<Arc<AppState>>, AxumPath(id): AxumPath<i64>) -> impl IntoResponse {
    match app.db.lock().unwrap().delete_game(id) {
        Ok(true) => Json(json!({ "status": "ok" })).into_response(),
        Ok(false) => (StatusCode::NOT_FOUND, Json(json!({"error": "Game not found"}))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_game_events(State(app): State<Arc<AppState>>, AxumPath(id): AxumPath<i64>) -> impl IntoResponse {
    match app.db.lock().unwrap().get_game_events(id) {
        Ok(events) => Json(json!({ "status": "ok", "events": events })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_log_goal(
    State(app): State<Arc<AppState>>,
    AxumPath(id): AxumPath<i64>,
    Json(data): Json<Value>,
) -> impl IntoResponse {
    let (def_p, def_c) = {
        let g = &app.system.read().unwrap().game;
        (g.period.parse::<i64>().unwrap_or(1), g.clock.clone())
    };
    let team = data.get("team").and_then(|v| v.as_str()).unwrap_or("home");
    let period = data.get("period").and_then(|v| v.as_i64()).unwrap_or(def_p);
    let gt = data.get("game_time").and_then(|v| v.as_str()).unwrap_or(&def_c);
    let pnum = data.get("player_number").and_then(|v| v.as_str()).unwrap_or("");
    let pname = data.get("player_name").and_then(|v| v.as_str()).unwrap_or("");
    let a1num = data.get("assist1_number").and_then(|v| v.as_str()).unwrap_or("");
    let a1name = data.get("assist1_name").and_then(|v| v.as_str()).unwrap_or("");
    let a2num = data.get("assist2_number").and_then(|v| v.as_str()).unwrap_or("");
    let a2name = data.get("assist2_name").and_then(|v| v.as_str()).unwrap_or("");
    match app.db.lock().unwrap().log_goal(id, team, period, gt, pnum, pname, a1num, a1name, a2num, a2name) {
        Ok(eid) => Json(json!({ "status": "ok", "event_id": eid })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_log_penalty(
    State(app): State<Arc<AppState>>,
    AxumPath(id): AxumPath<i64>,
    Json(data): Json<Value>,
) -> impl IntoResponse {
    let (def_p, def_c) = {
        let g = &app.system.read().unwrap().game;
        (g.period.parse::<i64>().unwrap_or(1), g.clock.clone())
    };
    let team = data.get("team").and_then(|v| v.as_str()).unwrap_or("home");
    let period = data.get("period").and_then(|v| v.as_i64()).unwrap_or(def_p);
    let gt = data.get("game_time").and_then(|v| v.as_str()).unwrap_or(&def_c);
    let pnum = data.get("player_number").and_then(|v| v.as_str()).unwrap_or("");
    let pname = data.get("player_name").and_then(|v| v.as_str()).unwrap_or("");
    let mins = data.get("penalty_minutes").and_then(|v| v.as_i64()).unwrap_or(2);
    let ptype = data.get("penalty_type").and_then(|v| v.as_str()).unwrap_or("");
    match app.db.lock().unwrap().log_penalty(id, team, period, gt, pnum, pname, mins, ptype) {
        Ok(eid) => Json(json!({ "status": "ok", "event_id": eid })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_stat_leaders(State(app): State<Arc<AppState>>, Query(q): Query<LeaderQuery>) -> impl IntoResponse {
    let stat = q.stat.as_deref().unwrap_or("points");
    let limit = q.limit.unwrap_or(10);
    match app.db.lock().unwrap().get_season_leaders(stat, limit) {
        Ok(leaders) => Json(json!({ "status": "ok", "leaders": leaders })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

// ============ Reusable SQLite Team Database ============

async fn api_list_saved_teams(State(app): State<Arc<AppState>>) -> impl IntoResponse {
    match app.db.lock().unwrap().list_saved_teams() {
        Ok(teams) => Json(json!({ "status": "ok", "teams": teams })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_upsert_saved_team(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> impl IntoResponse {
    let id = data.get("id").and_then(|v| v.as_i64());
    let name = data.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let short_name = data.get("short_name").and_then(|v| v.as_str()).unwrap_or("TM");
    let logo = data.get("logo").and_then(|v| v.as_str()).unwrap_or("/logos/home.svg");
    let prim = data.get("primary_color").and_then(|v| v.as_str()).unwrap_or("#1d6ce0");
    let sec = data.get("secondary_color").and_then(|v| v.as_str()).unwrap_or("#0f3f8f");
    let acc = data.get("accent_color").and_then(|v| v.as_str()).unwrap_or("#38bdf8");
    let players: Vec<RosterPlayer> = data
        .get("players")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();

    match app
        .db
        .lock()
        .unwrap()
        .upsert_saved_team(id, name, short_name, logo, prim, sec, acc, &players)
    {
        Ok(team) => Json(json!({ "status": "ok", "team": team })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_delete_saved_team(State(app): State<Arc<AppState>>, AxumPath(id): AxumPath<i64>) -> impl IntoResponse {
    match app.db.lock().unwrap().delete_saved_team(id) {
        Ok(true) => Json(json!({ "status": "ok" })).into_response(),
        Ok(false) => (StatusCode::NOT_FOUND, Json(json!({"error": "Saved team not found"}))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_save_current_team(State(app): State<Arc<AppState>>, Json(data): Json<Value>) -> impl IntoResponse {
    let side = data.get("side").and_then(|v| v.as_str()).unwrap_or("home").to_lowercase();
    if side != "home" && side != "away" {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "side must be home or away"}))).into_response();
    }
    let team_cfg = {
        let cfg = app.config.read().unwrap();
        if side == "home" { cfg.home_team.clone() } else { cfg.away_team.clone() }
    };
    let players = {
        let r = app.roster.read().unwrap();
        if side == "home" { r.home.players.clone() } else { r.away.players.clone() }
    };
    match app.db.lock().unwrap().upsert_saved_team(
        None,
        &team_cfg.name,
        &team_cfg.short_name,
        &team_cfg.logo,
        &team_cfg.primary_color,
        &team_cfg.secondary_color,
        "#38bdf8",
        &players,
    ) {
        Ok(team) => Json(json!({ "status": "ok", "team": team })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_apply_saved_team(
    State(app): State<Arc<AppState>>,
    AxumPath(id): AxumPath<i64>,
    Json(data): Json<Value>,
) -> impl IntoResponse {
    let side = data.get("side").and_then(|v| v.as_str()).unwrap_or("home").to_lowercase();
    if side != "home" && side != "away" {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "side must be home or away"}))).into_response();
    }
    let saved = match app.db.lock().unwrap().get_saved_team(id) {
        Ok(Some(t)) => t,
        Ok(None) => return (StatusCode::NOT_FOUND, Json(json!({"error": "Saved team not found"}))).into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    };

    let patch = TeamConfig {
        name: saved.name.clone(),
        short_name: saved.short_name.clone(),
        logo: saved.logo.clone(),
        primary_color: saved.primary_color.clone(),
        secondary_color: saved.secondary_color.clone(),
    };

    let teams_json = {
        let mut cfg = app.config.write().unwrap();
        if side == "home" {
            cfg.home_team = patch.clone();
        } else {
            cfg.away_team = patch.clone();
        }
        json!({ "home": cfg.home_team, "away": cfg.away_team })
    };

    {
        let mut sys = app.system.write().unwrap();
        if side == "home" {
            sys.game.home_name = saved.name.clone();
        } else {
            sys.game.away_name = saved.name.clone();
        }
        sys.game.touch();
    }

    let roster_snapshot = {
        let mut r = app.roster.write().unwrap();
        if side == "home" {
            r.home.players = saved.players.clone();
        } else {
            r.away.players = saved.players.clone();
        }
        r.clone()
    };

    app.emit("teams_update", &teams_json);
    app.emit("roster_update", &roster_snapshot);
    app.broadcast_state();

    Json(json!({ "status": "ok", "side": side, "team": saved })).into_response()
}
