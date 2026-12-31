use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const SLAP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_GITHUB_FEED_URL: &str =
    "https://github.com/sworrl/SLAP/releases/latest/download/releases.json";
pub const GITHUB_API_LATEST_URL: &str =
    "https://api.github.com/repos/sworrl/SLAP/releases/latest";
pub const GITHUB_REPO_URL: &str = "https://github.com/sworrl/SLAP";
pub const GITHUB_RELEASES_URL: &str = "https://github.com/sworrl/SLAP/releases";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentAsset {
    pub id: String,
    pub display_name: String,
    pub exe_name: String,
    pub version: String,
    pub tag: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub thumbprint: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LauncherFeed {
    pub version: String,
    pub tag: String,
    pub channel: String,
    #[serde(default)]
    pub published_at: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub components: Vec<ComponentAsset>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledComponentRecord {
    pub version: String,
    pub sha256: String,
    pub updated_at: String,
}

fn default_true() -> bool {
    true
}

fn default_port() -> u16 {
    8080
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LauncherInstalledState {
    pub install_dir: String,
    pub feed_url: String,
    pub channel: String,
    #[serde(default)]
    pub etag: String,
    #[serde(default)]
    pub last_check: String,
    #[serde(default = "default_true")]
    pub autostart_server: bool,
    #[serde(default)]
    pub start_with_windows: bool,
    #[serde(default = "default_true")]
    pub auto_check: bool,
    #[serde(default = "default_port")]
    pub server_port: u16,
    #[serde(default)]
    pub components: BTreeMap<String, InstalledComponentRecord>,
}

impl Default for LauncherInstalledState {
    fn default() -> Self {
        let install_dir = default_install_dir().to_string_lossy().into_owned();
        let mut components = BTreeMap::new();
        for (id, exe) in [
            ("slap-server", "slap.exe"),
            ("slap-launcher", "slap-launcher.exe"),
        ] {
            let p = Path::new(&install_dir).join(exe);
            let sha = sha256_file(&p).unwrap_or_default();
            let ver = probe_binary_version(&p)
                .unwrap_or_else(|| if p.exists() || id == "slap-launcher" { SLAP_VERSION.to_string() } else { "0.0.0".to_string() });
            components.insert(
                id.into(),
                InstalledComponentRecord {
                    version: ver,
                    sha256: sha,
                    updated_at: Utc::now().to_rfc3339(),
                },
            );
        }
        Self {
            install_dir,
            feed_url: DEFAULT_GITHUB_FEED_URL.to_string(),
            channel: "stable".into(),
            etag: String::new(),
            last_check: String::new(),
            autostart_server: true,
            start_with_windows: false,
            auto_check: true,
            server_port: default_port(),
            components,
        }
    }
}

pub fn default_install_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                if dir.join("slap.exe").exists() {
                    return dir.to_path_buf();
                }
            }
        }
        let local = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| r"C:\SLAP".into());
        PathBuf::from(local).join("Programs").join("SLAP")
    }
    #[cfg(not(windows))]
    {
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("slap-bin")
    }
}

pub fn launcher_data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| std::env::temp_dir())
        .join("slap")
        .join("launcher")
}

pub fn load_installed_state(
    override_install: Option<&Path>,
    override_feed: Option<&str>,
) -> LauncherInstalledState {
    let p = launcher_data_dir().join("installed.json");
    let mut state = fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str::<LauncherInstalledState>(&s).ok())
        .unwrap_or_default();

    if let Some(dir) = override_install {
        state.install_dir = dir.to_string_lossy().into_owned();
    }
    if let Some(feed) = override_feed {
        state.feed_url = feed.to_string();
    }
    if state.feed_url.trim().is_empty() {
        state.feed_url = DEFAULT_GITHUB_FEED_URL.to_string();
    }
    state
}

pub fn save_installed_state(state: &LauncherInstalledState) -> Result<(), String> {
    let root = launcher_data_dir();
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    fs::write(root.join("installed.json"), json).map_err(|e| e.to_string())
}

pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let parse_parts = |s: &str| -> Vec<u64> {
        s.trim()
            .trim_start_matches(['v', 'V'])
            .split(['.', '-', '+'])
            .filter_map(|p| p.parse::<u64>().ok())
            .collect()
    };
    let pa = parse_parts(a);
    let pb = parse_parts(b);
    let len = pa.len().max(pb.len());
    for i in 0..len {
        let va = pa.get(i).copied().unwrap_or(0);
        let vb = pb.get(i).copied().unwrap_or(0);
        match va.cmp(&vb) {
            Ordering::Equal => continue,
            other => return other,
        }
    }
    Ordering::Equal
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn probe_binary_version(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let mut cmd = Command::new(path);
    cmd.arg("--version");
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let txt = String::from_utf8_lossy(&out.stdout);
    let tok = txt
        .split_whitespace()
        .find(|t| t.chars().any(|c| c.is_ascii_digit()) && t.contains('.'))?;
    Some(tok.trim_start_matches(['v', 'V']).trim().to_string())
}

pub fn detect_installed_version(
    state: &LauncherInstalledState,
    comp_id: &str,
    exe_name: &str,
    remote: Option<&ComponentAsset>,
) -> String {
    if comp_id == "slap-launcher" {
        if let Ok(cur) = std::env::current_exe() {
            let target = PathBuf::from(&state.install_dir).join(exe_name);
            if target.exists() && target != cur {
                if let Some(v) = probe_binary_version(&target) {
                    return v;
                }
            }
        }
        return SLAP_VERSION.to_string();
    }

    let mut candidates = vec![PathBuf::from(&state.install_dir).join(exe_name)];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sib = dir.join(exe_name);
            if sib != candidates[0] {
                candidates.push(sib);
            }
        }
    }

    for cand in candidates {
        if cand.exists() {
            if let Some(ver) = probe_binary_version(&cand) {
                return ver;
            }
            if let Some(r) = remote {
                if let Ok(sha) = sha256_file(&cand) {
                    if !r.sha256.trim().is_empty() && sha.eq_ignore_ascii_case(r.sha256.trim()) {
                        return r.version.clone();
                    }
                }
            }
            if let Some(rec) = state.components.get(comp_id) {
                if !rec.version.trim().is_empty() && rec.version != "0.0.0" {
                    return rec.version.clone();
                }
            }
            return SLAP_VERSION.to_string();
        }
    }

    "Not Installed".to_string()
}

fn run_hidden_powershell(script: &str) -> Result<String, String> {
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        return Err(if stderr.is_empty() {
            format!("Exit {}", out.status)
        } else {
            stderr
        });
    }
    Ok(stdout)
}

