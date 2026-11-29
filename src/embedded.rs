use include_dir::{include_dir, Dir};
use std::path::{Path, PathBuf};

pub static WEB_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/web");
pub static CONFIG_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/config");
pub static FIXTURES_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/tests/fixtures");
pub static PROTOCOL_NOTES_MD: &str = include_str!("../docs/PROTOCOL_NOTES.md");
pub static SUPPORTED_SCOREBOARDS_MD: &str = include_str!("../docs/SUPPORTED_SCOREBOARDS.md");

pub fn user_data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("slap")
}

/// Find the effective root directory containing `web/index.html` (CWD, exe dir, or ancestors),
/// falling back to `%LOCALAPPDATA%\slap` for standalone single-EXE runs.
pub fn resolve_root_dir() -> PathBuf {
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("web").join("index.html").is_file() {
            return cwd;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join("web").join("index.html").is_file() {
                return dir.to_path_buf();
            }
            if let Some(p2) = dir.parent().and_then(|p| p.parent()) {
                if p2.join("web").join("index.html").is_file() {
                    return p2.to_path_buf();
                }
            }
        }
    }
    let data = user_data_dir();
    let _ = std::fs::create_dir_all(&data);
    data
}

pub fn writable_data_dir(root_dir: &Path) -> PathBuf {
    if root_dir.join("web").join("index.html").is_file() {
        root_dir.to_path_buf()
    } else {
        user_data_dir()
    }
}

pub fn mime_for_path(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "md" | "txt" | "log" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn sanitize_rel_path(rel: &str) -> Option<String> {
    let clean = rel.trim_start_matches(['/', '\\']).replace('\\', "/");
    if clean.is_empty() || clean.split('/').any(|seg| seg == ".." || seg.is_empty()) {
        return None;
    }
    Some(clean)
}

pub fn read_web_asset(root_dir: &Path, rel_path: &str) -> Option<(Vec<u8>, &'static str)> {
    let clean = sanitize_rel_path(rel_path)?;
    let disk = root_dir.join("web").join(&clean);
    if disk.is_file() {
        if let Ok(bytes) = std::fs::read(&disk) {
            return Some((bytes, mime_for_path(&clean)));
        }
    }
    if let Some(name) = clean.strip_prefix("logos/") {
        let user_logo = user_data_dir().join("logos").join(name);
        if user_logo.is_file() {
            if let Ok(bytes) = std::fs::read(&user_logo) {
                return Some((bytes, mime_for_path(&clean)));
            }
        }
    }
    if let Some(f) = WEB_DIR.get_file(&clean) {
        return Some((f.contents().to_vec(), mime_for_path(&clean)));
    }
    None
}

pub fn read_config_str(root_dir: &Path, rel_path: &str) -> Option<String> {
    let clean = sanitize_rel_path(rel_path)?;
    let disk = root_dir.join("config").join(&clean);
    if disk.is_file() {
        if let Ok(s) = std::fs::read_to_string(&disk) {
            return Some(s);
        }
    }
    if let Some(f) = CONFIG_DIR.get_file(&clean) {
        return f.contents_utf8().map(|s| s.to_string());
    }
    None
}

pub fn list_embedded_logos() -> Vec<String> {
    let mut out = Vec::new();
    if let Some(dir) = WEB_DIR.get_dir("logos") {
        for f in dir.files() {
            if let Some(name) = f.path().file_name().and_then(|n| n.to_str()) {
                out.push(name.to_string());
            }
        }
    }
    out
}

pub fn list_embedded_playtests() -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(dir) = CONFIG_DIR.get_dir("playtests") {
        for f in dir.files() {
            if f.path().extension().and_then(|e| e.to_str()) == Some("json") {
                if let (Some(name), Some(txt)) = (
                    f.path().file_name().and_then(|n| n.to_str()),
                    f.contents_utf8(),
                ) {
                    out.push((name.to_string(), txt.to_string()));
                }
            }
        }
    }
    out
}

pub fn get_embedded_playtest_str(id: &str) -> Option<String> {
    let key = format!("playtests/{}.json", id);
    CONFIG_DIR
        .get_file(&key)
        .and_then(|f| f.contents_utf8().map(|s| s.to_string()))
}

pub fn list_embedded_fixtures() -> Vec<(String, usize)> {
    let mut out = Vec::new();
    for f in FIXTURES_DIR.files() {
        if let Some(name) = f.path().file_name().and_then(|n| n.to_str()) {
            out.push((name.to_string(), f.contents().len()));
        }
    }
    out
}

pub fn get_embedded_fixture_bytes(name: &str) -> Option<&'static [u8]> {
    let clean = Path::new(name).file_name()?.to_str()?;
    FIXTURES_DIR.get_file(clean).map(|f| f.contents())
}
