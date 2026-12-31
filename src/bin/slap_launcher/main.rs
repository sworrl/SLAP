#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

mod feed;
mod server;
mod startup;
mod tray;

use egui::{
    Align2, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke,
    TextureHandle, TextureOptions, Vec2,
};
use feed::{
    apply_component_update_with_persist, compare_versions, detect_installed_version,
    download_and_verify_component, fetch_feed, load_installed_state, maybe_run_self_update_helper,
    save_installed_state, sha256_file, verify_staged_binary, ComponentAsset,
    InstalledComponentRecord, LauncherFeed, LauncherInstalledState, DEFAULT_GITHUB_FEED_URL,
    GITHUB_RELEASES_URL, GITHUB_REPO_URL, SLAP_VERSION,
};
use serde_json::json;
use server::{lan_urls, open_app_window, stop_any_running_slap_exe, ServerManager, ServerStatus};
use startup::{append_launcher_log, is_windows_startup_enabled, set_windows_startup_enabled};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{
    mpsc::{self, Receiver, Sender},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use tray::{
    acquire_single_instance, start_tray, verify_tray_registration, SingleInstanceResult,
    TrayController, TrayEvent,
};

const ICON_SLAP_PNG: &[u8] = include_bytes!("../../../web/img/SLAP_tray.png");
const ICON_FAV_PNG: &[u8] = include_bytes!("../../../web/img/favicon.png");

const BG_OBSIDIAN: Color32 = Color32::from_rgb(13, 14, 17);
const BG_HEADER: Color32 = Color32::from_rgb(11, 12, 15);
const BG_CARD: Color32 = Color32::from_rgb(18, 19, 24);
const BG_SURFACE: Color32 = Color32::from_rgb(14, 15, 20);
const BG_BUTTON: Color32 = Color32::from_rgb(20, 22, 28);
const BORDER_HAIRLINE: Color32 = Color32::from_rgb(38, 41, 50);
const BORDER_STRONG: Color32 = Color32::from_rgb(56, 61, 74);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(243, 244, 246);
const TEXT_MUTED: Color32 = Color32::from_rgb(139, 144, 157);
const TEXT_DIM: Color32 = Color32::from_rgb(96, 102, 116);

#[derive(Clone, Copy)]
struct SuiteCardSpec {
    id: &'static str,
    prefix: &'static str,
    suffix: &'static str,
    accent: Color32,
    exe_name: Option<&'static str>,
    subtitle: &'static str,
    description: &'static str,
}

const SUITE_CARDS: [SuiteCardSpec; 4] = [
    SuiteCardSpec {
        id: "slap-server",
        prefix: "SLAP",
        suffix: "Server",
        accent: Color32::from_rgb(56, 189, 248),
        exe_name: Some("slap.exe"),
        subtitle: "Scoreboard engine, WebSocket hub & OBS overlays",
        description: "Reads MP-70 / Stramatel / Daktronics serial feeds and serves live Liquid Glass graphics.",
    },
    SuiteCardSpec {
        id: "slap-control",
        prefix: "SLAP",
        suffix: "Control",
        accent: Color32::from_rgb(249, 115, 22),
        exe_name: None,
        subtitle: "Broadcast Control Room & Phone Remote PWA",
        description: "Opens the desktop control room app window or pairs phones over Wi-Fi with QR + PIN ACL.",
    },
    SuiteCardSpec {
        id: "slap-launcher",
        prefix: "SLAP",
        suffix: "Launcher",
        accent: Color32::from_rgb(245, 158, 11),
        exe_name: Some("slap-launcher.exe"),
        subtitle: "System tray updater & suite companion",
        description: "Watches GitHub Releases, verifies SHA-256 checksums, and swaps binaries cleanly.",
    },
    SuiteCardSpec {
        id: "slap-sim",
        prefix: "SLAP",
        suffix: "Simulator",
        accent: Color32::from_rgb(116, 209, 76),
        exe_name: None,
        subtitle: "Practice mode (no scoreboard console needed)",
        description: "Runs MP-70 57-byte simulated hockey games for bench tests, OBS checks, and rink demos.",
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Apps,
    Updates,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortMode {
    NameAZ,
    UpdatesFirst,
    VersionDesc,
}

impl SortMode {
    fn label(self) -> &'static str {
        match self {
            SortMode::NameAZ => "Name (A-Z)",
            SortMode::UpdatesFirst => "Updates First",
            SortMode::VersionDesc => "Version",
        }
    }
}

struct SuiteTextures {
    icon: Option<TextureHandle>,
}

fn load_tex(ctx: &egui::Context, id: &str, bytes: &[u8]) -> Option<TextureHandle> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let ci = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
    Some(ctx.load_texture(id, ci, TextureOptions::LINEAR))
}

fn load_viewport_icon() -> Option<Arc<egui::IconData>> {
    let img = image::load_from_memory(ICON_FAV_PNG)
        .or_else(|_| image::load_from_memory(ICON_SLAP_PNG))
        .ok()?
        .to_rgba8();
    let (w, h) = img.dimensions();
    Some(Arc::new(egui::IconData {
        rgba: img.into_raw(),
        width: w,
        height: h,
    }))
}

enum WorkerCmd {
    CheckFeed(String),
    UpdateComponent(String, ComponentAsset),
    UpdateAll(String, Vec<ComponentAsset>),
    StartServer(bool),
    StopServer,
}

enum WorkerEvent {
    FeedLoaded(Result<LauncherFeed, String>),
    ComponentUpdated {
        id: String,
        ver: String,
        sha: String,
        msg: String,
        ok: bool,
        self_update_pending: bool,
    },
    ServerStatusChanged(ServerStatus),
    Log(String),
}

struct LauncherApp {
    state: LauncherInstalledState,
    feed: Option<LauncherFeed>,
    status_line: String,
    checked_label: String,
    logs: Vec<String>,
    cmd_tx: Sender<WorkerCmd>,
    ev_rx: Receiver<WorkerEvent>,
    worker_state: Arc<Mutex<LauncherInstalledState>>,
    repaint_ctx: Arc<Mutex<Option<egui::Context>>>,
    server_mgr: ServerManager,
    server_status: ServerStatus,
    lan_urls: Vec<String>,
    tray: Option<TrayController>,
    start_hidden_in_tray: bool,
    applied_initial_tray_hide: bool,
    window_visible: bool,
    notified_update_ver: String,
    textures: Option<SuiteTextures>,
    active_tab: ActiveTab,
    grid_mode: bool,
    sort_mode: SortMode,
    search: String,
    settings_open: bool,
    port_input: String,
    screenshot_out: Option<PathBuf>,
    screenshot_frames: usize,
    screenshot_requested: bool,
    screenshot_start: Instant,
}

fn resolve_exe_static(install_dir: &str, exe_name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(install_dir).join(exe_name);
    if p.exists() {
        return Some(p);
    }
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let sib = dir.join(exe_name);
            if sib.exists() {
                return Some(sib);
            }
        }
    }
    None
}

