use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use crate::core::AppState;
use crate::db::default_db_path;
#[allow(unused_imports)]
use crate::embedded::{read_config_str, read_web_asset, user_data_dir};
use crate::serial::list_serial_ports;

#[derive(Debug, Clone, Serialize)]
pub struct ComponentCheck {
    pub id: String,
    pub name: String,
    pub category: String,
    pub status: String,
    pub detail: String,
    pub hint: String,
    pub can_install: bool,
    pub install_action: Option<String>,
    pub install_label: Option<String>,
    pub secondary_action: Option<String>,
    pub secondary_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct InstallTaskState {
    pub running: bool,
    pub action: Option<String>,
    pub status: String,
    pub message: String,
    pub logs: Vec<String>,
}

static INSTALL_STATE: OnceLock<Mutex<InstallTaskState>> = OnceLock::new();

fn task_lock() -> &'static Mutex<InstallTaskState> {
    INSTALL_STATE.get_or_init(|| {
        Mutex::new(InstallTaskState {
            running: false,
            action: None,
            status: "idle".to_string(),
            message: "Ready".to_string(),
            logs: Vec::new(),
        })
    })
}

pub fn get_install_status() -> InstallTaskState {
    task_lock().lock().unwrap().clone()
}

fn set_task_running(action: &str, msg: &str) {
    let mut st = task_lock().lock().unwrap();
    st.running = true;
    st.action = Some(action.to_string());
    st.status = "running".to_string();
    st.message = msg.to_string();
    st.logs.clear();
    st.logs.push(msg.to_string());
}

fn push_task_log(line: impl Into<String>) {
    let mut st = task_lock().lock().unwrap();
    let s = line.into();
    st.message = s.clone();
    st.logs.push(s);
    if st.logs.len() > 40 {
        let drop_n = st.logs.len() - 40;
        st.logs.drain(..drop_n);
    }
}

fn finish_task(ok: bool, msg: impl Into<String>) {
    let mut st = task_lock().lock().unwrap();
    let s = msg.into();
    st.running = false;
    st.status = if ok { "done".to_string() } else { "error".to_string() };
    st.message = s.clone();
    st.logs.push(s);
}

pub fn detect_lan_ipv4() -> Option<String> {
    for probe in ["8.8.8.8:80", "192.168.1.1:80", "10.0.0.1:80"] {
        if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
            if sock.connect(probe).is_ok() {
                if let Ok(std::net::SocketAddr::V4(v4)) = sock.local_addr() {
                    let ip = *v4.ip();
                    if !ip.is_loopback() && !ip.is_unspecified() {
                        return Some(ip.to_string());
                    }
                }
            }
        }
    }
    None
}

fn vid_pid_chipset(hwid: &str) -> Option<&'static str> {
    let upper = hwid.to_ascii_uppercase();
    if upper.contains("0403") {
        Some("FTDI FT232 USB-RS232")
    } else if upper.contains("067B") {
        Some("Prolific PL2303 USB-RS232")
    } else if upper.contains("10C4") {
        Some("Silicon Labs CP210x USB-UART")
    } else if upper.contains("1A86") {
        Some("WCH CH340 USB-Serial")
    } else {
        None
    }
}

fn find_obs_binary() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let mut candidates = vec![
            PathBuf::from(r"C:\Program Files\obs-studio\bin\64bit\obs64.exe"),
            PathBuf::from(r"C:\Program Files (x86)\obs-studio\bin\64bit\obs64.exe"),
        ];
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            candidates.insert(
                0,
                PathBuf::from(local).join(r"Programs\OBS-Studio\bin\64bit\obs64.exe"),
            );
        }
        return candidates.into_iter().find(|p| p.is_file());
    }
    #[cfg(not(windows))]
    {
        for p in ["/usr/bin/obs", "/usr/local/bin/obs", "/snap/bin/obs"] {
            let pb = PathBuf::from(p);
            if pb.is_file() {
                return Some(pb);
            }
        }
        if let Ok(out) = Command::new("sh").args(["-c", "command -v obs"]).output() {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
        }
        None
    }
}

fn obs_scenes_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA")
            .map(|p| PathBuf::from(p).join(r"obs-studio\basic\scenes"))
    }
    #[cfg(not(windows))]
    {
        dirs::config_dir().map(|p| p.join("obs-studio/basic/scenes"))
    }
}

fn find_app_browser() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let mut candidates = vec![
            PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
            PathBuf::from(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
            PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        ];
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let b = PathBuf::from(local);
            candidates.push(b.join(r"Google\Chrome\Application\chrome.exe"));
            candidates.push(b.join(r"Microsoft\Edge\Application\msedge.exe"));
        }
        return candidates.into_iter().find(|p| p.is_file());
    }
    #[cfg(not(windows))]
    {
        for bin in ["chromium", "chromium-browser", "google-chrome", "microsoft-edge"] {
            if let Ok(out) = Command::new("sh")
                .args(["-c", &format!("command -v {}", bin)])
                .output()
            {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Some(PathBuf::from(s));
                    }
                }
            }
        }
        None
    }
}

fn shortcuts_present() -> (bool, String) {
    #[cfg(windows)]
    {
        let desktop = dirs::desktop_dir().map(|d| d.join("SLAP Scoreboard.lnk"));
        let start = std::env::var_os("APPDATA")
            .map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs\SLAP\SLAP Scoreboard.lnk"));
        let d_ok = desktop.as_ref().map(|p| p.is_file()).unwrap_or(false);
        let s_ok = start.as_ref().map(|p| p.is_file()).unwrap_or(false);
        if d_ok || s_ok {
            let path = if d_ok { desktop.unwrap() } else { start.unwrap() };
            return (true, path.display().to_string());
        }
        (false, "Desktop / Start Menu shortcut missing".to_string())
    }
    #[cfg(not(windows))]
    {
        let user_desk = dirs::data_local_dir().map(|d| d.join("applications/slap.desktop"));
        let sys_desk = PathBuf::from("/usr/share/applications/slap.desktop");
        if user_desk.as_ref().map(|p| p.is_file()).unwrap_or(false) {
            return (true, user_desk.unwrap().display().to_string());
        }
        if sys_desk.is_file() {
            return (true, sys_desk.display().to_string());
        }
        (false, "~/.local/share/applications/slap.desktop missing".to_string())
    }
}

fn user_in_dialout() -> bool {
    #[cfg(windows)]
    {
        true
    }
    #[cfg(not(windows))]
    {
        if unsafe { libc_is_root() } {
            return true;
        }
        if let Ok(out) = Command::new("id").arg("-nG").output() {
            let txt = String::from_utf8_lossy(&out.stdout);
            return txt.split_whitespace().any(|g| g == "dialout");
        }
        false
    }
}

#[cfg(not(windows))]
unsafe fn libc_is_root() -> bool {
    std::env::var("EUID").ok().as_deref() == Some("0")
        || std::env::var("USER").ok().as_deref() == Some("root")
}