fn download_url_to_string(url: &str) -> Result<String, String> {
    #[cfg(windows)]
    {
        let u_esc = url.replace('\'', "''");
        run_hidden_powershell(&format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
             [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
             $wc = New-Object System.Net.WebClient; \
             $wc.Encoding = [System.Text.Encoding]::UTF8; \
             $wc.Headers.Add('User-Agent', 'SLAP-Launcher/3'); \
             $wc.DownloadString('{u_esc}')"
        ))
    }
    #[cfg(not(windows))]
    {
        let out = Command::new("curl")
            .args(["-fsSL", "-H", "User-Agent: SLAP-Launcher/3", url])
            .output()
            .map_err(|e| format!("curl failed: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }
}

fn download_url_to_file(url: &str, dest: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        let s_esc = url.replace('\'', "''");
        let d_esc = dest.to_string_lossy().replace('\'', "''");
        run_hidden_powershell(&format!(
            "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
             $wc = New-Object System.Net.WebClient; \
             $wc.Headers.Add('User-Agent', 'SLAP-Launcher/3'); \
             $wc.DownloadFile('{s_esc}', '{d_esc}')"
        ))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let out = Command::new("curl")
            .args([
                "-fsSL",
                "-H",
                "User-Agent: SLAP-Launcher/3",
                "-o",
                &dest.to_string_lossy(),
                url,
            ])
            .output()
            .map_err(|e| format!("curl failed: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(())
    }
}

fn parse_sha256sums_for_asset(sums_text: &str, asset_name: &str) -> Option<String> {
    let target = asset_name.trim().to_ascii_lowercase();
    for line in sums_text.lines() {
        let mut parts = line.trim().split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(file) = parts.next() else { continue };
        let clean_file = file.trim_start_matches('*').trim().to_ascii_lowercase();
        if (clean_file == target || clean_file.ends_with(&format!("/{target}")))
            && hash.len() == 64
            && hash.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn parse_github_release_fallback(raw: &str) -> Result<LauncherFeed, String> {
    let v: serde_json::Value = serde_json::from_str(raw).map_err(|e| format!("JSON: {e}"))?;
    let tag = v
        .get("tag_name")
        .and_then(|x| x.as_str())
        .ok_or_else(|| "Missing tag_name in GitHub API response".to_string())?;
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    let published_at = v
        .get("published_at")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let notes = v
        .get("body")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let channel = if v
        .get("prerelease")
        .and_then(|x| x.as_bool())
        .unwrap_or(false)
    {
        "nightly".to_string()
    } else {
        "stable".to_string()
    };

    let assets = v
        .get("assets")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();

    let sums_text = assets
        .iter()
        .find(|a| {
            a.get("name")
                .and_then(|x| x.as_str())
                .map(|n| n.eq_ignore_ascii_case("SHA256SUMS.txt"))
                .unwrap_or(false)
        })
        .and_then(|a| a.get("browser_download_url").and_then(|x| x.as_str()))
        .and_then(|u| download_url_to_string(u).ok())
        .unwrap_or_default();

    let mut components = Vec::new();
    for a in assets {
        let name = a.get("name").and_then(|x| x.as_str()).unwrap_or("");
        let (id, display) = match name {
            "slap.exe" => ("slap-server", "SLAP Server"),
            "slap-launcher.exe" => ("slap-launcher", "SLAP Launcher"),
            _ => continue,
        };
        let url = a
            .get("browser_download_url")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let size = a.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
        let mut sha256 = a
            .get("digest")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim_start_matches("sha256:")
            .to_string();
        if sha256.is_empty() {
            if let Some(h) = parse_sha256sums_for_asset(&sums_text, name) {
                sha256 = h;
            }
        }
        components.push(ComponentAsset {
            id: id.into(),
            display_name: display.into(),
            exe_name: name.into(),
            version: version.clone(),
            tag: tag.into(),
            url,
            sha256,
            thumbprint: String::new(),
            size,
            notes: notes.lines().next().unwrap_or("").to_string(),
        });
    }

    Ok(LauncherFeed {
        version,
        tag: tag.into(),
        channel,
        published_at,
        notes,
        components,
    })
}

pub fn fetch_feed(feed_url_or_path: &str) -> Result<LauncherFeed, String> {
    let trimmed = feed_url_or_path.trim();
    if trimmed.is_empty() {
        return Err("No feed URL or local releases.json path configured".into());
    }

    let raw = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        match download_url_to_string(trimmed) {
            Ok(s) => s,
            Err(e) => {
                // Automatic fallback to GitHub Releases API when releases.json is missing
                if trimmed == DEFAULT_GITHUB_FEED_URL {
                    let api_raw = download_url_to_string(GITHUB_API_LATEST_URL)
                        .map_err(|e2| format!("releases.json failed ({e}); API fallback failed ({e2})"))?;
                    let feed = parse_github_release_fallback(&api_raw)?;
                    let cache_dir = launcher_data_dir();
                    let _ = fs::create_dir_all(&cache_dir);
                    if let Ok(pretty) = serde_json::to_string_pretty(&feed) {
                        let _ = fs::write(cache_dir.join("releases.json"), pretty);
                    }
                    return Ok(feed);
                }
                return Err(e);
            }
        }
    } else {
        fs::read_to_string(trimmed).map_err(|e| format!("read {trimmed}: {e}"))?
    };

    let clean = raw.trim_start_matches('\u{feff}');
    let feed = if clean.contains("\"tag_name\"") && !clean.contains("\"components\"") {
        parse_github_release_fallback(clean)?
    } else {
        serde_json::from_str::<LauncherFeed>(clean).map_err(|e| format!("parse feed: {e}"))?
    };

    let cache_dir = launcher_data_dir();
    let _ = fs::create_dir_all(&cache_dir);
    let _ = fs::write(cache_dir.join("releases.json"), clean);
    Ok(feed)
}

pub fn resolve_asset_source(feed_url_or_path: &str, asset_url: &str) -> String {
    if asset_url.starts_with("http://")
        || asset_url.starts_with("https://")
        || Path::new(asset_url).is_absolute()
    {
        return asset_url.to_string();
    }
    if feed_url_or_path.starts_with("http://") || feed_url_or_path.starts_with("https://") {
        if let Some((base, _)) = feed_url_or_path.rsplit_once('/') {
            return format!("{base}/{}", asset_url.trim_start_matches('/'));
        }
    }
    if let Some(parent) = Path::new(feed_url_or_path).parent() {
        return parent.join(asset_url).to_string_lossy().into_owned();
    }
    asset_url.to_string()
}

pub fn verify_staged_binary(
    path: &Path,
    expected_sha256: &str,
    expected_thumbprint: &str,
) -> Result<(), String> {
    let actual_sha = sha256_file(path)?;
    if !expected_sha256.trim().is_empty()
        && !actual_sha.eq_ignore_ascii_case(expected_sha256.trim())
    {
        return Err(format!(
            "SHA-256 mismatch on {}: expected {}, got {}",
            path.display(),
            expected_sha256,
            actual_sha
        ));
    }

    #[cfg(windows)]
    {
        let pin = expected_thumbprint.trim();
        if !pin.is_empty() {
            let p_esc = path.to_string_lossy().replace('\'', "''");
            let sig_out = run_hidden_powershell(&format!(
                "$s = Get-AuthenticodeSignature -FilePath '{p_esc}'; \"$($s.Status)|$($s.SignerCertificate.Thumbprint)\""
            ))?;
            let (status, thumb) = sig_out.split_once('|').unwrap_or((sig_out.as_str(), ""));
            if status.trim() != "Valid" {
                return Err(format!("Authenticode status={} for {}", status.trim(), path.display()));
            }
            if !thumb.trim().eq_ignore_ascii_case(pin) {
                return Err(format!("Thumbprint mismatch: got {}, expected {}", thumb.trim(), pin));
            }
        }
    }
    #[cfg(not(windows))]
    let _ = expected_thumbprint;

    Ok(())
}

pub fn download_and_verify_component(
    feed_url_or_path: &str,
    comp: &ComponentAsset,
) -> Result<PathBuf, String> {
    let dl_dir = launcher_data_dir().join("downloads").join(&comp.version);
    fs::create_dir_all(&dl_dir).map_err(|e| e.to_string())?;
    let staged = dl_dir.join(&comp.exe_name);
    let src = resolve_asset_source(feed_url_or_path, &comp.url);

    if src.starts_with("http://") || src.starts_with("https://") {
        download_url_to_file(&src, &staged)?;
    } else {
        fs::copy(&src, &staged).map_err(|e| format!("copy {src}: {e}"))?;
    }

    verify_staged_binary(&staged, &comp.sha256, &comp.thumbprint)?;
    Ok(staged)
}

#[derive(Debug, Clone)]
pub struct ApplyOutcome {
    pub message: String,
    pub self_update_pending: bool,
}

pub fn apply_component_update_with_persist(
    state: &mut LauncherInstalledState,
    comp: &ComponentAsset,
    staged: &Path,
    persist: bool,
    relaunch_after_self_update: bool,
) -> Result<ApplyOutcome, String> {
    let install_dir = PathBuf::from(&state.install_dir);
    fs::create_dir_all(&install_dir).map_err(|e| e.to_string())?;
    let target = install_dir.join(&comp.exe_name);

    // Self-update while slap-launcher.exe may be running from target path
    if comp.id == "slap-launcher" && persist {
        let cur_exe = std::env::current_exe().unwrap_or_else(|_| target.clone());
        let same_path = cur_exe
            .file_name()
            .zip(target.file_name())
            .map(|(a, b)| a.eq_ignore_ascii_case(b))
            .unwrap_or(false)
            && cur_exe
                .canonicalize()
                .ok()
                .zip(target.canonicalize().ok())
                .map(|(a, b)| a == b)
                .unwrap_or(false);

        let helper_dir = launcher_data_dir().join("launcher-update-helper");
        fs::create_dir_all(&helper_dir).map_err(|e| e.to_string())?;
        let helper_exe = helper_dir.join("slap-launcher.exe");
        let _ = fs::copy(&cur_exe, &helper_exe).or_else(|_| fs::copy(staged, &helper_exe));

        let done_marker = launcher_data_dir().join("self-update-done.txt");
        let _ = fs::remove_file(&done_marker);

        state.components.insert(
            comp.id.clone(),
            InstalledComponentRecord {
                version: comp.version.clone(),
                sha256: comp.sha256.clone(),
                updated_at: Utc::now().to_rfc3339(),
            },
        );
        let _ = save_installed_state(state);

        if same_path || fs::copy(staged, &target).is_err() {
            let pid = std::process::id();
            let mut cmd = Command::new(&helper_exe);
            cmd.args([
                "--apply-self-update",
                "--parent-pid",
                &pid.to_string(),
                "--src",
                &staged.to_string_lossy(),
                "--target",
                &target.to_string_lossy(),
                "--sha256",
                &comp.sha256,
            ]);
            if relaunch_after_self_update {
                cmd.arg("--relaunch");
            }
            #[cfg(windows)]
            {
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            cmd.spawn()
                .map_err(|e| format!("spawn launcher helper: {e}"))?;
            return Ok(ApplyOutcome {
                message: format!(
                    "Staged {} v{} via self-update helper (swapping on exit)",
                    comp.display_name, comp.version
                ),
                self_update_pending: true,
            });
        }

        // Verify overwritten launcher binary cleanly when not running from same path
        verify_staged_binary(&target, &comp.sha256, &comp.thumbprint)?;
        let _ = fs::write(&done_marker, "ok\n");
        return Ok(ApplyOutcome {
            message: format!("Updated {} -> v{} (SHA-256 verified)", comp.display_name, comp.version),
            self_update_pending: false,
        });
    }

    if target.exists() {
        let bak = target.with_extension("exe.bak");
        let _ = fs::copy(&target, &bak);
    }

    // Retry copy briefly in case a freshly-stopped slap.exe releases file lock after 100-500ms
    let mut last_err = String::new();
    let mut copied = false;
    for _ in 0..12 {
        match fs::copy(staged, &target) {
            Ok(_) => {
                copied = true;
                break;
            }
            Err(e) => {
                last_err = e.to_string();
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
    if !copied {
        return Err(format!("replace {}: {}", target.display(), last_err));
    }

    verify_staged_binary(&target, &comp.sha256, &comp.thumbprint)?;

    state.components.insert(
        comp.id.clone(),
        InstalledComponentRecord {
            version: comp.version.clone(),
            sha256: comp.sha256.clone(),
            updated_at: Utc::now().to_rfc3339(),
        },
    );
    if persist {
        save_installed_state(state)?;
    }
    Ok(ApplyOutcome {
        message: format!("Updated {} -> v{} (SHA-256 verified)", comp.display_name, comp.version),
        self_update_pending: false,
    })
}

pub fn maybe_run_self_update_helper(args: &[String]) -> Option<i32> {
    if !args.iter().any(|a| a == "--apply-self-update") {
        return None;
    }
    let mut parent_pid: u32 = 0;
    let mut src: Option<PathBuf> = None;
    let mut target: Option<PathBuf> = None;
    let mut expected_sha = String::new();
    let mut relaunch = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--parent-pid" if i + 1 < args.len() => {
                parent_pid = args[i + 1].parse().unwrap_or(0);
                i += 2;
            }
            "--src" if i + 1 < args.len() => {
                src = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--target" if i + 1 < args.len() => {
                target = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--sha256" if i + 1 < args.len() => {
                expected_sha = args[i + 1].clone();
                i += 2;
            }
            "--relaunch" => {
                relaunch = true;
                i += 1;
            }
            _ => i += 1,
        }
    }

    if parent_pid > 0 {
        for _ in 0..80 {
            let up = run_hidden_powershell(&format!(
                "if (Get-Process -Id {parent_pid} -ErrorAction SilentlyContinue) {{ 'UP' }}"
            ))
            .map(|s| s.contains("UP"))
            .unwrap_or(false);
            if !up {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    let done_marker = launcher_data_dir().join("self-update-done.txt");
    if let (Some(s), Some(t)) = (src, target) {
        if let Some(p) = t.parent() {
            let _ = fs::create_dir_all(p);
        }
        let bak = t.with_extension("exe.bak");
        let _ = fs::copy(&t, &bak);

        let mut ok = false;
        let mut last_err = String::new();
        for _ in 0..30 {
            match fs::copy(&s, &t) {
                Ok(_) => {
                    if expected_sha.is_empty() || verify_staged_binary(&t, &expected_sha, "").is_ok() {
                        ok = true;
                        break;
                    } else {
                        last_err = "SHA-256 verification failed after swap".into();
                        break;
                    }
                }
                Err(e) => {
                    last_err = e.to_string();
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        }
        if ok {
            let _ = fs::write(&done_marker, "ok\n");
            if relaunch {
                let _ = Command::new(&t).arg("--tray").spawn();
            }
            return Some(0);
        } else {
            let _ = fs::write(&done_marker, format!("error: {last_err}\n"));
            return Some(1);
        }
    }
    let _ = fs::write(&done_marker, "error: missing src/target\n");
    Some(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_feed_sha256_and_tamper_rejection() {
        let dir = tempfile::tempdir().unwrap();
        let feed_dir = dir.path().join("feed");
        let install_dir = dir.path().join("install");
        fs::create_dir_all(&feed_dir).unwrap();
        fs::create_dir_all(&install_dir).unwrap();

        let srv = feed_dir.join("slap.exe");
        let lnch = feed_dir.join("slap-launcher.exe");
        fs::write(&srv, b"slap-server-v3.4.1").unwrap();
        fs::write(&lnch, b"slap-launcher-v3.4.1").unwrap();

        let good_feed = LauncherFeed {
            version: "3.4.1".into(),
            tag: "v3.4.1".into(),
            channel: "stable".into(),
            published_at: "2026-12-30T20:00:00Z".into(),
            notes: "Test feed".into(),
            components: vec![
                ComponentAsset {
                    id: "slap-server".into(),
                    display_name: "SLAP Server".into(),
                    exe_name: "slap.exe".into(),
                    version: "3.4.1".into(),
                    tag: "v3.4.1".into(),
                    url: "slap.exe".into(),
                    sha256: sha256_file(&srv).unwrap(),
                    thumbprint: String::new(),
                    size: 18,
                    notes: "server".into(),
                },
                ComponentAsset {
                    id: "slap-launcher".into(),
                    display_name: "SLAP Launcher".into(),
                    exe_name: "slap-launcher.exe".into(),
                    version: "3.4.1".into(),
                    tag: "v3.4.1".into(),
                    url: "slap-launcher.exe".into(),
                    sha256: sha256_file(&lnch).unwrap(),
                    thumbprint: String::new(),
                    size: 20,
                    notes: "launcher".into(),
                },
            ],
        };
        let feed_path = feed_dir.join("releases.json");
        fs::write(&feed_path, serde_json::to_string_pretty(&good_feed).unwrap()).unwrap();

        let loaded = fetch_feed(&feed_path.to_string_lossy()).unwrap();
        assert_eq!(loaded.components.len(), 2);
        assert_eq!(compare_versions("3.4.1", "3.4.0"), Ordering::Greater);
        assert_eq!(compare_versions("v3.10.0", "3.9.9"), Ordering::Greater);

        let mut state = LauncherInstalledState {
            install_dir: install_dir.to_string_lossy().into_owned(),
            feed_url: feed_path.to_string_lossy().into_owned(),
            ..Default::default()
        };
        for c in &loaded.components {
            let staged = download_and_verify_component(&feed_path.to_string_lossy(), c).unwrap();
            let outcome = apply_component_update_with_persist(&mut state, c, &staged, false, false).unwrap();
            assert!(!outcome.self_update_pending);
            assert_eq!(sha256_file(&install_dir.join(&c.exe_name)).unwrap(), c.sha256);
        }

        // Tampered hash must fail closed
        let mut bad = good_feed.components[0].clone();
        bad.sha256 = "0".repeat(64);
        let err = download_and_verify_component(&feed_path.to_string_lossy(), &bad).unwrap_err();
        assert!(err.contains("SHA-256 mismatch"), "unexpected error: {err}");
    }
}