impl LauncherApp {
    fn new(
        state: LauncherInstalledState,
        start_hidden_in_tray: bool,
        screenshot_out: Option<PathBuf>,
    ) -> Self {
        let worker_state = Arc::new(Mutex::new(state.clone()));
        let ws_clone = worker_state.clone();
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let (ev_tx, ev_rx) = mpsc::channel::<WorkerEvent>();
        let repaint_ctx = Arc::new(Mutex::new(None::<egui::Context>));
        let repaint_worker = repaint_ctx.clone();
        let server_mgr = ServerManager::new();

        let initial_feed_url = state.feed_url.clone();
        let mgr_cmd = server_mgr.clone();
        let ev_tx_poll = ev_tx.clone();
        let repaint_poll = repaint_ctx.clone();
        let ws_poll = worker_state.clone();
        let mgr_poll = server_mgr.clone();
        let is_screenshot = screenshot_out.is_some();

        std::thread::spawn(move || loop {
            let port = ws_poll.lock().unwrap().server_port;
            let st = mgr_poll.poll_status(port);
            let _ = ev_tx_poll.send(WorkerEvent::ServerStatusChanged(st));
            if let Some(c) = repaint_poll.lock().unwrap().as_ref() {
                c.request_repaint();
            }
            std::thread::sleep(Duration::from_secs(3));
        });

        std::thread::spawn(move || {
            let emit = |ev: WorkerEvent| {
                let _ = ev_tx.send(ev);
                if let Some(c) = repaint_worker.lock().unwrap().as_ref() {
                    c.request_repaint();
                }
            };

            let (autostart, auto_check, install_dir, port) = {
                let g = ws_clone.lock().unwrap();
                (g.autostart_server, g.auto_check, g.install_dir.clone(), g.server_port)
            };
            if autostart && !is_screenshot {
                if let Some(srv_exe) = resolve_exe_static(&install_dir, "slap.exe") {
                    match mgr_cmd.start(&srv_exe, port, false) {
                        Ok(msg) => emit(WorkerEvent::Log(msg)),
                        Err(e) => emit(WorkerEvent::Log(format!("Autostart failed: {e}"))),
                    }
                    emit(WorkerEvent::ServerStatusChanged(mgr_cmd.poll_status(port)));
                }
            }

            if auto_check && !initial_feed_url.trim().is_empty() {
                emit(WorkerEvent::FeedLoaded(fetch_feed(&initial_feed_url)));
            }

            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    WorkerCmd::CheckFeed(url) => {
                        emit(WorkerEvent::Log(format!("Checking feed: {url}")));
                        emit(WorkerEvent::FeedLoaded(fetch_feed(&url)));
                    }
                    WorkerCmd::StartServer(simulate) => {
                        let (dir, port) = {
                            let g = ws_clone.lock().unwrap();
                            (g.install_dir.clone(), g.server_port)
                        };
                        match resolve_exe_static(&dir, "slap.exe") {
                            Some(srv_exe) => {
                                if mgr_cmd.owns_process() {
                                    let _ = mgr_cmd.stop();
                                }
                                match mgr_cmd.start(&srv_exe, port, simulate) {
                                    Ok(msg) => emit(WorkerEvent::Log(msg)),
                                    Err(e) => emit(WorkerEvent::Log(format!("Start failed: {e}"))),
                                }
                            }
                            None => emit(WorkerEvent::Log(format!("slap.exe not found in {dir}"))),
                        }
                        emit(WorkerEvent::ServerStatusChanged(mgr_cmd.poll_status(port)));
                    }
                    WorkerCmd::StopServer => {
                        let port = ws_clone.lock().unwrap().server_port;
                        match mgr_cmd.stop() {
                            Ok(msg) => emit(WorkerEvent::Log(msg)),
                            Err(e) => emit(WorkerEvent::Log(format!("Stop failed: {e}"))),
                        }
                        emit(WorkerEvent::ServerStatusChanged(mgr_cmd.poll_status(port)));
                    }
                    WorkerCmd::UpdateComponent(url, comp) => {
                        emit(WorkerEvent::Log(format!(
                            "Downloading & verifying {} v{}...",
                            comp.display_name, comp.version
                        )));
                        apply_one(&url, comp, &mgr_cmd, &ws_clone, &emit, true);
                    }
                    WorkerCmd::UpdateAll(url, mut comps) => {
                        // Update slap-server first, slap-launcher last (self-swap exits cleanly)
                        comps.sort_by_key(|c| if c.id == "slap-launcher" { 1 } else { 0 });
                        for comp in comps {
                            emit(WorkerEvent::Log(format!(
                                "Updating {} -> v{}...",
                                comp.display_name, comp.version
                            )));
                            let self_upd = apply_one(&url, comp, &mgr_cmd, &ws_clone, &emit, true);
                            if self_upd {
                                break;
                            }
                        }
                    }
                }
            }
        });

        let port_input = state.server_port.to_string();
        let lan = lan_urls(state.server_port);

        Self {
            state,
            feed: None,
            status_line: "Ready".into(),
            checked_label: "CHECKING GITHUB RELEASES".into(),
            logs: vec![format!("SLAP Launcher v{SLAP_VERSION} started.")],
            cmd_tx,
            ev_rx,
            worker_state,
            repaint_ctx,
            server_mgr,
            server_status: ServerStatus::Stopped,
            lan_urls: lan,
            tray: None,
            start_hidden_in_tray,
            applied_initial_tray_hide: false,
            window_visible: !start_hidden_in_tray,
            notified_update_ver: String::new(),
            textures: None,
            active_tab: ActiveTab::Apps,
            grid_mode: true,
            sort_mode: SortMode::NameAZ,
            search: String::new(),
            settings_open: false,
            port_input,
            screenshot_out,
            screenshot_frames: 0,
            screenshot_requested: false,
            screenshot_start: Instant::now(),
        }
    }

    fn resolve_exe(&self, exe_name: &str) -> Option<PathBuf> {
        resolve_exe_static(&self.state.install_dir, exe_name)
    }

    fn remote_for(&self, id: &str) -> Option<ComponentAsset> {
        self.feed
            .as_ref()
            .and_then(|f| f.components.iter().find(|c| c.id == id))
            .cloned()
    }

    fn outdated_components(&self) -> Vec<ComponentAsset> {
        let Some(f) = &self.feed else {
            return Vec::new();
        };
        f.components
            .iter()
            .filter(|c| {
                let cur = detect_installed_version(&self.state, &c.id, &c.exe_name, Some(c));
                cur == "Not Installed" || compare_versions(&c.version, &cur) == Ordering::Greater
            })
            .cloned()
            .collect()
    }

    fn verify_component_exe(&mut self, spec: &SuiteCardSpec, remote: Option<&ComponentAsset>) {
        let Some(default_exe) = spec.exe_name else {
            return;
        };
        let exe_name = remote.map(|r| r.exe_name.as_str()).unwrap_or(default_exe);
        let Some(p) = self.resolve_exe(exe_name) else {
            self.status_line = format!("{exe_name}: not installed");
            self.logs.insert(0, self.status_line.clone());
            return;
        };
        let exp_sha = remote.map(|r| r.sha256.as_str()).unwrap_or("");
        let exp_tp = remote.map(|r| r.thumbprint.as_str()).unwrap_or("");
        match verify_staged_binary(&p, exp_sha, exp_tp) {
            Ok(()) => {
                let sha = sha256_file(&p).unwrap_or_default();
                let short = &sha[..sha.len().min(12)];
                self.status_line = format!("Verified {exe_name} (SHA-256 {short}...)");
                self.logs.insert(0, self.status_line.clone());
            }
            Err(e) => {
                self.status_line = format!("Verify failed ({exe_name}): {e}");
                self.logs.insert(0, self.status_line.clone());
            }
        }
    }

    fn open_url(url: &str) {
        open_app_window(url);
    }

    fn open_install_folder(&self) {
        #[cfg(windows)]
        {
            let _ = Command::new("explorer").arg(&self.state.install_dir).spawn();
        }
        #[cfg(not(windows))]
        {
            let _ = Command::new("xdg-open").arg(&self.state.install_dir).spawn();
        }
    }

    fn shutdown_and_exit(&mut self) {
        let _ = self.server_mgr.stop();
        if let Some(t) = &self.tray {
            t.shutdown();
        }
        std::process::exit(0);
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        if let Some(tray) = &self.tray {
            for ev in tray.poll() {
                match ev {
                    TrayEvent::OpenWindow => {
                        self.window_visible = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                    TrayEvent::OpenControlRoom => {
                        let url = format!("http://127.0.0.1:{}", self.state.server_port);
                        self.status_line = format!("Opened {url}");
                    }
                    TrayEvent::OpenPhoneRemote => {
                        let url = format!("http://127.0.0.1:{}/remote", self.state.server_port);
                        self.status_line = format!("Opened {url}");
                    }
                    TrayEvent::ToggleServer => {
                        if self.server_status == ServerStatus::Running
                            || self.server_status == ServerStatus::Starting
                        {
                            let _ = self.cmd_tx.send(WorkerCmd::StopServer);
                        } else {
                            let _ = self.cmd_tx.send(WorkerCmd::StartServer(false));
                        }
                    }
                    TrayEvent::CheckUpdates => {
                        self.status_line = "Checking GitHub Releases...".into();
                        let _ = self
                            .cmd_tx
                            .send(WorkerCmd::CheckFeed(self.state.feed_url.clone()));
                    }
                    TrayEvent::UpdateAll => {
                        let out = self.outdated_components();
                        if !out.is_empty() {
                            let _ = self
                                .cmd_tx
                                .send(WorkerCmd::UpdateAll(self.state.feed_url.clone(), out));
                        }
                    }
                    TrayEvent::ToggleWindowsStartup => {
                        let next = !is_windows_startup_enabled();
                        if let Ok(msg) = set_windows_startup_enabled(next, None) {
                            self.state.start_with_windows = next;
                            *self.worker_state.lock().unwrap() = self.state.clone();
                            let _ = save_installed_state(&self.state);
                            self.status_line = msg.clone();
                            self.logs.insert(0, msg);
                        }
                    }
                    TrayEvent::ExitApp => {
                        self.shutdown_and_exit();
                    }
                }
            }
        }

        while let Ok(ev) = self.ev_rx.try_recv() {
            match ev {
                WorkerEvent::FeedLoaded(Ok(feed)) => {
                    let ver = feed.version.clone();
                    let ch = feed.channel.clone();
                    self.checked_label = format!(
                        "CHECKED JUST NOW  ·  GITHUB RELEASES  ·  Feed v{ver} ({ch})"
                    );
                    self.feed = Some(feed);
                    let outdated = self.outdated_components();
                    if outdated.is_empty() {
                        self.status_line = format!("Up to date (v{SLAP_VERSION})");
                    } else {
                        self.status_line = format!("{} update(s) available -> v{ver}", outdated.len());
                        if self.notified_update_ver != ver {
                            self.notified_update_ver = ver.clone();
                            if let Some(t) = &self.tray {
                                t.notify_balloon(
                                    &format!("SLAP v{ver} Available"),
                                    &format!(
                                        "{} update(s) ready. Right-click tray icon -> Update All Now.",
                                        outdated.len()
                                    ),
                                );
                            }
                        }
                    }
                    self.logs.insert(0, format!("Feed loaded: v{ver} ({ch})"));
                }
                WorkerEvent::FeedLoaded(Err(e)) => {
                    self.checked_label = "OFFLINE / FEED UNAVAILABLE".into();
                    self.status_line = format!("Feed error: {e}");
                    self.logs.insert(0, format!("Feed check failed: {e}"));
                }
                WorkerEvent::ComponentUpdated {
                    id,
                    ver,
                    sha,
                    msg,
                    ok,
                    self_update_pending,
                } => {
                    self.status_line = msg.clone();
                    self.logs.insert(0, msg);
                    if ok {
                        self.state.components.insert(
                            id,
                            InstalledComponentRecord {
                                version: ver,
                                sha256: sha,
                                updated_at: chrono::Utc::now().to_rfc3339(),
                            },
                        );
                    }
                    if self_update_pending {
                        let _ = self.server_mgr.stop();
                        if let Some(t) = &self.tray {
                            t.shutdown();
                        }
                        std::process::exit(0);
                    }
                }
                WorkerEvent::ServerStatusChanged(st) => {
                    self.server_status = st;
                    if let Some(t) = &self.tray {
                        t.set_server_running(st == ServerStatus::Running);
                    }
                }
                WorkerEvent::Log(line) => {
                    append_launcher_log(&line);
                    self.logs.insert(0, line);
                }
            }
        }
    }
}