fn check_windows_firewall_rule() -> bool {
    #[cfg(windows)]
    {
        if let Ok(out) = Command::new("netsh")
            .args(["advfirewall", "firewall", "show", "rule", "name=SLAP Broadcast Server"])
            .output()
        {
            return out.status.success();
        }
        false
    }
    #[cfg(not(windows))]
    {
        true
    }
}

pub fn detect_all_components(app: &AppState) -> Value {
    let cfg = app.config.read().unwrap().clone();
    let ports = list_serial_ports();
    let mut items: Vec<ComponentCheck> = Vec::new();

    // 1. USB-RS232 Serial Adapter
    let dialout_ok = user_in_dialout();
    if !ports.is_empty() {
        let port_desc: Vec<String> = ports
            .iter()
            .map(|p| {
                if let Some(chip) = vid_pid_chipset(&p.hwid) {
                    format!("{} ({})", p.device, chip)
                } else if !p.description.is_empty() {
                    format!("{} ({})", p.device, p.description)
                } else {
                    p.device.clone()
                }
            })
            .collect();
        if !dialout_ok {
            items.push(ComponentCheck {
                id: "usb_serial".into(),
                name: "USB-RS232 Adapter".into(),
                category: "required".into(),
                status: "warning".into(),
                detail: format!("Detected {}, but user lacks dialout group permission", port_desc.join(", ")),
                hint: "Run Fix dialout Group or sudo usermod -aG dialout $USER so /dev/ttyUSB0 opens without sudo.".into(),
                can_install: true,
                install_action: Some("fix_dialout".into()),
                install_label: Some("Fix dialout Group".into()),
                secondary_action: None,
                secondary_label: None,
            });
        } else {
            items.push(ComponentCheck {
                id: "usb_serial".into(),
                name: "USB-RS232 Adapter".into(),
                category: "required".into(),
                status: "ok".into(),
                detail: port_desc.join(", "),
                hint: "Ready for Fair-Play MP-70 DB-9 null-modem input at 9600 8N1.".into(),
                can_install: false,
                install_action: None,
                install_label: None,
                secondary_action: None,
                secondary_label: None,
            });
        }
    } else {
        items.push(ComponentCheck {
            id: "usb_serial".into(),
            name: "USB-RS232 Adapter".into(),
            category: "recommended".into(),
            status: "warning".into(),
            detail: "No USB-serial COM/ttyUSB port plugged in (Simulator & Playtest work without it)".into(),
            hint: if cfg!(windows) {
                "Plug in your null-modem RS-232 to USB adapter. Need drivers for FTDI adapters? Click Auto-Install Driver."
            } else {
                "Plug in your null-modem RS-232 to USB adapter (/dev/ttyUSB0). Kernel ftdi_sio/cp210x/ch341 drivers are built into Debian."
            }
            .into(),
            can_install: cfg!(windows),
            install_action: if cfg!(windows) { Some("install_usb_driver".into()) } else { None },
            install_label: if cfg!(windows) { Some("Install FTDI Driver".into()) } else { None },
            secondary_action: if !dialout_ok { Some("fix_dialout".into()) } else { None },
            secondary_label: if !dialout_ok { Some("Fix dialout Group".into()) } else { None },
        });
    }

    // 2. OBS Studio
    if let Some(obs) = find_obs_binary() {
        items.push(ComponentCheck {
            id: "obs_studio".into(),
            name: "OBS Studio".into(),
            category: "recommended".into(),
            status: "ok".into(),
            detail: obs.display().to_string(),
            hint: "Use Browser Sources (1920x1080) or import SLAP_Broadcast scene collection.".into(),
            can_install: false,
            install_action: None,
            install_label: None,
            secondary_action: Some("launch_obs".into()),
            secondary_label: Some("Launch OBS".into()),
        });
    } else {
        items.push(ComponentCheck {
            id: "obs_studio".into(),
            name: "OBS Studio".into(),
            category: "recommended".into(),
            status: "missing".into(),
            detail: "Not detected in standard install folders".into(),
            hint: if cfg!(windows) {
                "Downloads portable OBS Studio 33.0.3 user-locally (no admin prompt required)."
            } else {
                "Installs obs-studio via apt-get when passwordless sudo is available."
            }
            .into(),
            can_install: true,
            install_action: Some("install_obs".into()),
            install_label: Some("Auto-Install OBS".into()),
            secondary_action: None,
            secondary_label: None,
        });
    }

    // 3. OBS Scene Collection
    let scene_file = obs_scenes_dir().map(|d| d.join("SLAP_Broadcast.json"));
    if let Some(sf) = scene_file.as_ref().filter(|p| p.is_file()) {
        items.push(ComponentCheck {
            id: "obs_scene".into(),
            name: "OBS SLAP Scene".into(),
            category: "recommended".into(),
            status: "ok".into(),
            detail: sf.display().to_string(),
            hint: "Select SLAP_Broadcast under Scene Collection in OBS Studio.".into(),
            can_install: false,
            install_action: None,
            install_label: None,
            secondary_action: Some("install_obs_scene".into()),
            secondary_label: Some("Reinstall Scene".into()),
        });
    } else {
        items.push(ComponentCheck {
            id: "obs_scene".into(),
            name: "OBS SLAP Scene".into(),
            category: "recommended".into(),
            status: "missing".into(),
            detail: "SLAP_Broadcast.json not installed in OBS user profile".into(),
            hint: "Installs SLAP's pre-wired overlays (Scorebug, Goal Splash, Penalty Box, Power Play) offline.".into(),
            can_install: true,
            install_action: Some("install_obs_scene".into()),
            install_label: Some("Install OBS Scene".into()),
            secondary_action: None,
            secondary_label: None,
        });
    }

    // 4. Desktop & Start Menu / .desktop Launchers
    let (sc_ok, sc_detail) = shortcuts_present();
    items.push(ComponentCheck {
        id: "desktop_shortcuts".into(),
        name: "App Shortcuts".into(),
        category: "recommended".into(),
        status: if sc_ok { "ok".into() } else { "warning".into() },
        detail: sc_detail,
        hint: "Creates one-click desktop/menu shortcuts that start the tray and open SLAP cleanly.".into(),
        can_install: !sc_ok,
        install_action: if !sc_ok { Some("install_shortcuts".into()) } else { None },
        install_label: if !sc_ok { Some("Create Shortcuts".into()) } else { None },
        secondary_action: if sc_ok { Some("install_shortcuts".into()) } else { None },
        secondary_label: if sc_ok { Some("Refresh Shortcuts".into()) } else { None },
    });

    // 5. Wi-Fi LAN Remote & Firewall
    let lan_ip = detect_lan_ipv4();
    let fw_ok = check_windows_firewall_rule();
    items.push(ComponentCheck {
        id: "lan_remote".into(),
        name: "Phone LAN & Firewall".into(),
        category: "recommended".into(),
        status: if lan_ip.is_some() { "ok".into() } else { "warning".into() },
        detail: match (&lan_ip, cfg!(windows), fw_ok) {
            (Some(ip), true, true) => format!("http://{}:{}/remote (Firewall rule active)", ip, cfg.web.port),
            (Some(ip), true, false) => format!("http://{}:{}/remote (Private Wi-Fi Firewall rule optional)", ip, cfg.web.port),
            (Some(ip), false, _) => format!("http://{}:{}/remote", ip, cfg.web.port),
            (None, _, _) => "Only loopback 127.0.0.1 detected (connect Wi-Fi/Ethernet for phone remote)".into(),
        },
        hint: "Lets phones scan the QR code and control goals, horns, and overlays over LAN.".into(),
        can_install: cfg!(windows) && !fw_ok,
        install_action: if cfg!(windows) && !fw_ok { Some("allow_firewall".into()) } else { None },
        install_label: if cfg!(windows) && !fw_ok { Some("Add Firewall Rule".into()) } else { None },
        secondary_action: None,
        secondary_label: None,
    });

    // 6. Local App-Mode Browser
    if let Some(br) = find_app_browser() {
        items.push(ComponentCheck {
            id: "app_browser".into(),
            name: "Local App Browser".into(),
            category: "recommended".into(),
            status: "ok".into(),
            detail: br.display().to_string(),
            hint: "Opens SLAP in a clean frameless desktop window (--app mode).".into(),
            can_install: false,
            install_action: None,
            install_label: None,
            secondary_action: None,
            secondary_label: None,
        });
    } else {
        items.push(ComponentCheck {
            id: "app_browser".into(),
            name: "Local App Browser".into(),
            category: "recommended".into(),
            status: "warning".into(),
            detail: "Edge/Chrome/Chromium binary not found; falling back to default OS browser".into(),
            hint: "Any modern browser works fine; Edge or Chrome enables dedicated --app window mode.".into(),
            can_install: false,
            install_action: None,
            install_label: None,
            secondary_action: None,
            secondary_label: None,
        });
    }

    // 7. SQLite DB
    let db_path = default_db_path();
    let db_size = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
    let teams_count = app
        .db
        .lock()
        .ok()
        .and_then(|db| db.list_saved_teams().ok())
        .map(|v| v.len())
        .unwrap_or(0);
    items.push(ComponentCheck {
        id: "sqlite_db".into(),
        name: "Team & Game Database".into(),
        category: "required".into(),
        status: if db_path.is_file() { "ok".into() } else { "warning".into() },
        detail: format!("{} ({} KB, {} saved teams)", db_path.display(), db_size / 1024, teams_count),
        hint: "Stores reusable teams, player rosters, logos, and recorded game logs.".into(),
        can_install: false,
        install_action: None,
        install_label: None,
        secondary_action: None,
        secondary_label: None,
    });

    // 8. CasparCG (Optional)
    let caspar_on = app.caspar.lock().map(|c| c.is_connected()).unwrap_or(false);
    items.push(ComponentCheck {
        id: "casparcg".into(),
        name: "CasparCG Server (Optional)".into(),
        category: "optional".into(),
        status: if caspar_on { "ok".into() } else { "warning".into() },
        detail: if caspar_on {
            format!("Connected {}:{}", cfg.caspar.host, cfg.caspar.port)
        } else {
            format!("Not connected ({}:{} - only needed for SDI key/fill switchers)", cfg.caspar.host, cfg.caspar.port)
        },
        hint: "OBS Browser Sources work standalone without CasparCG.".into(),
        can_install: false,
        install_action: None,
        install_label: None,
        secondary_action: None,
        secondary_label: None,
    });

    let ok_n = items.iter().filter(|i| i.status == "ok").count();
    let warn_n = items.iter().filter(|i| i.status == "warning").count();
    let miss_n = items.iter().filter(|i| i.status == "missing").count();
    let inst_n = items.iter().filter(|i| i.can_install).count();

    json!({
        "status": "ok",
        "platform": std::env::consts::OS,
        "summary": {
            "total": items.len(),
            "ok": ok_n,
            "warning": warn_n,
            "missing": miss_n,
            "installable": inst_n
        },
        "components": items
    })
}

