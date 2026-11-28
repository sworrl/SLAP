use clap::Parser;
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;

use slap::config::Config;
use slap::core::AppState;
use slap::db::Database;
use slap::parser::ProtocolMode;
use slap::serial::{start_replay, start_replay_from_bytes, start_serial_reader, start_simulator};
use slap::web::build_router;

#[derive(Parser, Debug)]
#[command(name = "slap", version, about = "SLAP - Scoreboard Live Automation Platform")]
struct Cli {
    /// Path to JSON configuration file
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Web server bind port
    #[arg(short, long)]
    port: Option<u16>,

    /// Web server bind host
    #[arg(long)]
    host: Option<String>,

    /// Serial port device (e.g. COM3 or /dev/ttyUSB0)
    #[arg(long)]
    serial: Option<String>,

    /// Serial baud rate
    #[arg(long)]
    baud: Option<u32>,

    /// MP-70 protocol mode (auto, mp70_hockey_57, mp70_hockey_55, mp70_legacy_80, ascii)
    #[arg(long)]
    protocol: Option<String>,

    /// Replay a captured MP-70 .log or .bin file
    #[arg(long)]
    replay: Option<PathBuf>,

    /// Replay speed multiplier
    #[arg(long, default_value_t = 1.0)]
    replay_speed: f64,

    /// Run built-in hockey game simulator (emits MP-70 57-byte packets)
    #[arg(short, long)]
    simulate: bool,

    /// Disable CasparCG connection on startup
    #[arg(long)]
    no_caspar: bool,

    /// Hide console window and run in system tray app mode (Windows)
    #[arg(long)]
    tray: bool,

    /// Disable Windows system tray icon (headless / service mode)
    #[arg(long)]
    no_tray: bool,

    /// Open Control Room URL in browser on startup
    #[arg(long)]
    open: bool,

    /// Do not auto-open browser window on startup
    #[arg(long)]
    no_open: bool,

    /// Enable debug logging
    #[arg(short, long)]
    debug: bool,
}