fn apply_one(
    url: &str,
    comp: ComponentAsset,
    mgr_cmd: &ServerManager,
    ws_clone: &Arc<Mutex<LauncherInstalledState>>,
    emit: &dyn Fn(WorkerEvent),
    relaunch_self: bool,
) -> bool {
    match download_and_verify_component(url, &comp) {
        Ok(staged) => {
            let was_running = comp.id == "slap-server" && mgr_cmd.owns_process();
            if was_running {
                emit(WorkerEvent::Log("Stopping SLAP Server before swap...".into()));
                let _ = mgr_cmd.stop();
            } else if comp.id == "slap-server" {
                stop_any_running_slap_exe();
            }
            let res = {
                let mut guard = ws_clone.lock().unwrap();
                apply_component_update_with_persist(&mut guard, &comp, &staged, true, relaunch_self)
            };
            match res {
                Ok(out) => {
                    emit(WorkerEvent::ComponentUpdated {
                        id: comp.id.clone(),
                        ver: comp.version.clone(),
                        sha: comp.sha256.clone(),
                        msg: out.message,
                        ok: true,
                        self_update_pending: out.self_update_pending,
                    });
                    if was_running {
                        let (dir, port) = {
                            let g = ws_clone.lock().unwrap();
                            (g.install_dir.clone(), g.server_port)
                        };
                        if let Some(srv_exe) = resolve_exe_static(&dir, "slap.exe") {
                            let _ = mgr_cmd.start(&srv_exe, port, false);
                        }
                    }
                    out.self_update_pending
                }
                Err(e) => {
                    emit(WorkerEvent::ComponentUpdated {
                        id: comp.id,
                        ver: comp.version,
                        sha: comp.sha256,
                        msg: e,
                        ok: false,
                        self_update_pending: false,
                    });
                    false
                }
            }
        }
        Err(e) => {
            emit(WorkerEvent::ComponentUpdated {
                id: comp.id,
                ver: comp.version,
                sha: comp.sha256,
                msg: e,
                ok: false,
                self_update_pending: false,
            });
            false
        }
    }
}