fn do_install_obs_scene(root_dir: &Path) -> Result<String, String> {
    let dir = obs_scenes_dir().ok_or_else(|| "Cannot resolve OBS config directory".to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Failed creating OBS scenes dir: {}", e))?;
    let json = read_config_str(root_dir, "SLAP_OBS_SceneCollection.json")
        .ok_or_else(|| "Embedded SLAP_OBS_SceneCollection.json not found".to_string())?;
    let dest = dir.join("SLAP_Broadcast.json");
    std::fs::write(&dest, json).map_err(|e| format!("Failed writing OBS scene: {}", e))?;
    Ok(format!("Installed OBS scene collection: {}", dest.display()))
}

fn do_install_shortcuts(root_dir: &Path) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Cannot resolve current exe: {}", e))?;
    let exe_str = exe.display().to_string();
    #[cfg_attr(not(windows), allow(unused_variables))]
    let work_dir = exe.parent().unwrap_or_else(|| Path::new(".")).display().to_string();

    #[cfg(windows)]
    {
        let _ = root_dir;
        let ps = format!(
            r#"$ws = New-Object -ComObject WScript.Shell; $d = [Environment]::GetFolderPath('Desktop'); $p = Join-Path ([Environment]::GetFolderPath('Programs')) 'SLAP'; New-Item -ItemType Directory -Force -Path $p | Out-Null; foreach ($lnk in @((Join-Path $d 'SLAP Scoreboard.lnk'), (Join-Path $p 'SLAP Scoreboard.lnk'))) {{ $sc = $ws.CreateShortcut($lnk); $sc.TargetPath = '{0}'; $sc.WorkingDirectory = '{1}'; $sc.Arguments = '--no-caspar --tray --open'; $sc.IconLocation = '{0},0'; $sc.Save() }}; $sim = $ws.CreateShortcut((Join-Path $p 'SLAP Built-in Simulator.lnk')); $sim.TargetPath = '{0}'; $sim.WorkingDirectory = '{1}'; $sim.Arguments = '--no-caspar --simulate --tray --open'; $sim.IconLocation = '{0},0'; $sim.Save()"#,
            exe_str.replace('\'', "''"),
            work_dir.replace('\'', "''")
        );
        let out = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps])
            .output()
            .map_err(|e| format!("PowerShell shortcut error: {}", e))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).to_string());
        }
        Ok("Created Desktop and Start Menu shortcuts for SLAP Scoreboard.".into())
    }
    #[cfg(not(windows))]
    {
        let share = dirs::data_local_dir().ok_or_else(|| "Cannot resolve ~/.local/share".to_string())?;
        let apps = share.join("applications");
        let icons = share.join("icons/hicolor/256x256/apps");
        std::fs::create_dir_all(&apps).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&icons).map_err(|e| e.to_string())?;
        if let Some((bytes, _)) = read_web_asset(root_dir, "img/favicon.png") {
            let _ = std::fs::write(icons.join("slap.png"), bytes);
        }
        let main_desk = format!(
            "[Desktop Entry]\nType=Application\nName=SLAP Scoreboard\nComment=Scoreboard Live Automation Platform\nExec={} --no-caspar --open\nIcon=slap\nTerminal=false\nCategories=AudioVideo;Video;Sports;\nStartupNotify=false\n",
            exe_str
        );
        let sim_desk = format!(
            "[Desktop Entry]\nType=Application\nName=SLAP Built-in Simulator\nComment=Launch SLAP Simulator\nExec={} --no-caspar --simulate --open\nIcon=slap\nTerminal=false\nCategories=AudioVideo;Video;Sports;\nStartupNotify=false\n",
            exe_str
        );
        std::fs::write(apps.join("slap.desktop"), main_desk).map_err(|e| e.to_string())?;
        std::fs::write(apps.join("slap-simulator.desktop"), sim_desk).map_err(|e| e.to_string())?;
        let _ = Command::new("update-desktop-database").arg(&apps).output();
        Ok(format!("Created Linux desktop launchers in {}", apps.display()))
    }
}

