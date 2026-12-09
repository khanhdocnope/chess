//! Cấu hình runtime — port từ `backend/app/config.py`, đọc biến môi trường tiền tố `CHESSAI_`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Settings {
    pub app_name: String,
    pub app_version: String,
    pub update_check_enabled: bool,
    pub update_repo: String,
    pub update_check_timeout_sec: f64,
    pub host: String,
    pub port: u16,
    pub stockfish_threads: u32,
    pub stockfish_hash_mb: u32,
    pub default_movetime_ms: u32,
    pub default_multipv: u32,
    pub stable_frames: u32,
    pub stable_threshold: f64,
    pub min_recognition_confidence: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            app_name: "duckchess".to_string(),
            app_version: crate::VERSION.to_string(),
            update_check_enabled: true,
            update_repo: "duckconvitt/duckchess".to_string(),
            update_check_timeout_sec: 6.0,
            host: "127.0.0.1".to_string(),
            port: 8000,
            stockfish_threads: 2,
            stockfish_hash_mb: 256,
            default_movetime_ms: 180,
            default_multipv: 4,
            stable_frames: 2,
            stable_threshold: 1.8,
            min_recognition_confidence: 0.65,
        }
    }
}

/// Thư mục dữ liệu ứng dụng: `%LOCALAPPDATA%\DuckChess` (Windows), `DUCKCHESS_DATA_DIR` ghi đè, còn lại `./data`.
pub fn app_data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("DUCKCHESS_DATA_DIR") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("DuckChess");
    }
    PathBuf::from("data")
}

pub fn calibration_path() -> PathBuf {
    app_data_dir().join("calibration.json")
}

/// Đọc `.env` đơn giản (KEY=VALUE, bỏ qua comment) nếu có ở thư mục hiện tại.
fn read_dotenv() -> HashMap<String, String> {
    let mut map = HashMap::new();
    for cand in [PathBuf::from(".env"), app_data_dir().join(".env")] {
        if let Ok(text) = std::fs::read_to_string(&cand) {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = line.split_once('=') {
                    map.insert(
                        k.trim().to_uppercase(),
                        v.trim().trim_matches('"').to_string(),
                    );
                }
            }
        }
    }
    map
}

impl Settings {
    pub fn from_env() -> Self {
        let dotenv = read_dotenv();
        let get = |key: &str| -> Option<String> {
            std::env::var(format!("CHESSAI_{key}"))
                .ok()
                .filter(|v| !v.is_empty())
                .or_else(|| dotenv.get(&key.to_uppercase()).cloned())
        };
        let mut s = Settings::default();
        if let Some(v) = get("UPDATE_REPO") {
            s.update_repo = v;
        }
        if let Some(v) = get("HOST") {
            s.host = v;
        }
        if let Some(v) = get("PORT") {
            if let Ok(p) = v.parse::<u16>() {
                s.port = p;
            }
        }
        if let Some(v) = get("STOCKFISH_THREADS") {
            if let Ok(n) = v.parse::<u32>() {
                s.stockfish_threads = n.clamp(1, 32);
            }
        }
        if let Some(v) = get("STOCKFISH_HASH_MB") {
            if let Ok(n) = v.parse::<u32>() {
                s.stockfish_hash_mb = n.clamp(16, 4096);
            }
        }
        if let Some(v) = get("DEFAULT_MOVETIME_MS") {
            if let Ok(n) = v.parse::<u32>() {
                s.default_movetime_ms = n;
            }
        }
        if let Some(v) = get("DEFAULT_MULTIPV") {
            if let Ok(n) = v.parse::<u32>() {
                s.default_multipv = n.clamp(1, 10);
            }
        }
        if let Some(v) = get("STABLE_FRAMES") {
            if let Ok(n) = v.parse::<u32>() {
                s.stable_frames = n.clamp(1, 10);
            }
        }
        if let Some(v) = get("STABLE_THRESHOLD") {
            if let Ok(n) = v.parse::<f64>() {
                s.stable_threshold = n;
            }
        }
        if let Some(v) = get("MIN_RECOGNITION_CONFIDENCE") {
            if let Ok(n) = v.parse::<f64>() {
                s.min_recognition_confidence = n.clamp(0.0, 1.0);
            }
        }
        if let Some(v) = get("UPDATE_CHECK_ENABLED") {
            s.update_check_enabled = !matches!(v.to_lowercase().as_str(), "0" | "false" | "no");
        }
        s
    }

    /// Tìm Stockfish: `CHESSAI_STOCKFISH_PATH` → `STOCKFISH_EXECUTABLE` →
    /// bản app tự tải trong `%LOCALAPPDATA%\DuckChess\stockfish` →
    /// thư mục `tools/stockfish` quanh exe/cwd (đệ quy nông) → PATH.
    pub fn resolve_stockfish(&self) -> Option<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(p) = std::env::var("CHESSAI_STOCKFISH_PATH") {
            if !p.trim().is_empty() {
                candidates.push(PathBuf::from(p));
            }
        }
        if let Ok(p) = std::env::var("STOCKFISH_EXECUTABLE") {
            if !p.trim().is_empty() {
                candidates.push(PathBuf::from(p));
            }
        }
        let mut roots: Vec<PathBuf> = vec![PathBuf::from(".")];
        collect_stockfish(&app_data_dir().join("stockfish"), 3, &mut candidates);
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                roots.push(dir.to_path_buf());
            }
        }
        for root in &roots {
            let bundle = root.join("tools").join("stockfish");
            collect_stockfish(&bundle, 3, &mut candidates);
        }
        if let Some(found) = which("stockfish") {
            candidates.push(found);
        }
        candidates
            .into_iter()
            .find(|p| p.is_file())
            .map(|p| p.canonicalize().unwrap_or(p))
    }
}

fn collect_stockfish(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    if depth == 0 || !dir.is_dir() {
        return;
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_stockfish(&p, depth - 1, out);
            } else if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                let lower = name.to_lowercase();
                if lower.starts_with("stockfish") && (lower.ends_with(".exe") || !lower.contains('.')) {
                    out.push(p);
                }
            }
        }
    }
}

fn which(prog: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    let exts = ["", ".exe", ".bat", ".cmd"];
    for dir in std::env::split_paths(&paths) {
        for ext in exts {
            let cand = dir.join(format!("{prog}{ext}"));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}
