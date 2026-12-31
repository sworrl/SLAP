use rand::RngCore;
use std::fs::{self, OpenOptions};
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerStatus {
    Stopped,
    Starting,
    Running,
    Unreachable,
}

impl ServerStatus {
    pub fn label(self) -> &'static str {
        match self {
            ServerStatus::Stopped => "STOPPED",
            ServerStatus::Starting => "STARTING",
            ServerStatus::Running => "RUNNING",
            ServerStatus::Unreachable => "UNREACHABLE",
        }
    }
}

pub fn slap_data_root() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| std::env::temp_dir())
        .join("slap")
}

pub fn lan_urls(port: u16) -> Vec<String> {
    let mut urls = vec![format!("http://127.0.0.1:{port}")];
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip();
                if !ip.is_loopback() {
                    urls.push(format!("http://{ip}:{port}/remote"));
                }
            }
        }
    }
    urls
}

pub fn open_app_window(url: &str) {
    #[cfg(windows)]
    {
        let mut candidates: Vec<PathBuf> = vec![
            PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
            PathBuf::from(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
            PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        ];
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let b = PathBuf::from(local);
            candidates.push(b.join(r"Google\Chrome\Application\chrome.exe"));
            candidates.push(b.join(r"Microsoft\Edge\Application\msedge.exe"));
        }
        let app_arg = format!("--app={url}");
        for bin in candidates {
            if bin.is_file() {
                if Command::new(&bin)
                    .args([app_arg.as_str(), "--window-size=1380,880"])
                    .spawn()
                    .is_ok()
                {
                    return;
                }
            }
        }
        let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

struct OwnedProcess {
    child: Child,
    port: u16,
    shutdown_token: String,
    started_at: Instant,
}

#[derive(Clone)]
pub struct ServerManager {
    inner: Arc<Mutex<Option<OwnedProcess>>>,
}

impl ServerManager {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(None)),
        }
    }

    pub fn owns_process(&self) -> bool {
        let mut guard = self.inner.lock().unwrap();
        if let Some(proc) = guard.as_mut() {
            match proc.child.try_wait() {
                Ok(None) => return true,
                _ => {
                    *guard = None;
                    return false;
                }
            }
        }
        false
    }

    pub fn start(&self, server_exe: &Path, port: u16, simulate: bool) -> Result<String, String> {
        if self.owns_process() {
            return Ok(format!("SLAP Server already running on port {port}"));
        }
        if check_health(port) {
            return Ok(format!("SLAP Server already reachable on port {port}"));
        }
        if !server_exe.exists() {
            return Err(format!("slap.exe not found at {}", server_exe.display()));
        }

        let log_dir = slap_data_root().join("logs");
        fs::create_dir_all(&log_dir).map_err(|e| format!("create logs dir: {e}"))?;
        let log_path = log_dir.join("server.log");
        let stdout_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|e| format!("open server.log: {e}"))?;
        let stderr_file = stdout_file
            .try_clone()
            .map_err(|e| format!("clone server.log: {e}"))?;

        let mut tok_bytes = [0u8; 24];
        rand::thread_rng().fill_bytes(&mut tok_bytes);
        let shutdown_token = hex::encode(tok_bytes);

        let port_str = port.to_string();
        let mut cmd = Command::new(server_exe);
        cmd.args(["--no-caspar", "--no-tray", "--no-open", "--port", &port_str]);
        if simulate {
            cmd.arg("--simulate");
        }
        cmd.env("SLAP_SHUTDOWN_TOKEN", &shutdown_token)
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file));

        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("spawn {}: {e}", server_exe.display()))?;

        *self.inner.lock().unwrap() = Some(OwnedProcess {
            child,
            port,
            shutdown_token,
            started_at: Instant::now(),
        });

        Ok(if simulate {
            format!("Starting SLAP Simulator on port {port}...")
        } else {
            format!("Starting SLAP Server on port {port}...")
        })
    }

    pub fn stop(&self) -> Result<String, String> {
        let proc_opt = self.inner.lock().unwrap().take();
        let Some(mut proc) = proc_opt else {
            return Ok("SLAP Server is not owned by launcher".into());
        };

        let url = format!("http://127.0.0.1:{}/api/system/shutdown", proc.port);
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(2))
            .build();
        let _ = agent
            .post(&url)
            .set("X-Slap-Shutdown-Token", &proc.shutdown_token)
            .call();

        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            match proc.child.try_wait() {
                Ok(Some(_)) => return Ok("SLAP Server stopped cleanly".into()),
                Ok(None) => std::thread::sleep(Duration::from_millis(150)),
                Err(_) => break,
            }
        }

        let _ = proc.child.kill();
        let _ = proc.child.wait();
        Ok("SLAP Server stopped (forced after timeout)".into())
    }

    pub fn poll_status(&self, port: u16) -> ServerStatus {
        if check_health(port) {
            return ServerStatus::Running;
        }
        let guard = self.inner.lock().unwrap();
        if let Some(proc) = guard.as_ref() {
            if proc.started_at.elapsed() < Duration::from_secs(15) {
                return ServerStatus::Starting;
            }
            return ServerStatus::Unreachable;
        }
        ServerStatus::Stopped
    }
}

pub fn check_health(port: u16) -> bool {
    let url = format!("http://127.0.0.1:{port}/api/system/status");
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_millis(900))
        .build();
    match agent.get(&url).call() {
        Ok(resp) => resp.status() == 200,
        Err(_) => false,
    }
}

pub fn stop_any_running_slap_exe() {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/IM", "slap.exe", "/F"]);
        cmd.creation_flags(CREATE_NO_WINDOW);
        let _ = cmd.output();
        std::thread::sleep(Duration::from_millis(450));
    }
}