fn do_launch_obs() -> Result<String, String> {
    let obs = find_obs_binary().ok_or_else(|| "OBS Studio is not installed".to_string())?;
    let mut cmd = Command::new(&obs);
    if let Some(parent) = obs.parent() {
        cmd.current_dir(parent);
    }
    cmd.spawn().map_err(|e| format!("Failed launching OBS: {}", e))?;
    Ok(format!("Launched OBS Studio ({})", obs.display()))
}

fn do_allow_firewall(port: u16) -> Result<String, String> {
    #[cfg(windows)]
    {
        let netsh_args = format!(
            "advfirewall firewall add rule name=\"SLAP Broadcast Server\" dir=in action=allow protocol=TCP localport={} profile=private",
            port
        );
        let ps = format!(
            "Start-Process netsh -ArgumentList '{}' -Verb RunAs -Wait",
            netsh_args.replace('\'', "''")
        );
        let out = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps])
            .output()
            .map_err(|e| format!("Firewall prompt error: {}", e))?;
        if out.status.success() {
            Ok(format!("Added Private-network TCP port {} firewall rule.", port))
        } else {
            Err("UAC prompt canceled or failed adding firewall rule.".into())
        }
    }
    #[cfg(not(windows))]
    {
        let out = Command::new("sudo")
            .args(["-n", "ufw", "allow", &format!("{}/tcp", port)])
            .output();
        match out {
            Ok(o) if o.status.success() => Ok(format!("Allowed TCP port {}/tcp in ufw.", port)),
            _ => Ok(format!("Run `sudo ufw allow {}/tcp` if ufw firewall is enabled.", port)),
        }
    }
}

fn do_fix_dialout() -> Result<String, String> {
    #[cfg(windows)]
    {
        Ok("Windows does not use dialout groups.".into())
    }
    #[cfg(not(windows))]
    {
        let user = std::env::var("USER").unwrap_or_else(|_| "root".into());
        let out = Command::new("sudo")
            .args(["-n", "usermod", "-aG", "dialout", &user])
            .output()
            .map_err(|e| format!("sudo error: {}", e))?;
        if out.status.success() {
            Ok(format!("Added {} to dialout group (re-login to apply to current session).", user))
        } else {
            Err(format!("Run `sudo usermod -aG dialout {}` in terminal to grant serial port permission.", user))
        }
    }
}

fn do_install_obs_blocking(root_dir: &Path) -> Result<String, String> {
    if find_obs_binary().is_some() {
        let _ = do_install_obs_scene(root_dir);
        return Ok("OBS Studio is already installed; verified SLAP_Broadcast scene.".into());
    }
    #[cfg(windows)]
    {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .ok_or_else(|| "LOCALAPPDATA not set".to_string())?;
        let dest = local.join(r"Programs\OBS-Studio");
        let zip_path = std::env::temp_dir().join("slap_obs_33.0.3.zip");
        let url = "https://github.com/obsproject/obs-studio/releases/download/33.0.3/OBS-Studio-33.0.3-Windows-x64.zip";

        push_task_log("Downloading portable OBS Studio 33.0.3 (user-local, no admin required)...");
        let ps_dl = format!(
            "Invoke-WebRequest -Uri '{}' -OutFile '{}' -UseBasicParsing",
            url,
            zip_path.display().to_string().replace('\'', "''")
        );
        let dl = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps_dl])
            .output()
            .map_err(|e| format!("Download spawn error: {}", e))?;
        if !dl.status.success() {
            return Err(format!("OBS download failed: {}", String::from_utf8_lossy(&dl.stderr)));
        }

        push_task_log(format!("Extracting OBS Studio to {}...", dest.display()));
        std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
        let ps_ex = format!(
            "Expand-Archive -Path '{}' -DestinationPath '{}' -Force",
            zip_path.display().to_string().replace('\'', "''"),
            dest.display().to_string().replace('\'', "''")
        );
        let ex = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps_ex])
            .output()
            .map_err(|e| format!("Extract error: {}", e))?;
        let _ = std::fs::remove_file(&zip_path);
        if !ex.status.success() {
            return Err(format!("OBS extract failed: {}", String::from_utf8_lossy(&ex.stderr)));
        }
        let _ = do_install_obs_scene(root_dir);
        Ok(format!("Installed portable OBS Studio + SLAP_Broadcast scene at {}", dest.display()))
    }
    #[cfg(not(windows))]
    {
        push_task_log("Installing obs-studio via apt-get...");
        let upd = Command::new("sudo")
            .args(["-n", "apt-get", "update", "-qq"])
            .output()
            .map_err(|e| format!("apt-get update failed: {}", e))?;
        if !upd.status.success() {
            return Err("Run `sudo apt-get update && sudo apt-get install -y obs-studio` in terminal (passwordless sudo unavailable).".into());
        }
        let inst = Command::new("sudo")
            .args(["-n", "env", "DEBIAN_FRONTEND=noninteractive", "apt-get", "install", "-y", "obs-studio"])
            .output()
            .map_err(|e| format!("apt-get install failed: {}", e))?;
        if !inst.status.success() {
            return Err(format!("apt-get install obs-studio failed: {}", String::from_utf8_lossy(&inst.stderr)));
        }
        let _ = do_install_obs_scene(root_dir);
        Ok("Installed obs-studio and SLAP_Broadcast scene cleanly.".into())
    }
}