impl eframe::App for LauncherApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.textures.is_none() {
            *self.repaint_ctx.lock().unwrap() = Some(ctx.clone());
            self.textures = Some(SuiteTextures {
                icon: load_tex(ctx, "slap_icon", ICON_SLAP_PNG),
            });
            if self.screenshot_out.is_none() {
                self.tray = Some(start_tray(
                    ctx.clone(),
                    PathBuf::from(&self.state.install_dir),
                    self.state.server_port,
                ));
            }
            let mut style = (*ctx.style()).clone();
            style.visuals = egui::Visuals::dark();
            style.visuals.window_fill = BG_CARD;
            style.visuals.panel_fill = BG_OBSIDIAN;
            style.visuals.widgets.noninteractive.bg_fill = BG_CARD;
            style.visuals.widgets.inactive.bg_fill = BG_BUTTON;
            style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(30, 34, 44);
            style.visuals.selection.bg_fill = Color32::from_rgb(14, 116, 144);
            ctx.set_style(style);
        }

        if self.start_hidden_in_tray && !self.applied_initial_tray_hide {
            self.applied_initial_tray_hide = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        self.poll_events(ctx);

        if let Some(out_path) = self.screenshot_out.clone() {
            let mut captured = None;
            ctx.input(|i| {
                for ev in &i.events {
                    if let egui::Event::Screenshot { image, .. } = ev {
                        captured = Some(image.clone());
                    }
                }
            });
            if let Some(img) = captured {
                if let Some(p) = out_path.parent() {
                    let _ = std::fs::create_dir_all(p);
                }
                let [w, h] = img.size;
                let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                let _ = image::save_buffer(
                    out_path,
                    &bytes,
                    w as u32,
                    h as u32,
                    image::ColorType::Rgba8,
                );
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            self.screenshot_frames += 1;
            if !self.screenshot_requested
                && (self.feed.is_some() || self.screenshot_start.elapsed() > Duration::from_secs(3))
                && self.screenshot_frames >= 10
            {
                self.screenshot_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
            ctx.request_repaint();
        }

        let outdated = self.outdated_components();
        let outdated_count = outdated.len();

        egui::TopBottomPanel::top("suite_header")
            .exact_height(46.0)
            .frame(
                egui::Frame::NONE
                    .fill(BG_HEADER)
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                    .inner_margin(egui::Margin::symmetric(16, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new("SLAP")
                            .strong()
                            .size(16.0)
                            .color(TEXT_PRIMARY),
                    );
                    ui.add_space(6.0);
                    let (sep_r, _) = ui.allocate_exact_size(Vec2::new(1.0, 18.0), Sense::hover());
                    ui.painter()
                        .rect_filled(sep_r, CornerRadius::ZERO, BORDER_STRONG);
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("H O C K E Y   B R O A D C A S T   S U I T E")
                            .monospace()
                            .size(10.5)
                            .color(TEXT_MUTED),
                    );

                    let drag_w = (ui.available_width() - 210.0).max(20.0);
                    let (_dr, drag_resp) =
                        ui.allocate_exact_size(Vec2::new(drag_w, 44.0), Sense::click_and_drag());
                    if drag_resp.drag_started() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if header_win_btn(ui, WinBtn::Close).clicked() {
                            self.window_visible = false;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                        }
                        let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                        if header_win_btn(ui, WinBtn::Maximize).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_max));
                        }
                        if header_win_btn(ui, WinBtn::Minimize).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }

                        ui.add_space(4.0);
                        let (div_r, _) =
                            ui.allocate_exact_size(Vec2::new(1.0, 18.0), Sense::hover());
                        ui.painter()
                            .rect_filled(div_r, CornerRadius::ZERO, BORDER_HAIRLINE);
                        ui.add_space(4.0);

                        if header_gear_btn(ui, self.settings_open).clicked() {
                            self.settings_open = !self.settings_open;
                        }
                        if header_bell_btn(
                            ui,
                            outdated_count,
                            self.active_tab == ActiveTab::Updates,
                        )
                        .clicked()
                        {
                            self.active_tab = if self.active_tab == ActiveTab::Updates {
                                ActiveTab::Apps
                            } else {
                                ActiveTab::Updates
                            };
                        }
                    });
                });
            });

        egui::TopBottomPanel::bottom("suite_footer")
            .exact_height(30.0)
            .frame(
                egui::Frame::NONE
                    .fill(BG_HEADER)
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                    .inner_margin(egui::Margin::symmetric(16, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new(&self.checked_label)
                            .monospace()
                            .size(10.0)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(&self.status_line)
                            .small()
                            .color(Color32::from_rgb(134, 239, 172)),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("RELEASES")
                                        .monospace()
                                        .size(10.0)
                                        .color(TEXT_MUTED),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            Self::open_url(GITHUB_RELEASES_URL);
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("GITHUB")
                                        .monospace()
                                        .size(10.0)
                                        .color(TEXT_MUTED),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            Self::open_url(GITHUB_REPO_URL);
                        }
                        ui.add_space(8.0);
                        let (tray_lbl, tray_col) = match self.tray.as_ref().map(|t| t.info()) {
                            Some(info) if info.nim_add_ok => {
                                ("TRAY: ACTIVE", Color32::from_rgb(116, 209, 76))
                            }
                            Some(info) if !info.shell_tray_found => {
                                ("TRAY: READY", Color32::from_rgb(250, 204, 21))
                            }
                            Some(_) => ("TRAY: ERR", Color32::from_rgb(248, 113, 113)),
                            None => ("TRAY: STANDBY", TEXT_DIM),
                        };
                        ui.label(
                            RichText::new(tray_lbl)
                                .monospace()
                                .size(10.0)
                                .color(tray_col),
                        );
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(BG_OBSIDIAN)
                    .inner_margin(egui::Margin::symmetric(18, 14)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if seg_tab_btn(ui, "APPS", self.active_tab == ActiveTab::Apps).clicked() {
                        self.active_tab = ActiveTab::Apps;
                    }
                    let upd_lbl = if outdated_count > 0 {
                        format!("UPDATES ({outdated_count})")
                    } else {
                        "UPDATES".to_string()
                    };
                    if seg_tab_btn(ui, &upd_lbl, self.active_tab == ActiveTab::Updates).clicked() {
                        self.active_tab = ActiveTab::Updates;
                    }
                    ui.add_space(6.0);
                    if refresh_icon_btn(ui, 28.0).clicked() {
                        self.status_line = "Checking GitHub Releases...".into();
                        let _ = self
                            .cmd_tx
                            .send(WorkerCmd::CheckFeed(self.state.feed_url.clone()));
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if square_view_toggle(ui, !self.grid_mode, false).clicked() {
                            self.grid_mode = false;
                        }
                        if square_view_toggle(ui, self.grid_mode, true).clicked() {
                            self.grid_mode = true;
                        }
                        ui.add_space(6.0);
                        egui::Frame::NONE
                            .fill(BG_SURFACE)
                            .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                            .inner_margin(egui::Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.search)
                                        .hint_text("Search apps")
                                        .frame(false)
                                        .desired_width(190.0),
                                );
                            });
                    });
                });

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("SORT")
                            .monospace()
                            .size(10.5)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(4.0);
                    egui::ComboBox::from_id_salt("suite_sort_cb")
                        .width(150.0)
                        .selected_text(self.sort_mode.label())
                        .show_ui(ui, |ui| {
                            for m in [
                                SortMode::NameAZ,
                                SortMode::UpdatesFirst,
                                SortMode::VersionDesc,
                            ] {
                                ui.selectable_value(&mut self.sort_mode, m, m.label());
                            }
                        });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !outdated.is_empty()
                            && ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!("UPDATE ALL ({})", outdated.len()))
                                            .monospace()
                                            .size(11.0)
                                            .strong()
                                            .color(Color32::BLACK),
                                    )
                                    .fill(Color32::from_rgb(249, 115, 22))
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::ZERO),
                                )
                                .clicked()
                        {
                            let _ = self.cmd_tx.send(WorkerCmd::UpdateAll(
                                self.state.feed_url.clone(),
                                outdated.clone(),
                            ));
                        }
                    });
                });

                ui.add_space(12.0);
                match self.active_tab {
                    ActiveTab::Apps => self.render_apps_grid(ui),
                    ActiveTab::Updates => self.render_updates_tab(ui, &outdated),
                }
            });

        if self.settings_open {
            let mut open = self.settings_open;
            let mut want_exit = false;
            egui::Window::new("SLAP Launcher & Tray Settings")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(540.0)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new("GitHub Release Feed URL:")
                            .small()
                            .color(TEXT_MUTED),
                    );
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.state.feed_url)
                                .desired_width(390.0),
                        );
                        if ui.button("Reset GitHub").clicked() {
                            self.state.feed_url = DEFAULT_GITHUB_FEED_URL.to_string();
                            *self.worker_state.lock().unwrap() = self.state.clone();
                            let _ = save_installed_state(&self.state);
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Install Directory:")
                            .small()
                            .color(TEXT_MUTED),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.state.install_dir)
                            .desired_width(500.0),
                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Server Port:").small().color(TEXT_MUTED));
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.port_input)
                                    .desired_width(80.0),
                            )
                            .changed()
                        {
                            if let Ok(p) = self.port_input.trim().parse::<u16>() {
                                if p > 0 {
                                    self.state.server_port = p;
                                    self.lan_urls = lan_urls(p);
                                }
                            }
                        }
                    });
                    ui.add_space(8.0);
                    ui.separator();
                    let mut win_start = self.state.start_with_windows;
                    if ui
                        .checkbox(
                            &mut win_start,
                            "Start SLAP Launcher with Windows (system tray opt-in)",
                        )
                        .changed()
                    {
                        match set_windows_startup_enabled(win_start, None) {
                            Ok(msg) => {
                                self.state.start_with_windows = win_start;
                                *self.worker_state.lock().unwrap() = self.state.clone();
                                let _ = save_installed_state(&self.state);
                                self.status_line = msg.clone();
                                self.logs.insert(0, msg);
                            }
                            Err(e) => {
                                self.status_line = format!("Windows startup error: {e}");
                                self.logs.insert(0, self.status_line.clone());
                            }
                        }
                    }
                    if ui
                        .checkbox(
                            &mut self.state.autostart_server,
                            "Start SLAP Server automatically when launcher opens",
                        )
                        .changed()
                    {
                        *self.worker_state.lock().unwrap() = self.state.clone();
                        let _ = save_installed_state(&self.state);
                    }
                    if ui
                        .checkbox(
                            &mut self.state.auto_check,
                            "Check GitHub Releases automatically on launch",
                        )
                        .changed()
                    {
                        *self.worker_state.lock().unwrap() = self.state.clone();
                        let _ = save_installed_state(&self.state);
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Save & Check Feed").clicked() {
                            *self.worker_state.lock().unwrap() = self.state.clone();
                            let _ = save_installed_state(&self.state);
                            let _ = self
                                .cmd_tx
                                .send(WorkerCmd::CheckFeed(self.state.feed_url.clone()));
                        }
                        if ui.button("Open Install Folder").clicked() {
                            self.open_install_folder();
                        }
                        if ui.button("Quit Launcher Completely").clicked() {
                            want_exit = true;
                        }
                    });
                });
            if want_exit {
                self.shutdown_and_exit();
            }
            if !open {
                self.settings_open = false;
            }
        }
    }
}

