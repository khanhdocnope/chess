//! Cấu hình lúc chạy, đọc từ biến môi trường `CHESSAI_*` và tệp `.env` (giống pydantic-settings bản Python).

use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Settings {
    pub app_name: String,
    pub app_version: String,
    pub update_check_enabled: bool,
    pub update_repo: String,
    pub update_check_timeout_sec: f64,
    pub host: String,
    pub port: u16,
    pub log_level: String,
    pub stockfish_path: Option<PathBuf>,
    pub stockfish_threads: u32,
    pub stockfish_hash_mb: u32,
    pub default_movetime_ms: u64,
    pub default_multipv: u32,
    pub stable_frames: u32,
    pub stable_threshold: f64,
    pub min_recognition_confidence: f64,
    pub calibration_path: PathBuf,
}

/// Thư mục cài đặt/dữ liệu (cạnh file chạy, `LOCALAPPDATA\ChessAI` trên Windows).
pub fn project_dir() -> PathBuf {
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn app_data_dir() -> PathBuf {
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("ChessAI");
    }
    if let Some(home) = env::var_os("HOME") {
        return PathBuf::from(home).join(".chessai");
    }
    PathBuf::from(".chessai")
}

/// Thư mục Stockfish do app tự tải (có thể xoá bằng nút "Xóa Stockfish").
pub fn managed_stockfish_dir() -> PathBuf {
    app_data_dir().join("stockfish")
}

fn parse_env_file(path: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Ok(text) = std::fs::read_to_string(path) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                out.insert(k.trim().to_string(), v.trim().trim_matches('"').to_string());
            }
        }
    }
    out
}

impl Settings {
    pub fn load() -> Self {
        let mut file_vars = parse_env_file(&PathBuf::from(".env"));
        for (k, v) in parse_env_file(&project_dir().join(".env")) {
            file_vars.entry(k).or_insert(v);
        }
        let get = |name: &str| -> Option<String> {
            let key = format!("CHESSAI_{name}");
            env::var(&key).ok().or_else(|| file_vars.get(&key).cloned())
        };
        let num = |name: &str, default: f64, lo: f64, hi: f64| -> f64 {
            get(name)
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(default)
                .clamp(lo, hi)
        };
        let boolean = |name: &str, default: bool| -> bool {
            get(name)
                .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
                .unwrap_or(default)
        };
        Settings {
            app_name: "ChessAI".into(),
            app_version: crate::VERSION.into(),
            update_check_enabled: boolean("UPDATE_CHECK_ENABLED", true),
            update_repo: get("UPDATE_REPO").unwrap_or_else(|| "duckconvitt/duckchess".into()),
            update_check_timeout_sec: num("UPDATE_CHECK_TIMEOUT_SEC", 6.0, 1.0, 30.0),
            host: get("HOST").unwrap_or_else(|| "127.0.0.1".into()),
            port: num("PORT", 8000.0, 1.0, 65535.0) as u16,
            log_level: get("LOG_LEVEL").unwrap_or_else(|| "INFO".into()),
            stockfish_path: get("STOCKFISH_PATH").map(PathBuf::from),
            stockfish_threads: num("STOCKFISH_THREADS", 2.0, 1.0, 32.0) as u32,
            stockfish_hash_mb: num("STOCKFISH_HASH_MB", 256.0, 16.0, 4096.0) as u32,
            default_movetime_ms: num("DEFAULT_MOVETIME_MS", 180.0, 25.0, 10_000.0) as u64,
            default_multipv: num("DEFAULT_MULTIPV", 4.0, 1.0, 10.0) as u32,
            stable_frames: num("STABLE_FRAMES", 2.0, 1.0, 10.0) as u32,
            stable_threshold: num("STABLE_THRESHOLD", 1.8, 0.1, 30.0),
            min_recognition_confidence: num("MIN_RECOGNITION_CONFIDENCE", 0.65, 0.0, 1.0),
            calibration_path: get("CALIBRATION_PATH")
                .map(PathBuf::from)
                .unwrap_or_else(|| app_data_dir().join("calibration").join("default.json")),
        }
    }

    /// Tìm Stockfish: biến cấu hình, `STOCKFISH_EXECUTABLE`, `tools/stockfish`, rồi PATH.
    pub fn resolve_stockfish(&self) -> Option<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(p) = &self.stockfish_path {
            candidates.push(expand_home(p));
        }
        if let Some(p) = env::var_os("STOCKFISH_EXECUTABLE") {
            candidates.push(expand_home(Path::new(&p)));
        }
        let mut dirs = vec![managed_stockfish_dir(), project_dir().join("tools").join("stockfish")];
        if let Ok(cwd) = env::current_dir() {
            dirs.push(cwd.join("tools").join("stockfish"));
        }
        for dir in dirs {
            if dir.exists() {
                walk(&dir, &mut |p| {
                    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
                    if name.starts_with("stockfish")
                        && (name.ends_with(".exe") || p.extension().is_none())
                    {
                        candidates.push(p.to_path_buf());
                    }
                });
            }
        }
        if let Some(path) = which("stockfish") {
            candidates.push(path);
        }
        candidates.into_iter().find(|c| c.is_file())
    }
}

fn expand_home(p: &Path) -> PathBuf {
    if let Ok(rest) = p.strip_prefix("~") {
        if let Some(home) = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")) {
            return PathBuf::from(home).join(rest);
        }
    }
    p.to_path_buf()
}

fn walk(dir: &Path, f: &mut dyn FnMut(&Path)) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, f);
            } else {
                f(&p);
            }
        }
    }
}

pub fn which(bin: &str) -> Option<PathBuf> {
    let paths = env::var_os("PATH")?;
    for dir in env::split_paths(&paths) {
        for name in [bin.to_string(), format!("{bin}.exe")] {
            let cand = dir.join(&name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}