fn do_install_usb_driver_blocking() -> Result<String, String> {
    #[cfg(windows)]
    {
        push_task_log("Checking winget for FTDI CDM VCP USB-Serial driver...");
        if let Ok(out) = Command::new("winget")
            .args(["install", "--id", "FTDI.CDMDriver", "--exact", "--silent", "--accept-package-agreements", "--accept-source-agreements"])
            .output()
        {
            if out.status.success() {
                return Ok("Installed FTDI USB-Serial CDM driver via winget.".into());
            }
        }
        push_task_log("Opening official FTDI VCP drivers page in browser...");
        crate::tray::open_app_window("https://ftdichip.com/drivers/vcp-drivers/");
        Ok("Opened official FTDI VCP driver download page (or Windows Update installs automatically once plugged in).".into())
    }
    #[cfg(not(windows))]
    {
        Ok("Linux includes built-in kernel drivers for FTDI, CP210x, Prolific, and CH340 USB-serial adapters.".into())
    }
}

pub fn trigger_install_action(app: Arc<AppState>, action: &str) -> Result<InstallTaskState, String> {
    {
        let st = task_lock().lock().unwrap();
        if st.running {
            return Err(format!("Installer already running ({})", st.action.as_deref().unwrap_or("task")));
        }
    }

    let root = app.root_dir.clone();
    let port = app.config.read().unwrap().web.port;

    match action {
        "install_obs_scene" => {
            set_task_running(action, "Installing OBS SLAP_Broadcast scene collection...");
            match do_install_obs_scene(&root) {
                Ok(m) => finish_task(true, m),
                Err(e) => finish_task(false, e),
            }
            Ok(get_install_status())
        }
        "install_shortcuts" => {
            set_task_running(action, "Creating desktop shortcuts...");
            match do_install_shortcuts(&root) {
                Ok(m) => finish_task(true, m),
                Err(e) => finish_task(false, e),
            }
            Ok(get_install_status())
        }
        "launch_obs" => {
            set_task_running(action, "Launching OBS Studio...");
            match do_launch_obs() {
                Ok(m) => finish_task(true, m),
                Err(e) => finish_task(false, e),
            }
            Ok(get_install_status())
        }
        "allow_firewall" => {
            set_task_running(action, "Requesting Private-network Firewall rule...");
            match do_allow_firewall(port) {
                Ok(m) => finish_task(true, m),
                Err(e) => finish_task(false, e),
            }
            Ok(get_install_status())
        }
        "fix_dialout" => {
            set_task_running(action, "Adding user to dialout serial group...");
            match do_fix_dialout() {
                Ok(m) => finish_task(true, m),
                Err(e) => finish_task(false, e),
            }
            Ok(get_install_status())
        }
        "install_obs" => {
            set_task_running(action, "Starting automated OBS Studio install...");
            std::thread::spawn(move || match do_install_obs_blocking(&root) {
                Ok(m) => finish_task(true, m),
                Err(e) => finish_task(false, e),
            });
            Ok(get_install_status())
        }
        "install_usb_driver" => {
            set_task_running(action, "Starting USB-RS232 driver helper...");
            std::thread::spawn(move || match do_install_usb_driver_blocking() {
                Ok(m) => finish_task(true, m),
                Err(e) => finish_task(false, e),
            });
            Ok(get_install_status())
        }
        "install_all" => {
            set_task_running(action, "Auto-installing missing SLAP components...");
            std::thread::spawn(move || {
                if let Err(e) = do_install_obs_scene(&root) {
                    push_task_log(format!("OBS scene note: {}", e));
                } else {
                    push_task_log("OBS SLAP_Broadcast scene ready.");
                }
                if !shortcuts_present().0 {
                    match do_install_shortcuts(&root) {
                        Ok(m) => push_task_log(m),
                        Err(e) => push_task_log(format!("Shortcuts note: {}", e)),
                    }
                }
                if find_obs_binary().is_none() {
                    if let Err(e) = do_install_obs_blocking(&root) {
                        finish_task(false, e);
                        return;
                    }
                }
                finish_task(true, "All automated components installed and ready.");
            });
            Ok(get_install_status())
        }
        _ => Err(format!("Unknown install action: {}", action)),
    }
}

#[derive(Debug, Deserialize)]
pub struct IssueReportRequest {
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub trigger: String,
    #[serde(default)]
    pub page_url: String,
    #[serde(default)]
    pub user_agent: String,
    #[serde(default)]
    pub viewport: String,
    #[serde(default)]
    pub console_errors: Vec<String>,
    pub screenshot_data_url: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
}

fn b64_val(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn decode_base64_str(s: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for &b in s.as_bytes() {
        if b == b'=' || b.is_ascii_whitespace() {
            continue;
        }
        let val = b64_val(b).ok_or_else(|| "Invalid base64 character".to_string())?;
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            b' ' => out.push_str("%20"),
            b'\n' => out.push_str("%0A"),
            _ => {
                use std::fmt::Write;
                let _ = write!(out, "%{:02X}", b);
            }
        }
    }
    out
}