impl LauncherApp {
    fn render_apps_grid(&mut self, ui: &mut egui::Ui) {
        let q = self.search.trim().to_ascii_lowercase();
        let mut cards: Vec<(SuiteCardSpec, Option<ComponentAsset>, String, bool)> = SUITE_CARDS
            .iter()
            .filter_map(|&spec| {
                let title_lower = format!("{}{}", spec.prefix, spec.suffix).to_ascii_lowercase();
                if !q.is_empty()
                    && !title_lower.contains(&q)
                    && !spec.subtitle.to_ascii_lowercase().contains(&q)
                    && !spec.description.to_ascii_lowercase().contains(&q)
                {
                    return None;
                }
                let remote = self.remote_for(spec.id);
                let cur_ver = if let Some(default_exe) = spec.exe_name {
                    let exe_name = remote
                        .as_ref()
                        .map(|r| r.exe_name.as_str())
                        .unwrap_or(default_exe);
                    detect_installed_version(&self.state, spec.id, exe_name, remote.as_ref())
                } else {
                    SLAP_VERSION.to_string()
                };
                let needs_upd = if spec.exe_name.is_some() {
                    remote
                        .as_ref()
                        .map(|r| {
                            cur_ver == "Not Installed"
                                || compare_versions(&r.version, &cur_ver) == Ordering::Greater
                        })
                        .unwrap_or(false)
                } else {
                    false
                };
                Some((spec, remote, cur_ver, needs_upd))
            })
            .collect();

        match self.sort_mode {
            SortMode::NameAZ => {
                cards.sort_by(|a, b| a.0.prefix.cmp(b.0.prefix).then(a.0.suffix.cmp(b.0.suffix)));
            }
            SortMode::UpdatesFirst => {
                cards.sort_by(|a, b| b.3.cmp(&a.3).then(a.0.suffix.cmp(b.0.suffix)));
            }
            SortMode::VersionDesc => {
                cards.sort_by(|a, b| compare_versions(&b.2, &a.2));
            }
        }

        let updated_date = self
            .feed
            .as_ref()
            .map(|f| f.published_at.chars().take(10).collect::<String>())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Latest build".into());

        egui::ScrollArea::vertical().show(ui, |ui| {
            let cols = if self.grid_mode { 2 } else { 1 };
            let gap = 14.0;
            let card_w =
                ((ui.available_width() - gap * (cols - 1) as f32) / cols as f32).max(320.0);

            for chunk in cards.chunks(cols) {
                ui.horizontal(|ui| {
                    for (idx, (spec, remote, cur_ver, needs_upd)) in chunk.iter().enumerate() {
                        if idx > 0 {
                            ui.add_space(gap);
                        }
                        self.render_single_card(
                            ui,
                            card_w,
                            *spec,
                            remote.as_ref(),
                            cur_ver,
                            *needs_upd,
                            &updated_date,
                        );
                    }
                });
                ui.add_space(gap);
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn render_single_card(
        &mut self,
        ui: &mut egui::Ui,
        card_w: f32,
        spec: SuiteCardSpec,
        remote: Option<&ComponentAsset>,
        cur_ver: &str,
        needs_upd: bool,
        updated_date: &str,
    ) {
        let ver_badge = if spec.id == "slap-control" {
            format!("PORT {}", self.state.server_port)
        } else if spec.id == "slap-sim" {
            "MP-70 57B SIM".into()
        } else if let Some(r) = remote {
            if cur_ver == "Not Installed" {
                format!("AVAILABLE  V{}", r.version)
            } else if needs_upd {
                format!("V{cur_ver}  ->  V{}", r.version)
            } else {
                format!("V{cur_ver}")
            }
        } else if cur_ver == "Not Installed" {
            "NOT INSTALLED".into()
        } else {
            format!("V{cur_ver}")
        };
        let badge_col = if needs_upd {
            Color32::from_rgb(245, 158, 11)
        } else if cur_ver == "Not Installed" {
            TEXT_DIM
        } else {
            spec.accent
        };

        egui::Frame::NONE
            .fill(BG_CARD)
            .stroke(Stroke::new(
                1.0_f32,
                if needs_upd { spec.accent } else { BORDER_HAIRLINE },
            ))
            .corner_radius(CornerRadius::ZERO)
            .inner_margin(egui::Margin::ZERO)
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(card_w);

                    egui::Frame::NONE
                        .fill(BG_CARD)
                        .stroke(Stroke::NONE)
                        .inner_margin(egui::Margin::symmetric(14, 9))
                        .show(ui, |ui| {
                            ui.set_width(card_w - 28.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&ver_badge)
                                        .monospace()
                                        .size(10.5)
                                        .color(badge_col),
                                );
                                if spec.id == "slap-server" {
                                    ui.add_space(10.0);
                                    let st_col = match self.server_status {
                                        ServerStatus::Running => Color32::from_rgb(116, 209, 76),
                                        ServerStatus::Starting => Color32::from_rgb(250, 204, 21),
                                        ServerStatus::Unreachable => Color32::from_rgb(248, 113, 113),
                                        ServerStatus::Stopped => TEXT_DIM,
                                    };
                                    ui.label(
                                        RichText::new(self.server_status.label())
                                            .monospace()
                                            .size(10.5)
                                            .strong()
                                            .color(st_col),
                                    );
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if github_ext_link(ui).clicked() {
                                            Self::open_url(GITHUB_RELEASES_URL);
                                        }
                                    },
                                );
                            });
                        });

                    let (hr_r, _) = ui.allocate_exact_size(Vec2::new(card_w, 1.0), Sense::hover());
                    ui.painter()
                        .rect_filled(hr_r, CornerRadius::ZERO, Color32::from_rgb(30, 33, 42));

                    egui::Frame::NONE
                        .inner_margin(egui::Margin::symmetric(14, 14))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(card_w - 28.0);

                                ui.horizontal(|ui| {
                                    if let Some(tex) =
                                        self.textures.as_ref().and_then(|t| t.icon.as_ref())
                                    {
                                        ui.image((tex.id(), Vec2::new(48.0, 48.0)));
                                    } else {
                                        ui.allocate_exact_size(
                                            Vec2::new(48.0, 48.0),
                                            Sense::hover(),
                                        );
                                    }
                                    ui.add_space(10.0);
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 0.0;
                                            ui.label(
                                                RichText::new(spec.prefix)
                                                    .strong()
                                                    .size(20.0)
                                                    .color(TEXT_PRIMARY),
                                            );
                                            ui.label(
                                                RichText::new(spec.suffix)
                                                    .strong()
                                                    .size(20.0)
                                                    .color(spec.accent),
                                            );
                                            ui.add_space(8.0);
                                            egui::Frame::NONE
                                                .fill(BG_BUTTON)
                                                .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                                                .inner_margin(egui::Margin::symmetric(6, 2))
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        RichText::new("BY SWORRL")
                                                            .monospace()
                                                            .size(8.5)
                                                            .color(TEXT_MUTED),
                                                    );
                                                });
                                        });
                                        ui.add_space(2.0);
                                        ui.label(
                                            RichText::new(spec.subtitle)
                                                .size(12.0)
                                                .color(TEXT_MUTED),
                                        );
                                    });
                                });

                                ui.add_space(12.0);
                                ui.label(
                                    RichText::new(spec.description)
                                        .size(12.0)
                                        .color(Color32::from_rgb(209, 213, 219)),
                                );

                                if spec.id == "slap-server" {
                                    ui.add_space(6.0);
                                    ui.monospace(
                                        RichText::new(self.lan_urls.join("  |  "))
                                            .size(10.5)
                                            .color(Color32::from_rgb(56, 189, 248)),
                                    );
                                } else {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(format!("Last updated: {updated_date}"))
                                            .size(11.0)
                                            .color(TEXT_DIM),
                                    );
                                }

                                ui.add_space(14.0);
                                ui.horizontal(|ui| {
                                    let has_shield = spec.exe_name.is_some();
                                    let extra_w = if has_shield { 76.0 } else { 0.0 };
                                    let btn_w = (card_w - 28.0 - extra_w).max(120.0);
                                    if needs_upd {
                                        if let Some(comp) = remote {
                                            let label = if cur_ver == "Not Installed" {
                                                format!("INSTALL  V{}", comp.version)
                                            } else {
                                                format!("UPDATE  ->  V{}", comp.version)
                                            };
                                            if ui
                                                .add_sized(
                                                    Vec2::new(btn_w, 34.0),
                                                    egui::Button::new(
                                                        RichText::new(label)
                                                            .monospace()
                                                            .size(11.5)
                                                            .strong()
                                                            .color(Color32::BLACK),
                                                    )
                                                    .fill(spec.accent)
                                                    .stroke(Stroke::NONE)
                                                    .corner_radius(CornerRadius::ZERO),
                                                )
                                                .clicked()
                                            {
                                                let _ =
                                                    self.cmd_tx.send(WorkerCmd::UpdateComponent(
                                                        self.state.feed_url.clone(),
                                                        comp.clone(),
                                                    ));
                                            }
                                        }
                                    } else {
                                        let primary_lbl = match spec.id {
                                            "slap-server" => {
                                                if self.server_status == ServerStatus::Running
                                                    || self.server_status == ServerStatus::Starting
                                                {
                                                    "STOP SERVER"
                                                } else {
                                                    "START SERVER"
                                                }
                                            }
                                            "slap-control" => "OPEN CONTROL ROOM",
                                            "slap-sim" => "LAUNCH SIMULATOR",
                                            _ => "SETTINGS",
                                        };
                                        if ui
                                            .add_sized(
                                                Vec2::new(btn_w, 34.0),
                                                egui::Button::new(
                                                    RichText::new(primary_lbl)
                                                        .monospace()
                                                        .size(11.5)
                                                        .strong()
                                                        .color(TEXT_PRIMARY),
                                                )
                                                .fill(BG_BUTTON)
                                                .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                                                .corner_radius(CornerRadius::ZERO),
                                            )
                                            .clicked()
                                        {
                                            match spec.id {
                                                "slap-server" => {
                                                    if self.server_status == ServerStatus::Running
                                                        || self.server_status
                                                            == ServerStatus::Starting
                                                    {
                                                        let _ =
                                                            self.cmd_tx.send(WorkerCmd::StopServer);
                                                    } else {
                                                        let _ = self
                                                            .cmd_tx
                                                            .send(WorkerCmd::StartServer(false));
                                                    }
                                                }
                                                "slap-control" => {
                                                    let url = format!(
                                                        "http://127.0.0.1:{}",
                                                        self.state.server_port
                                                    );
                                                    Self::open_url(&url);
                                                    self.status_line = format!("Opened {url}");
                                                }
                                                "slap-sim" => {
                                                    let _ = self
                                                        .cmd_tx
                                                        .send(WorkerCmd::StartServer(true));
                                                    let url = format!(
                                                        "http://127.0.0.1:{}",
                                                        self.state.server_port
                                                    );
                                                    Self::open_url(&url);
                                                }
                                                _ => {
                                                    self.settings_open = true;
                                                }
                                            }
                                        }
                                    }

                                    if has_shield {
                                        if shield_btn(ui, 34.0).clicked() {
                                            self.verify_component_exe(&spec, remote);
                                        }
                                        let menu_id =
                                            ui.make_persistent_id(format!("card_menu_{}", spec.id));
                                        let dots_resp = ui.add_sized(
                                            Vec2::new(34.0, 34.0),
                                            egui::Button::new(
                                                RichText::new("...").strong().color(TEXT_MUTED),
                                            )
                                            .fill(BG_BUTTON)
                                            .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                                            .corner_radius(CornerRadius::ZERO),
                                        );
                                        if dots_resp.clicked() {
                                            ui.memory_mut(|m| m.toggle_popup(menu_id));
                                        }
                                        egui::popup_below_widget(
                                            ui,
                                            menu_id,
                                            &dots_resp,
                                            egui::PopupCloseBehavior::CloseOnClick,
                                            |ui| {
                                                ui.set_min_width(175.0);
                                                if ui.button("Verify SHA-256").clicked() {
                                                    self.verify_component_exe(&spec, remote);
                                                }
                                                if let Some(comp) = remote {
                                                    if ui.button("Download / Reinstall").clicked() {
                                                        let _ = self.cmd_tx.send(
                                                            WorkerCmd::UpdateComponent(
                                                                self.state.feed_url.clone(),
                                                                comp.clone(),
                                                            ),
                                                        );
                                                    }
                                                }
                                                if ui.button("Open Install Folder").clicked() {
                                                    self.open_install_folder();
                                                }
                                            },
                                        );
                                    }
                                });
                            });
                        });
                });
            });
    }

    fn render_updates_tab(&mut self, ui: &mut egui::Ui, outdated: &[ComponentAsset]) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Frame::NONE
                .fill(BG_CARD)
                .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                .inner_margin(egui::Margin::same(14))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("RELEASE FEED & COMPONENT MANIFEST")
                                .monospace()
                                .size(11.5)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Settings...").clicked() {
                                self.settings_open = true;
                            }
                        });
                    });
                    ui.add_space(6.0);
                    ui.monospace(
                        RichText::new(format!("Feed: {}", self.state.feed_url))
                            .small()
                            .color(TEXT_MUTED),
                    );
                    ui.monospace(
                        RichText::new(format!("Root: {}", self.state.install_dir))
                            .small()
                            .color(TEXT_MUTED),
                    );
                    if let Some(f) = &self.feed {
                        if !f.notes.is_empty() {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!("Release Notes (v{}): {}", f.version, f.notes))
                                    .small()
                                    .color(TEXT_PRIMARY),
                            );
                        }
                    }
                    if !outdated.is_empty() {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!("{} update(s) ready to install.", outdated.len()))
                                .small()
                                .color(Color32::from_rgb(249, 115, 22)),
                        );
                    }
                });

            ui.add_space(12.0);
            for spec in &SUITE_CARDS {
                let Some(default_exe) = spec.exe_name else {
                    continue;
                };
                let remote = self.remote_for(spec.id);
                let exe_name = remote
                    .as_ref()
                    .map(|r| r.exe_name.as_str())
                    .unwrap_or(default_exe);
                let cur_ver =
                    detect_installed_version(&self.state, spec.id, exe_name, remote.as_ref());
                egui::Frame::NONE
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.strong(format!("{}{}", spec.prefix, spec.suffix));
                            ui.monospace(
                                RichText::new(format!("Installed: v{cur_ver}"))
                                    .small()
                                    .color(TEXT_MUTED),
                            );
                            if let Some(r) = &remote {
                                let short = &r.sha256[..r.sha256.len().min(16)];
                                ui.monospace(
                                    RichText::new(format!(
                                        "Remote: v{} | SHA-256: {short}...",
                                        r.version
                                    ))
                                    .small()
                                    .color(spec.accent),
                                );
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if let Some(r) = remote.clone() {
                                        if ui.button("Install / Reverify").clicked() {
                                            let _ = self.cmd_tx.send(WorkerCmd::UpdateComponent(
                                                self.state.feed_url.clone(),
                                                r,
                                            ));
                                        }
                                    }
                                },
                            );
                        });
                    });
                ui.add_space(6.0);
            }

            ui.add_space(8.0);
            egui::Frame::NONE
                .fill(BG_SURFACE)
                .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(
                        RichText::new("UPDATER ACTIVITY LOG")
                            .monospace()
                            .size(10.5)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(4.0);
                    for l in self.logs.iter().take(30) {
                        ui.monospace(RichText::new(l).small());
                    }
                });
        });
    }
}