fn is_slap_already_running(port: u16) -> bool {
    let Ok(addr) = format!("127.0.0.1:{}", port).parse::<std::net::SocketAddr>() else {
        return false;
    };
    let Ok(mut stream) =
        std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(400))
    else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(400)));
    let _ = std::io::Write::write_all(
        &mut stream,
        b"GET /api/system/status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    let mut buf = [0u8; 1024];
    let n = std::io::Read::read(&mut stream, &mut buf).unwrap_or(0);
    String::from_utf8_lossy(&buf[..n]).contains("Rust / Axum")
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let no_args = std::env::args_os().len() == 1;
    let double_clicked = no_args && slap::tray::launched_by_double_click();
    let hide_console = cli.tray || double_clicked;
    let root_dir = slap::embedded::resolve_root_dir();
    let mut cfg = Config::load_with_root(cli.config.as_deref(), &root_dir);

    if let Some(p) = cli.port { cfg.web.port = p; }
    if let Some(h) = cli.host { cfg.web.host = h; }
    if let Some(s) = cli.serial { cfg.serial.port = s; }
    if let Some(b) = cli.baud { cfg.serial.baudrate = b; }
    if let Some(pm) = cli.protocol { cfg.serial.protocol_mode = pm; }
    if cli.simulate { cfg.simulator.enabled = true; }
    if cli.no_caspar { cfg.caspar.enabled = false; }
    if cli.debug { cfg.debug = true; }

    let filter = if cfg.debug { "slap=debug,info" } else { "slap=info,warn" };
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(filter))
        .init();

    // Bind web listener BEFORE hiding console or touching serial/DB so single-instance
    // checks and port conflicts surface cleanly instead of failing silently.
    let mut bound_listener = None;
    let initial_addr = format!("{}:{}", cfg.web.host, cfg.web.port);
    match tokio::net::TcpListener::bind(&initial_addr).await {
        Ok(l) => bound_listener = Some(l),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            if is_slap_already_running(cfg.web.port) {
                tracing::info!(
                    "SLAP is already running on http://127.0.0.1:{}; opening Control Room window.",
                    cfg.web.port
                );
                if !cli.no_open {
                    slap::tray::open_app_window(&format!("http://127.0.0.1:{}", cfg.web.port));
                }
                return;
            }
            if cli.port.is_none() {
                for p in (cfg.web.port + 1)..=(cfg.web.port.saturating_add(10)) {
                    let probe_addr = format!("{}:{}", cfg.web.host, p);
                    if let Ok(l) = tokio::net::TcpListener::bind(&probe_addr).await {
                        tracing::warn!("Port {} in use by another app; switched SLAP to port {}", cfg.web.port, p);
                        cfg.web.port = p;
                        bound_listener = Some(l);
                        break;
                    }
                }
            }
            if bound_listener.is_none() {
                let msg = format!("Port {} is already in use by another application.", cfg.web.port);
                tracing::error!("{}", msg);
                if hide_console {
                    slap::tray::show_error_dialog("SLAP Startup Error", &msg);
                }
                std::process::exit(1);
            }
        }
        Err(e) => {
            let msg = format!("Failed to bind {}: {}", initial_addr, e);
            tracing::error!("{}", msg);
            if hide_console {
                slap::tray::show_error_dialog("SLAP Startup Error", &msg);
            }
            std::process::exit(1);
        }
    }
    let listener = bound_listener.unwrap();

    let db = Database::open(None).expect("Failed to initialize SQLite database");
    let app = AppState::new(cfg.clone(), db, root_dir.clone());

    if cfg.caspar.enabled {
        let ok = app.caspar.lock().unwrap().connect().is_ok();
        app.system.write().unwrap().caspar_connected = ok;
    }

    if let Some(replay_path) = cli.replay {
        let pm = ProtocolMode::from_str_opt(&cfg.serial.protocol_mode);
        let candidate_fixture = root_dir.join("tests").join("fixtures").join(&replay_path);
        let replay_res = if replay_path.is_file() {
            start_replay(app.clone(), &replay_path, cli.replay_speed, true, false, false, pm)
        } else if candidate_fixture.is_file() {
            start_replay(app.clone(), &candidate_fixture, cli.replay_speed, true, false, false, pm)
        } else if let Some(raw) = slap::embedded::get_embedded_fixture_bytes(&replay_path.to_string_lossy()) {
            let fname = replay_path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "capture.log".to_string());
            start_replay_from_bytes(app.clone(), fname, raw, cli.replay_speed, true, false, false, pm)
        } else {
            Err(format!("Capture file not found on disk or in embedded fixtures: {:?}", replay_path))
        };
        if let Err(e) = replay_res {
            tracing::error!("Failed to start capture replay: {}", e);
        } else {
            tracing::info!("Replaying capture file {:?} at {}x", replay_path, cli.replay_speed);
        }
    } else if cfg.simulator.enabled {
        tracing::info!("Starting simulator (MP-70 57-byte ProLine frames)");
        start_simulator(app.clone(), cfg.simulator.speed_multiplier);
    } else if !cfg.serial.port.is_empty() {
        match start_serial_reader(app.clone(), &cfg.serial.port, cfg.serial.baudrate) {
            Ok(()) => tracing::info!("Opened serial port {} @ {}", cfg.serial.port, cfg.serial.baudrate),
            Err(e) => tracing::warn!("Serial port {} not opened ({}). Ready in web/replay mode.", cfg.serial.port, e),
        }
    }

    let addr = format!("{}:{}", cfg.web.host, cfg.web.port);
    tracing::info!("SLAP v{} listening on http://{}", env!("CARGO_PKG_VERSION"), addr);

    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let (tray_handle, _keep_shutdown_tx) = if !cli.no_tray {
        match slap::tray::start_tray(app.clone(), cfg.web.port, hide_console, shutdown_tx) {
            Ok(h) => (Some(h), None),
            Err(e) => {
                tracing::warn!("System tray not started: {}", e);
                (None, None)
            }
        }
    } else {
        (None, Some(shutdown_tx))
    };

    let router = build_router(app);
    let auto_open = !cli.no_open && (cli.open || double_clicked || no_args);
    if auto_open {
        slap::tray::open_app_window(&format!("http://127.0.0.1:{}", cfg.web.port));
    }

    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
            let wait_tray = async {
                if shutdown_rx.await.is_err() {
                    std::future::pending::<()>().await;
                }
            };
            let wait_sigterm = async {
                #[cfg(unix)]
                {
                    if let Ok(mut sig) =
                        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    {
                        sig.recv().await;
                        return;
                    }
                }
                std::future::pending::<()>().await;
            };
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = wait_tray => {}
                _ = wait_sigterm => {}
            }
        })
        .await
        .expect("Server failed");

    if let Some(h) = tray_handle {
        h.close();
    }
}