pub fn submit_issue_report(app: &AppState, req: IssueReportRequest) -> Result<Value, String> {
    let title = if req.title.trim().is_empty() {
        "SLAP Bug Report".to_string()
    } else {
        req.title.trim().to_string()
    };

    let stamp = Local::now().format("%Y%m%d_%H%M%S").to_string();
    let report_dir = user_data_dir().join("issue_reports").join(format!("issue_{}", stamp));
    std::fs::create_dir_all(&report_dir).map_err(|e| format!("Failed creating report dir: {}", e))?;

    let mut screenshot_saved = false;
    let mut screenshot_path = None;
    if let Some(data_url) = &req.screenshot_data_url {
        if let Some((_, b64)) = data_url.split_once("base64,") {
            if let Ok(bytes) = decode_base64_str(b64) {
                let png_path = report_dir.join("screenshot.png");
                if std::fs::write(&png_path, bytes).is_ok() {
                    screenshot_saved = true;
                    screenshot_path = Some(png_path.display().to_string());
                }
            }
        }
    }

    let components = detect_all_components(app);
    let snap = app.system.read().unwrap().snapshot();
    let (raw_hex, raw_ascii, recent_frames) = {
        let p = app.parser.lock().unwrap();
        let frames: Vec<_> = p.recent_frames.iter().take(10).cloned().collect();
        (p.last_raw_hex.clone(), p.last_raw_ascii.clone(), frames)
    };

    let diag = json!({
        "slap_version": env!("CARGO_PKG_VERSION"),
        "platform": format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH),
        "trigger": req.trigger,
        "page_url": req.page_url,
        "viewport": req.viewport,
        "user_agent": req.user_agent,
        "console_errors": req.console_errors,
        "state": snap,
        "latest_raw_hex": raw_hex,
        "latest_raw_ascii": raw_ascii,
        "recent_frames": recent_frames,
        "components": components,
        "screenshot_path": screenshot_path,
    });
    let _ = std::fs::write(
        report_dir.join("diagnostics.json"),
        serde_json::to_string_pretty(&diag).unwrap_or_default(),
    );

    let comp_lines: String = components["components"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|c| {
                    format!(
                        "- **{}** (`{}`): {}",
                        c["name"].as_str().unwrap_or(""),
                        c["status"].as_str().unwrap_or(""),
                        c["detail"].as_str().unwrap_or("")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();

    let err_lines = if req.console_errors.is_empty() {
        "None captured".to_string()
    } else {
        req.console_errors
            .iter()
            .take(15)
            .map(|e| format!("- `{}`", e))
            .collect::<Vec<_>>()
            .join("\n")
    };

    let report_md = format!(
        "## Issue Description\n{}\n\n## Environment & Context\n- SLAP Version: `v{}` ({}/{})\n- Trigger: `{}`\n- Page: `{}` (Viewport `{}`)\n- User-Agent: `{}`\n- Live State: Home {} - Away {} | Period `{}` Clock `{}` | Replay `{}` | Serial `{}` | Sim `{}` | Protocol `{}`\n- Screenshot Captured: `{}`{}\n\n## Detected Components\n{}\n\n## Latest MP-70 Packet\n- Raw Hex: `{}`\n- Raw ASCII: `{}`\n\n## Browser Console / JS Errors\n{}\n",
        if req.description.trim().is_empty() { "(no description entered)" } else { req.description.trim() },
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        if req.trigger.is_empty() { "manual" } else { &req.trigger },
        req.page_url,
        req.viewport,
        req.user_agent,
        snap.game.home_score,
        snap.game.away_score,
        snap.game.period,
        snap.game.clock,
        snap.replay_active,
        snap.serial_connected,
        snap.simulator_running,
        snap.game.protocol_variant.as_deref().unwrap_or("auto"),
        screenshot_saved,
        screenshot_path
            .as_deref()
            .map(|p| format!(" (saved locally at `{}`; drag screenshot.png into GitHub if opening via browser)", p))
            .unwrap_or_default(),
        comp_lines,
        raw_hex.as_deref().unwrap_or("--"),
        raw_ascii.as_deref().unwrap_or("--"),
        err_lines
    );

    let md_path = report_dir.join("report.md");
    std::fs::write(&md_path, &report_md).map_err(|e| format!("Failed saving report.md: {}", e))?;

    let mut short_body = report_md.clone();
    if short_body.len() > 3600 {
        short_body.truncate(3600);
        short_body.push_str("\n\n*(truncated for URL length; full report saved locally)*");
    }
    let prefill_url = format!(
        "https://github.com/sworrl/SLAP/issues/new?title={}&body={}",
        url_encode(&title),
        url_encode(&short_body)
    );

    if !req.dry_run {
        if let Ok(auth) = Command::new("gh").args(["auth", "status"]).output() {
            if auth.status.success() {
                if let Ok(created) = Command::new("gh")
                    .args([
                        "issue",
                        "create",
                        "--repo",
                        "sworrl/SLAP",
                        "--title",
                        &title,
                        "--body-file",
                        &md_path.display().to_string(),
                    ])
                    .output()
                {
                    if created.status.success() {
                        let url = String::from_utf8_lossy(&created.stdout).trim().to_string();
                        return Ok(json!({
                            "status": "ok",
                            "submitted": true,
                            "method": "gh_cli",
                            "issue_url": url,
                            "prefill_url": prefill_url,
                            "saved_dir": report_dir.display().to_string(),
                            "screenshot_saved": screenshot_saved,
                            "screenshot_path": screenshot_path,
                            "report_markdown": report_md
                        }));
                    }
                }
            }
        }
    }

    Ok(json!({
        "status": "ok",
        "submitted": false,
        "method": "github_web_prefill",
        "prefill_url": prefill_url,
        "saved_dir": report_dir.display().to_string(),
        "screenshot_saved": screenshot_saved,
        "screenshot_path": screenshot_path,
        "report_markdown": report_md
    }))
}

#[derive(Debug, Deserialize)]
pub struct CaptureSubmissionRequest {
    pub manufacturer: String,
    #[serde(default)]
    pub model: String,
    #[serde(default = "default_capture_sport")]
    pub sport: String,
    #[serde(default)]
    pub connection_type: String,
    #[serde(default)]
    pub baud_rate: String,
    #[serde(default)]
    pub serial_framing: String,
    #[serde(default)]
    pub timeline_notes: String,
    #[serde(default)]
    pub contact: String,
    #[serde(default)]
    pub can_test_builds: bool,
    #[serde(default = "default_source_mode")]
    pub source_mode: String,
    pub filename: Option<String>,
    pub capture_base64: Option<String>,
    pub recorded_file_id: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
}

fn default_capture_sport() -> String {
    "Hockey".to_string()
}

fn default_source_mode() -> String {
    "upload".to_string()
}

fn format_hex_dump(bytes: &[u8], max_bytes: usize) -> String {
    use std::fmt::Write;
    let slice = &bytes[..bytes.len().min(max_bytes)];
    if slice.is_empty() {
        return "-- (no bytes) --".to_string();
    }
    let mut out = String::new();
    for (row_idx, chunk) in slice.chunks(16).enumerate() {
        let _ = write!(out, "{:04X}: ", row_idx * 16);
        for i in 0..16 {
            if let Some(b) = chunk.get(i) {
                let _ = write!(out, "{:02X} ", b);
            } else {
                out.push_str("   ");
            }
        }
        out.push('|');
        for &b in chunk {
            let ch = if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' };
            out.push(ch);
        }
        out.push('|');
        out.push('\n');
    }
    if bytes.len() > max_bytes {
        let _ = writeln!(out, "... ({} total bytes truncated to first {})", bytes.len(), max_bytes);
    }
    out
}

fn estimate_delimiter_spacing(bytes: &[u8], delim: u8) -> Option<usize> {
    let mut positions = Vec::new();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == delim {
            positions.push(idx);
            if positions.len() >= 128 {
                break;
            }
        }
    }
    if positions.len() < 2 {
        return None;
    }
    let mut gaps: Vec<usize> = positions
        .windows(2)
        .filter_map(|w| {
            let d = w[1] - w[0];
            if (4..=512).contains(&d) { Some(d) } else { None }
        })
        .collect();
    if gaps.is_empty() {
        return None;
    }
    gaps.sort_unstable();
    Some(gaps[gaps.len() / 2])
}

pub fn analyze_raw_capture(bytes: &[u8]) -> Value {
    let total_bytes = bytes.len();
    if total_bytes == 0 {
        return json!({
            "total_bytes": 0,
            "printable_ascii_pct": 0.0,
            "soh_count": 0,
            "stx_count": 0,
            "etx_count": 0,
            "eot_count": 0,
            "cr_count": 0,
            "lf_count": 0,
            "syn_count": 0,
            "high_bit_count": 0,
            "candidate_frame_len": null,
            "detected_hints": ["No raw bytes attached (support request only)"],
            "hex_preview": "",
            "ascii_preview": ""
        });
    }

    let mut printable = 0usize;
    let mut soh_count = 0usize;
    let mut stx_count = 0usize;
    let mut etx_count = 0usize;
    let mut eot_count = 0usize;
    let mut cr_count = 0usize;
    let mut lf_count = 0usize;
    let mut syn_count = 0usize;
    let mut high_bit_count = 0usize;

    for &b in bytes {
        if b.is_ascii_graphic() || b == b' ' {
            printable += 1;
        }
        match b {
            0x01 => soh_count += 1,
            0x02 => stx_count += 1,
            0x03 => etx_count += 1,
            0x04 => eot_count += 1,
            0x0D => cr_count += 1,
            0x0A => lf_count += 1,
            0x16 => syn_count += 1,
            _ => {}
        }
        if b >= 0x80 {
            high_bit_count += 1;
        }
    }

    let printable_ascii_pct = ((printable as f64 / total_bytes as f64) * 1000.0).round() / 10.0;
    let candidate_frame_len = estimate_delimiter_spacing(bytes, 0x02)
        .or_else(|| estimate_delimiter_spacing(bytes, 0x01))
        .or_else(|| estimate_delimiter_spacing(bytes, 0x0D));

    let mut hints = Vec::new();
    if soh_count > 0 && stx_count > 0 && eot_count > 0 {
        hints.push("SOH/STX/EOT framing (common on Daktronics All Sport RTD)".to_string());
    } else if stx_count > 0 && etx_count > 0 {
        hints.push("STX/ETX framing (Fair-Play / Nevco / standard ASCII serial)".to_string());
    }
    if cr_count >= 2 || lf_count >= 2 {
        hints.push("CR/LF line-delimited ASCII stream".to_string());
    }
    if syn_count >= 2 {
        hints.push("0x16 SYN sync-header framing".to_string());
    }
    if high_bit_count > total_bytes / 10 && high_bit_count >= 2 {
        hints.push("High-bit framing bytes >= 0x80 (common on OES ISC9000 or binary protocol)".to_string());
    }
    if hints.is_empty() {
        if printable_ascii_pct >= 75.0 {
            hints.push("Readable ASCII stream with custom delimiter".to_string());
        } else {
            hints.push("Binary / proprietary framing (check baud rate and framing if garbled)".to_string());
        }
    }

    let ascii_preview: String = bytes
        .iter()
        .take(256)
        .map(|&b| {
            if b.is_ascii_graphic() || b == b' ' {
                b as char
            } else if b == b'\n' || b == b'\r' {
                ' '
            } else {
                '.'
            }
        })
        .collect();

    json!({
        "total_bytes": total_bytes,
        "printable_ascii_pct": printable_ascii_pct,
        "soh_count": soh_count,
        "stx_count": stx_count,
        "etx_count": etx_count,
        "eot_count": eot_count,
        "cr_count": cr_count,
        "lf_count": lf_count,
        "syn_count": syn_count,
        "high_bit_count": high_bit_count,
        "candidate_frame_len": candidate_frame_len,
        "detected_hints": hints,
        "hex_preview": format_hex_dump(bytes, 512),
        "ascii_preview": ascii_preview
    })
}

fn sanitize_slug(s: &str, max_len: usize) -> String {
    let mut out = String::new();
    let mut prev_us = false;
    for ch in s.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_us = false;
        } else if !prev_us && !out.is_empty() {
            out.push('_');
            prev_us = true;
        }
        if out.len() >= max_len {
            break;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() { "scoreboard".to_string() } else { trimmed }
}

fn decode_hex_token_stream(hex_str: &str) -> Vec<u8> {
    hex_str
        .split_whitespace()
        .filter_map(|tok| u8::from_str_radix(tok, 16).ok())
        .collect()
}

pub fn submit_scoreboard_capture(app: &AppState, req: CaptureSubmissionRequest) -> Result<Value, String> {
    let mfr = req.manufacturer.trim();
    if mfr.is_empty() {
        return Err("Manufacturer is required (select Custom / Other if unknown).".to_string());
    }
    let model = req.model.trim();
    let full_name = if model.is_empty() {
        mfr.to_string()
    } else {
        format!("{} {}", mfr, model)
    };

    let source_mode = req.source_mode.trim().to_lowercase();
    let mut orig_name = req.filename.clone().unwrap_or_else(|| "capture.bin".to_string());
    let raw_bytes: Vec<u8> = match source_mode.as_str() {
        "request_only" => Vec::new(),
        "recorded" => {
            let target_path = if let Some(fid) = req.recorded_file_id.as_deref().filter(|s| !s.trim().is_empty()) {
                let safe = Path::new(fid)
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .ok_or_else(|| "Invalid recorded filename".to_string())?;
                user_data_dir().join("logs").join(safe)
            } else {
                let rec = app.recorder.lock().unwrap().status();
                let p = rec.path.ok_or_else(|| "No recorded .bin capture exists yet in this session.".to_string())?;
                PathBuf::from(p)
            };
            orig_name = target_path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "recorded.bin".to_string());
            std::fs::read(&target_path)
                .map_err(|e| format!("Failed reading recorded capture {}: {}", target_path.display(), e))?
        }
        "live_buffer" => {
            let p = app.parser.lock().unwrap();
            if let Some(ref hx) = p.last_raw_hex {
                let bytes = decode_hex_token_stream(hx);
                if bytes.is_empty() {
                    p.last_raw_ascii.clone().unwrap_or_default().into_bytes()
                } else {
                    bytes
                }
            } else if !p.recent_frames.is_empty() {
                p.recent_frames
                    .iter()
                    .map(|f| format!("[{}] {} ({}B) {} {}\n", f.time, f.frame_type, f.length, f.variant.as_deref().unwrap_or(""), f.summary))
                    .collect::<String>()
                    .into_bytes()
            } else {
                return Err("No live serial or replay frames in buffer yet.".to_string());
            }
        }
        _ => {
            if let Some(ref b64) = req.capture_base64 {
                let clean = b64.split_once("base64,").map(|(_, d)| d).unwrap_or(b64.as_str());
                let decoded = decode_base64_str(clean)?;
                if decoded.len() > 4 * 1024 * 1024 {
                    return Err("Capture file exceeds 4 MB limit.".to_string());
                }
                decoded
            } else {
                Vec::new()
            }
        }
    };

    let analysis = analyze_raw_capture(&raw_bytes);
    let stamp = Local::now().format("%Y%m%d_%H%M%S").to_string();
    let slug = sanitize_slug(&full_name, 36);
    let sub_id = format!("{}_{}", stamp, slug);
    let sub_dir = user_data_dir().join("capture_submissions").join(&sub_id);
    std::fs::create_dir_all(&sub_dir).map_err(|e| format!("Failed creating submission dir: {}", e))?;

    let ext = Path::new(&orig_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|e| matches!(e.as_str(), "bin" | "log" | "txt" | "cap" | "zip"))
        .unwrap_or_else(|| "bin".to_string());

    let mut capture_file_path: Option<String> = None;
    if !raw_bytes.is_empty() {
        let cap_path = sub_dir.join(format!("capture.{}", ext));
        std::fs::write(&cap_path, &raw_bytes).map_err(|e| format!("Failed writing capture file: {}", e))?;
        capture_file_path = Some(cap_path.display().to_string());
    }

    let hexdump_text = format_hex_dump(&raw_bytes, 4096);
    let _ = std::fs::write(sub_dir.join("hexdump.txt"), &hexdump_text);

    let ports = list_serial_ports();
    let ports_desc = if ports.is_empty() {
        "None connected".to_string()
    } else {
        ports
            .iter()
            .map(|p| format!("{} ({} {})", p.device, p.description, p.hwid))
            .collect::<Vec<_>>()
            .join(", ")
    };

    let hints_md = analysis["detected_hints"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(|s| format!("- {}", s))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_else(|| "- None".to_string());

    let title = format!("[Scoreboard Support]: {} ({})", full_name, req.sport.trim());
    let submission_md = format!(
        "## Scoreboard Controller Request / Capture Submission\n- **Manufacturer & Model**: `{}`\n- **Sport**: `{}`\n- **Connection**: `{}` | Baud `{}` | Framing `{}`\n- **Capture Source Mode**: `{}` ({} bytes)\n- **SLAP Version**: `v{}` ({}/{})\n- **Detected USB/Serial Ports**: `{}`\n- **Can Beta Test at Rink**: `{}`\n- **Contact / Team Handle**: {}\n\n## Timeline of Scoreboard Changes During Capture\n{}\n\n## Wire Byte Forensics (Auto-Analyzed by SLAP)\n- Total Bytes: `{}` | Printable ASCII: `{}%` | Candidate Frame Length: `{}`\n- Delimiters: SOH `{}` | STX `{}` | ETX `{}` | EOT `{}` | CR `{}` | LF `{}` | SYN `{}` | High-Bit `{}`\n\n### Protocol Hints\n{}\n\n### Hex Preview (First 512B)\n```text\n{}```\n\n{}\n",
        full_name,
        req.sport.trim(),
        if req.connection_type.trim().is_empty() { "Unknown" } else { req.connection_type.trim() },
        if req.baud_rate.trim().is_empty() { "Unknown" } else { req.baud_rate.trim() },
        if req.serial_framing.trim().is_empty() { "8N1" } else { req.serial_framing.trim() },
        source_mode,
        raw_bytes.len(),
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        ports_desc,
        req.can_test_builds,
        if req.contact.trim().is_empty() { "(not provided)" } else { req.contact.trim() },
        if req.timeline_notes.trim().is_empty() { "(no timeline entered)" } else { req.timeline_notes.trim() },
        analysis["total_bytes"].as_u64().unwrap_or(0),
        analysis["printable_ascii_pct"].as_f64().unwrap_or(0.0),
        analysis["candidate_frame_len"].as_u64().map(|v| format!("{}B", v)).unwrap_or_else(|| "--".to_string()),
        analysis["soh_count"].as_u64().unwrap_or(0),
        analysis["stx_count"].as_u64().unwrap_or(0),
        analysis["etx_count"].as_u64().unwrap_or(0),
        analysis["eot_count"].as_u64().unwrap_or(0),
        analysis["cr_count"].as_u64().unwrap_or(0),
        analysis["lf_count"].as_u64().unwrap_or(0),
        analysis["syn_count"].as_u64().unwrap_or(0),
        analysis["high_bit_count"].as_u64().unwrap_or(0),
        hints_md,
        analysis["hex_preview"].as_str().unwrap_or(""),
        capture_file_path
            .as_deref()
            .map(|p| format!("*Local raw capture saved at `{}` (drag and drop into the GitHub issue comment if attaching raw binary bytes).* ", p))
            .unwrap_or_else(|| "*No raw capture file attached (support request).*".to_string()),
    );

    let md_path = sub_dir.join("submission.md");
    std::fs::write(&md_path, &submission_md).map_err(|e| format!("Failed saving submission.md: {}", e))?;

    let mut short_body = submission_md.clone();
    if short_body.len() > 3600 {
        short_body.truncate(3600);
        short_body.push_str("\n\n*(truncated for URL length; full submission saved locally)*");
    }
    let prefill_url = format!(
        "https://github.com/sworrl/SLAP/issues/new?labels=scoreboard-support,enhancement&title={}&body={}",
        url_encode(&title),
        url_encode(&short_body)
    );

    let mut meta = json!({
        "id": sub_id,
        "created_at": Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        "manufacturer": mfr,
        "model": model,
        "full_name": full_name,
        "sport": req.sport.trim(),
        "connection_type": req.connection_type.trim(),
        "baud_rate": req.baud_rate.trim(),
        "serial_framing": req.serial_framing.trim(),
        "source_mode": source_mode,
        "bytes": raw_bytes.len(),
        "capture_file_path": capture_file_path,
        "saved_dir": sub_dir.display().to_string(),
        "issue_url": null,
        "prefill_url": prefill_url,
        "analysis_hints": analysis["detected_hints"],
    });

    let mut submitted = false;
    let mut method = "github_web_prefill".to_string();
    let mut issue_url: Option<String> = None;

    if !req.dry_run {
        if let Ok(auth) = Command::new("gh").args(["auth", "status"]).output() {
            if auth.status.success() {
                if let Ok(created) = Command::new("gh")
                    .args([
                        "issue",
                        "create",
                        "--repo",
                        "sworrl/SLAP",
                        "--label",
                        "scoreboard-support",
                        "--title",
                        &title,
                        "--body-file",
                        &md_path.display().to_string(),
                    ])
                    .output()
                {
                    if created.status.success() {
                        let url = String::from_utf8_lossy(&created.stdout).trim().to_string();
                        submitted = true;
                        method = "gh_cli".to_string();
                        issue_url = Some(url.clone());
                        meta["issue_url"] = Value::String(url);
                    }
                }
            }
        }
    }

    let _ = std::fs::write(
        sub_dir.join("metadata.json"),
        serde_json::to_string_pretty(&meta).unwrap_or_default(),
    );

    Ok(json!({
        "status": "ok",
        "id": sub_id,
        "submitted": submitted,
        "method": method,
        "issue_url": issue_url,
        "prefill_url": prefill_url,
        "saved_dir": sub_dir.display().to_string(),
        "capture_file_path": capture_file_path,
        "analysis": analysis,
        "submission_markdown": submission_md
    }))
}

pub fn list_capture_submissions() -> Vec<Value> {
    let dir = user_data_dir().join("capture_submissions");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    dirs.reverse();
    let mut out = Vec::new();
    for d in dirs.into_iter().take(50) {
        let meta_path = d.join("metadata.json");
        if let Ok(txt) = std::fs::read_to_string(&meta_path) {
            if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                out.push(val);
            }
        }
    }
    out
}