enum WinBtn {
    Minimize,
    Maximize,
    Close,
}

fn header_win_btn(ui: &mut egui::Ui, kind: WinBtn) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(32.0, 28.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        let fill = match kind {
            WinBtn::Close => Color32::from_rgb(185, 28, 28),
            _ => Color32::from_rgb(32, 35, 44),
        };
        ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
    }
    let c = rect.center();
    let st = Stroke::new(1.2_f32, TEXT_MUTED);
    match kind {
        WinBtn::Minimize => {
            ui.painter().line_segment([Pos2::new(c.x - 5.0, c.y + 3.0), Pos2::new(c.x + 5.0, c.y + 3.0)], st);
        }
        WinBtn::Maximize => {
            ui.painter().rect_stroke(Rect::from_center_size(c, Vec2::new(9.0, 9.0)), CornerRadius::ZERO, st, egui::StrokeKind::Inside);
        }
        WinBtn::Close => {
            ui.painter().line_segment([Pos2::new(c.x - 4.5, c.y - 4.5), Pos2::new(c.x + 4.5, c.y + 4.5)], st);
            ui.painter().line_segment([Pos2::new(c.x + 4.5, c.y - 4.5), Pos2::new(c.x - 4.5, c.y + 4.5)], st);
        }
    }
    resp
}

fn header_gear_btn(ui: &mut egui::Ui, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(30.0, 28.0), Sense::click());
    if resp.hovered() || active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(30, 33, 42));
    }
    let c = rect.center();
    let col = if active { TEXT_PRIMARY } else { TEXT_MUTED };
    ui.painter().circle_stroke(c, 5.0, Stroke::new(1.3_f32, col));
    for k in 0..6 {
        let a = (k as f32) * std::f32::consts::FRAC_PI_3;
        ui.painter().line_segment(
            [Pos2::new(c.x + a.cos() * 5.2, c.y + a.sin() * 5.2), Pos2::new(c.x + a.cos() * 7.6, c.y + a.sin() * 7.6)],
            Stroke::new(1.5_f32, col),
        );
    }
    resp.on_hover_text("Suite & Windows Startup Settings")
}

fn header_bell_btn(ui: &mut egui::Ui, count: usize, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(32.0, 28.0), Sense::click());
    if resp.hovered() || active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(30, 33, 42));
    }
    let c = rect.center();
    let col = if active { TEXT_PRIMARY } else { TEXT_MUTED };
    let dome = Rect::from_center_size(Pos2::new(c.x - 1.0, c.y), Vec2::new(9.0, 9.0));
    ui.painter().rect_stroke(
        dome,
        CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 },
        Stroke::new(1.2_f32, col),
        egui::StrokeKind::Inside,
    );
    ui.painter().line_segment([Pos2::new(c.x - 7.0, c.y + 4.5), Pos2::new(c.x + 5.0, c.y + 4.5)], Stroke::new(1.3_f32, col));
    let badge = Rect::from_min_size(Pos2::new(c.x + 2.0, c.y - 9.0), Vec2::new(12.0, 12.0));
    ui.painter().rect_filled(
        badge,
        CornerRadius::same(2),
        if count > 0 { Color32::from_rgb(249, 115, 22) } else { Color32::from_rgb(55, 65, 81) },
    );
    ui.painter().text(badge.center(), Align2::CENTER_CENTER, count.to_string(), FontId::monospace(8.5), Color32::WHITE);
    resp.on_hover_text("View Updates & Activity Log")
}

fn seg_tab_btn(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    ui.add_sized(
        Vec2::new(92.0, 28.0),
        egui::Button::new(
            RichText::new(label)
                .monospace()
                .size(11.0)
                .strong()
                .color(if active { Color32::BLACK } else { TEXT_MUTED }),
        )
        .fill(if active { Color32::WHITE } else { BG_SURFACE })
        .stroke(Stroke::new(1.0_f32, if active { Color32::WHITE } else { BORDER_HAIRLINE }))
        .corner_radius(CornerRadius::ZERO),
    )
}

fn refresh_icon_btn(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(size, size), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().rect_filled(rect, CornerRadius::ZERO, BG_SURFACE);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0_f32, if resp.hovered() { BORDER_STRONG } else { BORDER_HAIRLINE }),
        egui::StrokeKind::Inside,
    );
    let c = rect.center();
    let col = if resp.hovered() { TEXT_PRIMARY } else { TEXT_MUTED };
    let r = 6.0_f32;
    let pts: Vec<Pos2> = (0..=14)
        .map(|k| {
            let t = -0.35 + (k as f32 / 14.0) * std::f32::consts::PI * 1.55;
            Pos2::new(c.x + t.cos() * r, c.y + t.sin() * r)
        })
        .collect();
    for w in pts.windows(2) {
        ui.painter().line_segment([w[0], w[1]], Stroke::new(1.3_f32, col));
    }
    if let Some(&end_pt) = pts.last() {
        ui.painter().line_segment([end_pt, Pos2::new(end_pt.x - 3.0, end_pt.y - 3.0)], Stroke::new(1.3_f32, col));
        ui.painter().line_segment([end_pt, Pos2::new(end_pt.x + 3.0, end_pt.y - 1.5)], Stroke::new(1.3_f32, col));
    }
    resp.on_hover_text("Check GitHub Releases now")
}

fn github_ext_link(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(62.0, 16.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let col = if resp.hovered() { TEXT_PRIMARY } else { TEXT_MUTED };
    ui.painter().text(Pos2::new(rect.min.x, rect.center().y), Align2::LEFT_CENTER, "GITHUB", FontId::monospace(10.0), col);
    let ax = rect.max.x - 9.0;
    let ay = rect.center().y;
    let st = Stroke::new(1.2_f32, col);
    ui.painter().line_segment([Pos2::new(ax, ay + 3.0), Pos2::new(ax + 6.0, ay - 3.0)], st);
    ui.painter().line_segment([Pos2::new(ax + 2.0, ay - 3.0), Pos2::new(ax + 6.0, ay - 3.0)], st);
    ui.painter().line_segment([Pos2::new(ax + 6.0, ay - 3.0), Pos2::new(ax + 6.0, ay + 1.0)], st);
    resp.on_hover_text(GITHUB_RELEASES_URL)
}

fn square_view_toggle(ui: &mut egui::Ui, active: bool, is_grid: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().rect_filled(rect, CornerRadius::ZERO, if active { Color32::WHITE } else { BG_SURFACE });
    ui.painter().rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0_f32, if active { Color32::WHITE } else { BORDER_HAIRLINE }),
        egui::StrokeKind::Inside,
    );
    let col = if active { Color32::BLACK } else { TEXT_MUTED };
    let c = rect.center();
    if is_grid {
        for dx in [-4.0_f32, 1.0] {
            for dy in [-4.0_f32, 1.0] {
                ui.painter().rect_filled(Rect::from_min_size(Pos2::new(c.x + dx, c.y + dy), Vec2::new(3.5, 3.5)), CornerRadius::ZERO, col);
            }
        }
    } else {
        for dy in [-4.0_f32, 0.0, 4.0] {
            ui.painter().line_segment([Pos2::new(c.x - 5.0, c.y + dy), Pos2::new(c.x + 5.0, c.y + dy)], Stroke::new(1.5_f32, col));
        }
    }
    resp.on_hover_text(if is_grid { "Grid view" } else { "List view" })
}

fn shield_btn(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(size, size), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().rect_filled(rect, CornerRadius::ZERO, BG_BUTTON);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0_f32, if resp.hovered() { BORDER_STRONG } else { BORDER_HAIRLINE }),
        egui::StrokeKind::Inside,
    );
    let c = rect.center();
    let st = Stroke::new(1.2_f32, TEXT_MUTED);
    let pts = [
        Pos2::new(c.x, c.y - 6.0),
        Pos2::new(c.x + 5.0, c.y - 4.0),
        Pos2::new(c.x + 4.5, c.y + 1.5),
        Pos2::new(c.x, c.y + 6.0),
        Pos2::new(c.x - 4.5, c.y + 1.5),
        Pos2::new(c.x - 5.0, c.y - 4.0),
        Pos2::new(c.x, c.y - 6.0),
    ];
    for w in pts.windows(2) {
        ui.painter().line_segment([w[0], w[1]], st);
    }
    resp.on_hover_text("Verify SHA-256 checksum")
}

fn run_cli_check(state: &LauncherInstalledState) -> i32 {
    match fetch_feed(&state.feed_url) {
        Ok(feed) => {
            let mut comps_json = Vec::new();
            let mut any_update = false;
            for c in &feed.components {
                let installed = detect_installed_version(state, &c.id, &c.exe_name, Some(c));
                let upd = installed == "Not Installed"
                    || compare_versions(&c.version, &installed) == Ordering::Greater;
                if upd {
                    any_update = true;
                }
                comps_json.push(json!({
                    "id": c.id,
                    "exe_name": c.exe_name,
                    "installed_version": installed,
                    "remote_version": c.version,
                    "sha256": c.sha256,
                    "update_available": upd
                }));
            }
            let out = json!({
                "status": "ok",
                "launcher_version": SLAP_VERSION,
                "feed_url": state.feed_url,
                "remote_version": feed.version,
                "tag": feed.tag,
                "update_available": any_update,
                "components": comps_json
            });
            println!("{}", serde_json::to_string_pretty(&out).unwrap());
            0
        }
        Err(e) => {
            eprintln!("{}", json!({ "status": "error", "error": e }));
            1
        }
    }
}

fn run_cli_update_now(state: &mut LauncherInstalledState) -> i32 {
    let feed = match fetch_feed(&state.feed_url) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("Feed check failed: {e}");
            return 1;
        }
    };
    let mut comps = feed.components.clone();
    comps.sort_by_key(|c| if c.id == "slap-launcher" { 1 } else { 0 });

    let mut updated_any = false;
    let mut pending_self = false;
    for comp in comps {
        let cur = detect_installed_version(state, &comp.id, &comp.exe_name, Some(&comp));
        let needs = cur == "Not Installed"
            || compare_versions(&comp.version, &cur) == Ordering::Greater;
        if !needs {
            println!("[SKIP] {} already at v{}", comp.id, cur);
            continue;
        }
        println!("[DOWN] Downloading {} v{} from {}...", comp.id, comp.version, comp.url);
        let staged = match download_and_verify_component(&state.feed_url, &comp) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("[FAIL] Download/verify {}: {e}", comp.id);
                return 1;
            }
        };
        if comp.id == "slap-server" {
            stop_any_running_slap_exe();
        }
        match apply_component_update_with_persist(state, &comp, &staged, true, false) {
            Ok(out) => {
                println!("[PASS] {}", out.message);
                updated_any = true;
                if out.self_update_pending {
                    pending_self = true;
                }
            }
            Err(e) => {
                eprintln!("[FAIL] Apply {}: {e}", comp.id);
                return 1;
            }
        }
    }
    if !updated_any {
        println!("[OK] All components already up to date (v{}).", feed.version);
    } else if pending_self {
        println!("[OK] Self-update helper spawned; exiting so slap-launcher.exe swaps cleanly.");
    }
    0
}

fn run_self_test_update(feed_path: &str, install_dir: &Path) -> i32 {
    println!("=== SLAP Launcher End-to-End Updater Test ===");
    let _ = std::fs::create_dir_all(install_dir);
    let mut state = LauncherInstalledState {
        install_dir: install_dir.to_string_lossy().into_owned(),
        feed_url: feed_path.to_string(),
        channel: "stable".into(),
        autostart_server: false,
        start_with_windows: false,
        auto_check: false,
        server_port: 8080,
        ..Default::default()
    };
    let feed = match fetch_feed(feed_path) {
        Ok(f) => f,
        Err(e) => {
            println!("[FAIL] Fetch feed: {e}");
            return 1;
        }
    };
    println!("[PASS] Feed Loaded v{} ({} components)", feed.version, feed.components.len());
    let mut all_ok = !feed.components.is_empty();
    for comp in &feed.components {
        match download_and_verify_component(feed_path, comp) {
            Ok(staged) => match apply_component_update_with_persist(&mut state, comp, &staged, false, false) {
                Ok(out) => {
                    let target = install_dir.join(&comp.exe_name);
                    let got = sha256_file(&target).unwrap_or_default();
                    let ok = got.eq_ignore_ascii_case(&comp.sha256);
                    println!("[{}] {} | {}", if ok { "PASS" } else { "FAIL" }, comp.id, out.message);
                    if !ok {
                        all_ok = false;
                    }
                }
                Err(e) => {
                    println!("[FAIL] {} | apply error: {e}", comp.id);
                    all_ok = false;
                }
            },
            Err(e) => {
                println!("[FAIL] {} | verify error: {e}", comp.id);
                all_ok = false;
            }
        }
    }
    if all_ok { 0 } else { 1 }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = maybe_run_self_update_helper(&args) {
        std::process::exit(code);
    }

    let mut start_tray_mode = false;
    let mut verify_tray = false;
    let mut cli_check = false;
    let mut cli_update_now = false;
    let mut feed_override: Option<String> = None;
    let mut install_override: Option<PathBuf> = None;
    let mut screenshot_out: Option<PathBuf> = None;
    let mut self_test_feed: Option<String> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--version" | "-V" => {
                println!("slap-launcher {SLAP_VERSION}");
                std::process::exit(0);
            }
            "--tray" => {
                start_tray_mode = true;
                i += 1;
            }
            "--verify-tray" => {
                verify_tray = true;
                i += 1;
            }
            "--check" => {
                cli_check = true;
                i += 1;
            }
            "--update-now" => {
                cli_update_now = true;
                i += 1;
            }
            "--feed" if i + 1 < args.len() => {
                feed_override = Some(args[i + 1].clone());
                i += 2;
            }
            "--install-dir" if i + 1 < args.len() => {
                install_override = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--screenshot" if i + 1 < args.len() => {
                screenshot_out = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--self-test-update" if i + 1 < args.len() => {
                self_test_feed = Some(args[i + 1].clone());
                i += 2;
            }
            _ => i += 1,
        }
    }

    if verify_tray {
        match verify_tray_registration() {
            Ok(info) if info.nim_add_ok => {
                println!("[PASS] Tray Icon Registered (hwnd=0x{:x}, hicon=0x{:x})", info.hwnd, info.hicon);
                std::process::exit(0);
            }
            Ok(info) => {
                println!("[PASS-ISOLATED] Tray Window & Icon OK (hwnd=0x{:x}, hicon=0x{:x}); Shell_TrayWnd absent", info.hwnd, info.hicon);
                std::process::exit(0);
            }
            Err(e) => {
                println!("[FAIL] Tray Icon Registration failed: {e}");
                std::process::exit(1);
            }
        }
    }

    if let Some(feed_path) = self_test_feed {
        let dir = install_override.unwrap_or_else(|| {
            std::env::temp_dir().join(format!("slap_updater_e2e_{}", std::process::id()))
        });
        std::process::exit(run_self_test_update(&feed_path, &dir));
    }

    let mut state = load_installed_state(install_override.as_deref(), feed_override.as_deref());
    if cli_check {
        std::process::exit(run_cli_check(&state));
    }
    if cli_update_now {
        std::process::exit(run_cli_update_now(&mut state));
    }

    let _single_instance_guard = if screenshot_out.is_none() {
        match acquire_single_instance(!start_tray_mode) {
            SingleInstanceResult::Primary(guard) => {
                append_launcher_log(&format!(
                    "SLAP Launcher v{SLAP_VERSION} started (tray={start_tray_mode}, pid={})",
                    std::process::id()
                ));
                Some(guard)
            }
            SingleInstanceResult::AlreadyRunning => {
                return Ok(());
            }
        }
    } else {
        None
    };

    state.start_with_windows = is_windows_startup_enabled();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("SLAP Launcher")
        .with_decorations(false)
        .with_inner_size([1060.0, 660.0])
        .with_min_inner_size([920.0, 580.0]);
    if let Some(ico) = load_viewport_icon() {
        viewport = viewport.with_icon(ico);
    }

    eframe::run_native(
        "SLAP Launcher",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |_cc| {
            Ok(Box::new(LauncherApp::new(
                state,
                start_tray_mode,
                screenshot_out,
            )))
        }),
    )
}
