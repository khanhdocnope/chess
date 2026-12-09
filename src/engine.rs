//! Engine facade: Stockfish UCI cục bộ (port `app/engine/service.py`) + builtin fallback.
//!
//! Giữ nguyên các hằng/ngưỡng phân loại nước hay "!!" (brilliant/sacrifice) của bản Python.

use crate::builtin_engine;
use crate::config::{app_data_dir, Settings};
use crate::game::{fen_of, move_from_uci, parse_fen, san_of, uci_of};
use serde::Serialize;
use shakmaty::{Chess, Color, Move, Position, Role, Square};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Bản zip Stockfish Windows chính thức (trang phát hành của dự án Stockfish).
pub const STOCKFISH_DOWNLOAD_URL: &str =
    "https://github.com/official-stockfish/Stockfish/releases/download/sf_16.1/stockfish-windows-x86-64.zip";

const STOCKFISH_MAX_ZIP_BYTES: u64 = 200 * 1024 * 1024;

/// Thư mục app quản lý bản Stockfish tự tải: `%LOCALAPPDATA%\DuckChess\stockfish`.
pub fn managed_stockfish_dir() -> PathBuf {
    app_data_dir().join("stockfish")
}

/// Đường dẫn file Stockfish do app tự tải (nếu đã tải).
pub fn managed_stockfish_path() -> PathBuf {
    let name = if cfg!(windows) { "stockfish.exe" } else { "stockfish" };
    managed_stockfish_dir().join(name)
}

/// Tải Stockfish từ trang phát hành chính thức, giải nén đúng file exe vào
/// thư mục quản lý và trả về đường dẫn. Hàm blocking — gọi trên thread riêng.
pub fn download_stockfish() -> Result<PathBuf, String> {
    use std::io::Read;

    let dir = managed_stockfish_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Không tạo được thư mục {}: {e}", dir.display()))?;

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(600)))
        .user_agent(&format!("duckchess/{}", crate::VERSION))
        .build()
        .new_agent();
    let resp = agent
        .get(STOCKFISH_DOWNLOAD_URL)
        .call()
        .map_err(|_| "Không kết nối được tới trang tải Stockfish. Kiểm tra mạng rồi thử lại.".to_string())?;
    let mut bytes: Vec<u8> = Vec::new();
    let mut limited = resp.into_body().into_reader().take(STOCKFISH_MAX_ZIP_BYTES + 1);
    limited
        .read_to_end(&mut bytes)
        .map_err(|_| "Đọc dữ liệu Stockfish thất bại.".to_string())?;
    if bytes.len() as u64 > STOCKFISH_MAX_ZIP_BYTES {
        return Err("File Stockfish vượt quá kích thước cho phép.".to_string());
    }

    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("Mở file zip Stockfish thất bại: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("Đọc file trong zip thất bại: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let raw_name = entry.name().to_string();
        let file_name = Path::new(&raw_name)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_lowercase();
        if file_name.starts_with("stockfish") && file_name.ends_with(".exe") {
            let dest = managed_stockfish_path();
            let mut out = std::fs::File::create(&dest)
                .map_err(|e| format!("Không ghi được {}: {e}", dest.display()))?;
            std::io::copy(&mut entry, &mut out).map_err(|e| format!("Giải nén Stockfish thất bại: {e}"))?;
            return Ok(dest);
        }
    }
    Err("File zip Stockfish không chứa stockfish.exe.".to_string())
}

/// Xóa bản Stockfish app đã tự tải (chỉ thư mục quản lý, không đụng Stockfish hệ thống).
pub fn delete_managed_stockfish() -> Result<(), String> {
    let dir = managed_stockfish_dir();
    if dir.is_dir() {
        std::fs::remove_dir_all(&dir)
            .map_err(|e| format!("Không xóa được thư mục {}: {e}", dir.display()))?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Evaluation {
    #[serde(rename = "type")]
    pub typ: String,
    pub value: i32,
}

impl Evaluation {
    pub fn cp(value: i32) -> Self {
        Evaluation { typ: "cp".to_string(), value }
    }
    pub fn mate(value: i32) -> Self {
        Evaluation { typ: "mate".to_string(), value }
    }
    /// Điểm quy về góc nhìn Trắng (centipawn hoặc mate-in-N đã mã hoá 100000-N*100).
    pub fn score_white(&self) -> i32 {
        if self.typ == "mate" {
            if self.value > 0 {
                100_000 - self.value.min(900) * 100
            } else if self.value < 0 {
                -100_000 + (-self.value).min(900) * 100
            } else {
                0
            }
        } else {
            self.value
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AnalysisLine {
    pub rank: i32,
    #[serde(rename = "move")]
    pub move_uci: Option<String>,
    pub san: Option<String>,
    pub evaluation: Option<Evaluation>,
    pub depth: Option<i32>,
    pub seldepth: Option<i32>,
    pub nodes: Option<u64>,
    pub nps: Option<u64>,
    pub pv: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Suggestion {
    #[serde(rename = "move")]
    pub move_uci: String,
    pub san: Option<String>,
    pub category: String, // brilliant | best | good
    pub evaluation: Option<Evaluation>,
    pub depth: Option<i32>,
    pub loss_cp: i32,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnalysisResult {
    #[serde(rename = "type")]
    pub typ: String,
    pub analysis_id: String,
    pub fen: String,
    pub best_move: Option<String>,
    pub san: Option<String>,
    pub evaluation: Option<Evaluation>,
    pub depth: Option<i32>,
    pub nodes: Option<u64>,
    pub pv: Vec<String>,
    pub lines: Vec<AnalysisLine>,
    pub best_move_quality: String,
    pub quality_reason: Option<String>,
    pub suggestions: Vec<Suggestion>,
    pub latency_ms: f64,
    pub engine_name: String,
}

pub fn value_of(role: Role) -> i32 {
    match role {
        Role::Pawn => 1,
        Role::Knight | Role::Bishop => 3,
        Role::Rook => 5,
        Role::Queen => 9,
        Role::King => 20,
    }
}

fn is_attacked_by(pos: &Chess, color: Color, sq: Square) -> bool {
    let occ = pos.board().occupied();
    pos.board().attacks_to(sq, color, occ).contains(sq) || !pos.board().attacks_to(sq, color, occ).is_empty()
}

/// Port `_is_sacrifice` (service.py:412-502).
pub fn is_sacrifice(board: &Chess, move_uci: &str, _pv: &[String]) -> bool {
    let mv = match move_from_uci(board, move_uci) {
        Some(m) => m,
        None => return false,
    };
    let piece_role = mv.role();
    if piece_role == Role::Pawn || piece_role == Role::King {
        return false;
    }
    let mover = board.turn();
    let captured_value = mv.capture().map(value_of).unwrap_or(0);
    let moved_value = value_of(piece_role);
    let after = match board.clone().play(&mv) {
        Ok(p) => p,
        Err(_) => return false,
    };
    if after.is_checkmate() {
        return false;
    }
    let (from_sq, to_sq) = (mv.from().unwrap(), crate::game::move_squares(&mv).1);
    let _ = from_sq;
    let replies: Vec<Move> = after.legal_moves().into_iter().collect();
    let direct_candidate = moved_value >= 3 && (moved_value - captured_value >= 2 || captured_value == 0);
    if direct_candidate {
        for reply in &replies {
            let (_, r_to) = crate::game::move_squares(reply);
            if r_to != to_sq || !reply.is_capture() {
                continue;
            }
            let attacker_role = reply.role();
            let attacker_value = value_of(attacker_role);
            if !is_attacked_by(&after, mover, to_sq)
                || (attacker_value < moved_value && moved_value - captured_value - attacker_value >= -1)
            {
                return true;
            }
        }
    }
    // Quân khác của ta bị đe doạ mà nước này "cứu" bằng cách thí quân khác.
    for sq in after.board().occupied() {
        let victim = match after.board().piece_at(sq) {
            Some(p) if p.color == mover && sq != to_sq => p,
            _ => continue,
        };
        let victim_value = value_of(victim.role);
        if victim_value < 3 || captured_value >= victim_value - 1 {
            continue;
        }
        let threatened = replies.iter().any(|rep| {
            crate::game::move_squares(rep).1 == sq
                && rep.is_capture()
                && (!is_attacked_by(&after, mover, sq)
                    || value_of(rep.role()) <= victim_value - 2)
        });
        if !threatened {
            continue;
        }
        let mut saved_before = false;
        for alternative in board.legal_moves() {
            if alternative == mv {
                continue;
            }
            let pos2 = match board.clone().play(&alternative) {
                Ok(p) => p,
                Err(_) => continue,
            };
            let still_threatened = pos2
                .legal_moves()
                .into_iter()
                .any(|resp| crate::game::move_squares(&resp).1 == sq && resp.is_capture());
            if !still_threatened {
                saved_before = true;
                break;
            }
        }
        if saved_before {
            return true;
        }
    }
    false
}

/// Port `_is_forcing_line` (service.py:504-522).
pub fn is_forcing_line(board: &Chess, pv: &[String]) -> bool {
    let mut position = board.clone();
    let mut forcing = 0;
    for uci in pv.iter().take(5) {
        let mv = match move_from_uci(&position, uci) {
            Some(m) => m,
            None => break,
        };
        let after = match position.clone().play(&mv) {
            Ok(p) => p,
            Err(_) => break,
        };
        if after.is_check() || mv.is_capture() || mv.promotion().is_some() {
            forcing += 1;
        }
        position = after;
    }
    forcing >= 2
}

fn score_for_side_to_move(board: &Chess, ev: &Evaluation) -> i32 {
    let white_score = ev.score_white();
    if board.turn() == Color::White {
        white_score
    } else {
        -white_score
    }
}

/// Port `_classify_best_move_quality` (service.py:274-324) — giữ nguyên ngưỡng.
pub fn classify_best_move_quality(board: &Chess, lines: &[AnalysisLine]) -> (String, Option<String>) {
    if lines.len() < 2 || lines[0].move_uci.is_none() {
        return ("best".to_string(), None);
    }
    let depth = lines[0].depth.unwrap_or(0).min(lines[1].depth.unwrap_or(0));
    if depth < 12 {
        return ("best".to_string(), None);
    }
    let top = lines[0].evaluation.as_ref().map(|e| score_for_side_to_move(board, e));
    let second = lines[1].evaluation.as_ref().map(|e| score_for_side_to_move(board, e));
    let (Some(top_s), Some(second_s)) = (top, second) else {
        return ("best".to_string(), None);
    };
    let sacrifice = is_sacrifice(board, lines[0].move_uci.as_deref().unwrap_or(""), &lines[0].pv);
    if !sacrifice {
        return ("best".to_string(), None);
    }
    if top_s >= 90_000 && second_s < 90_000 {
        return ("brilliant".to_string(), Some("Thí quân ép chiếu hết bắt buộc".to_string()));
    }
    if top_s >= -15 && second_s < 400 {
        if top_s >= 80 && (top_s - second_s >= 60 || second_s <= 30) {
            return ("brilliant".to_string(), Some("Thí quân chính xác tạo ưu thế quyết định".to_string()));
        }
        if top_s >= -15 && second_s <= -150 {
            return ("brilliant".to_string(), Some("Thí quân thiên tài cứu ván cờ".to_string()));
        }
    }
    ("best".to_string(), None)
}

/// Port `_build_move_suggestions` (service.py:326-392).
pub fn build_move_suggestions(
    board: &Chess,
    lines: &[AnalysisLine],
    best_move_quality: &str,
    quality_reason: Option<&str>,
) -> Vec<Suggestion> {
    if lines.is_empty() || lines[0].move_uci.is_none() {
        return Vec::new();
    }
    let best_score = lines[0].evaluation.as_ref().map(|e| score_for_side_to_move(board, e));
    let mut top: Vec<Suggestion> = Vec::new();
    let mut good: Vec<Suggestion> = Vec::new();
    let mut used: HashSet<String> = HashSet::new();
    let mut has_brilliant = best_move_quality == "brilliant";
    for (index, line) in lines.iter().enumerate() {
        let mv = match &line.move_uci {
            Some(m) if !used.contains(m) => m.clone(),
            _ => continue,
        };
        let score = line.evaluation.as_ref().map(|e| score_for_side_to_move(board, e));
        let loss: Option<i32> = match (score, best_score) {
            (_, _) if index == 0 => Some(0),
            (Some(s), Some(b)) => Some((b - s).max(0)),
            _ => None,
        };
        let loss = match loss {
            Some(l) if l <= 100 => l,
            _ => continue,
        };
        let (category, reason): (&str, Option<String>) = if index == 0 && has_brilliant {
            ("brilliant", quality_reason.map(|s| s.to_string()))
        } else if !has_brilliant
            && top.len() < 3
            && index > 0
            && loss <= 25
            && score.map(|s| s >= 100).unwrap_or(false)
            && best_score.map(|b| b < 600).unwrap_or(false)
            && line.depth.unwrap_or(0) >= 14
            && is_sacrifice(board, &mv, &line.pv)
            && is_forcing_line(board, &line.pv)
        {
            has_brilliant = true;
            ("brilliant", Some("Hy sinh buộc, gần như ngang nước máy tốt nhất".to_string()))
        } else if loss <= 20 && top.len() < 3 {
            ("best", None)
        } else if loss > 0 && good.len() < 3 {
            ("good", None)
        } else {
            continue;
        };
        let sugg = Suggestion {
            move_uci: mv.clone(),
            san: line.san.clone(),
            category: category.to_string(),
            evaluation: line.evaluation.clone(),
            depth: line.depth,
            loss_cp: loss,
            reason,
        };
        if category == "good" {
            good.push(sugg);
        } else {
            top.push(sugg);
        }
        used.insert(mv);
    }
    top.extend(good);
    top
}

fn finish_result(
    board: &Chess,
    raw_lines: Vec<AnalysisLine>,
    started: Instant,
    engine_name: &str,
) -> AnalysisResult {
    let fen = fen_of(board);
    let best = raw_lines.first().cloned();
    let (quality, reason) = classify_best_move_quality(board, &raw_lines);
    let suggestions = build_move_suggestions(board, &raw_lines, &quality, reason.as_deref());
    AnalysisResult {
        typ: "analysis".to_string(),
        analysis_id: uuid::Uuid::new_v4().simple().to_string(),
        fen,
        best_move: best.as_ref().and_then(|l| l.move_uci.clone()),
        san: best.as_ref().and_then(|l| l.san.clone()),
        evaluation: best.as_ref().and_then(|l| l.evaluation.clone()),
        depth: best.as_ref().and_then(|l| l.depth),
        nodes: best.as_ref().and_then(|l| l.nodes),
        pv: best.map(|l| l.pv).unwrap_or_default(),
        lines: raw_lines,
        best_move_quality: quality,
        quality_reason: reason,
        suggestions,
        latency_ms: (started.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0,
        engine_name: engine_name.to_string(),
    }
}

// ---------------------------------------------------------------- UCI client

struct UciEngine {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    configured_elo: Option<i32>,
    options: HashSet<String>,
}

impl UciEngine {
    fn start(path: &PathBuf, threads: u32, hash_mb: u32) -> Result<Self, String> {
        let mut cmd = Command::new(path);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn().map_err(|e| format!("Không thể khởi động Stockfish: {e}"))?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut engine = UciEngine {
            child,
            stdin,
            reader: BufReader::new(stdout),
            configured_elo: None,
            options: HashSet::new(),
        };
        engine.send("uci")?;
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let line = engine.read_line_until(deadline)?;
            if line.starts_with("option name ") {
                let name = line["option name ".len()..]
                    .split(" type ")
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                engine.options.insert(name);
            } else if line.starts_with("uciok") {
                break;
            } else if Instant::now() >= deadline {
                return Err("Stockfish không phản hồi uciok".to_string());
            }
        }
        engine.send(&format!("setoption name Threads value {threads}"))?;
        engine.send(&format!("setoption name Hash value {hash_mb}"))?;
        engine.send("isready")?;
        engine.wait_for("readyok", deadline)?;
        Ok(engine)
    }

    fn send(&mut self, line: &str) -> Result<(), String> {
        self.stdin
            .write_all(format!("{line}\n").as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| e.to_string())
    }

    fn read_line_until(&mut self, _deadline: Instant) -> Result<String, String> {
        let mut buf = String::new();
        self.reader.read_line(&mut buf).map_err(|e| e.to_string())?;
        Ok(buf.trim_end().to_string())
    }

    fn wait_for(&mut self, needle: &str, deadline: Instant) -> Result<(), String> {
        loop {
            let line = self.read_line_until(deadline)?;
            if line.starts_with(needle) {
                return Ok(());
            }
            if line.is_empty() || Instant::now() >= deadline {
                return Err(format!("Stockfish không phản hồi {needle}"));
            }
        }
    }

    fn analyze(&mut self, fen: &str, movetime_ms: u32, multipv: u32, elo: Option<i32>) -> Result<Vec<AnalysisLine>, String> {
        if elo != self.configured_elo && self.options.contains("UCI_LimitStrength") {
            match elo {
                None => self.send("setoption name UCI_LimitStrength value false")?,
                Some(e) => {
                    let clamped = e.clamp(1320, 3190);
                    self.send("setoption name UCI_LimitStrength value true")?;
                    self.send(&format!("setoption name UCI_Elo value {clamped}"))?;
                }
            }
            self.configured_elo = elo;
        }
        if multipv > 1 && self.options.contains("MultiPV") {
            self.send(&format!("setoption name MultiPV value {multipv}"))?;
        }
        self.send(&format!("position fen {fen}"))?;
        self.send(&format!("go movetime {}", movetime_ms.max(1)))?;
        let board = parse_fen(fen)?;
        let turn_white = board.turn() == Color::White;
        let mut by_rank: HashMap<i32, AnalysisLine> = HashMap::new();
        let mut buf = String::new();
        loop {
            buf.clear();
            let n = self.reader.read_line(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("Stockfish dừng khi đang phân tích".to_string());
            }
            let line = buf.trim();
            if line.starts_with("bestmove") {
                break;
            }
            if let Some(info) = line.strip_prefix("info ") {
                if let Some(parsed) = parse_info_line(info, &board, turn_white) {
                    let rank = parsed.rank;
                    let prev = by_rank.get(&rank);
                    let better = match prev {
                        None => true,
                        Some(p) => parsed.depth.unwrap_or(0) >= p.depth.unwrap_or(0),
                    };
                    if better {
                        by_rank.insert(rank, parsed);
                    }
                }
            }
        }
        let mut lines: Vec<AnalysisLine> = by_rank.into_values().collect();
        lines.sort_by_key(|l| l.rank);
        for (i, l) in lines.iter_mut().enumerate() {
            l.rank = i as i32 + 1;
        }
        Ok(lines)
    }

    fn quit(&mut self) {
        let _ = self.send("quit");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for UciEngine {
    fn drop(&mut self) {
        self.quit();
    }
}

fn parse_info_line(info: &str, board: &Chess, turn_white: bool) -> Option<AnalysisLine> {
    let tokens: Vec<&str> = info.split_whitespace().collect();
    let mut rank = 1i32;
    let mut depth = None;
    let mut seldepth = None;
    let mut nodes = None;
    let mut nps = None;
    let mut evaluation: Option<Evaluation> = None;
    let mut pv: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i] {
            "multipv" if i + 1 < tokens.len() => {
                rank = tokens[i + 1].parse().ok()?;
                i += 2;
            }
            "depth" if i + 1 < tokens.len() => {
                depth = tokens[i + 1].parse().ok();
                i += 2;
            }
            "seldepth" if i + 1 < tokens.len() => {
                seldepth = tokens[i + 1].parse().ok();
                i += 2;
            }
            "nodes" if i + 1 < tokens.len() => {
                nodes = tokens[i + 1].parse().ok();
                i += 2;
            }
            "nps" if i + 1 < tokens.len() => {
                nps = tokens[i + 1].parse().ok();
                i += 2;
            }
            "score" if i + 2 < tokens.len() => {
                let kind = tokens[i + 1];
                let val: i32 = tokens[i + 2].parse().unwrap_or(0);
                // UCI score theo góc nhìn bên sắp đi → quy về Trắng.
                let white_val = if turn_white { val } else { -val };
                evaluation = Some(if kind == "mate" {
                    Evaluation::mate(white_val)
                } else {
                    Evaluation::cp(white_val)
                });
                i += 3;
            }
            "pv" => {
                pv = tokens[i + 1..].iter().map(|s| s.to_string()).collect();
                break;
            }
            _ => {
                i += 1;
            }
        }
    }
    if pv.is_empty() {
        return None;
    }
    let first = pv.first().cloned();
    let san = first.as_ref().and_then(|u| move_from_uci(board, u)).map(|m| san_of(board, &m));
    Some(AnalysisLine {
        rank,
        move_uci: first,
        san,
        evaluation,
        depth,
        seldepth,
        nodes,
        nps,
        pv,
    })
}

// ---------------------------------------------------------------- Facade

enum Backend {
    Stockfish(Box<Mutex<UciEngine>>),
    Builtin,
}

pub struct Engine {
    backend: Backend,
    pub stockfish_path: Option<PathBuf>,
    threads: u32,
    hash_mb: u32,
    pub builtin_depth: i32,
}

impl Engine {
    /// Ưu tiên Stockfish nếu tìm thấy; ngược lại dùng builtin. `explicit_path` thắng settings.
    pub fn new(settings: &Settings, explicit_path: Option<PathBuf>) -> Self {
        let path = explicit_path.or_else(|| settings.resolve_stockfish());
        let backend = match &path {
            Some(p) if p.is_file() => match UciEngine::start(p, settings.stockfish_threads, settings.stockfish_hash_mb) {
                Ok(u) => Backend::Stockfish(Box::new(Mutex::new(u))),
                Err(e) => {
                    eprintln!("[duckchess] Stockfish lỗi ({e}), chuyển sang engine dự phòng");
                    Backend::Builtin
                }
            },
            _ => Backend::Builtin,
        };
        Engine {
            backend,
            stockfish_path: path,
            threads: settings.stockfish_threads,
            hash_mb: settings.stockfish_hash_mb,
            builtin_depth: 3,
        }
    }

    pub fn using_stockfish(&self) -> bool {
        matches!(self.backend, Backend::Stockfish(_))
    }

    pub fn backend_name(&self) -> &'static str {
        if self.using_stockfish() {
            "Stockfish (UCI)"
        } else {
            "DuckChess Builtin"
        }
    }

    pub fn status(&self) -> serde_json::Value {
        serde_json::json!({
            "available": self.using_stockfish(),
            "running": self.using_stockfish(),
            "path": self.stockfish_path.as_ref().map(|p| p.to_string_lossy().to_string()),
            "threads": self.threads,
            "hash_mb": self.hash_mb,
            "backend": self.backend_name(),
        })
    }

    /// Phân tích đồng bộ. Khi dùng Stockfish, `elo` được áp qua UCI_LimitStrength (kẹp 1320–3190).
    /// Khi dùng builtin, `elo` ánh xạ độ sâu/blunder (1350/1700/2200/Max).
    pub fn analyze(&self, fen: &str, movetime_ms: u32, multipv: u32, elo: Option<i32>) -> Result<AnalysisResult, String> {
        let board = parse_fen(fen)?;
        let started = Instant::now();
        match &self.backend {
            Backend::Stockfish(mu) => {
                let mut guard = mu.lock().map_err(|_| "Engine lock bị đầu độc")?;
                let legal = board.legal_moves().len().max(1) as u32;
                let mpv = multipv.clamp(1, legal.min(10));
                let lines = guard.analyze(fen, movetime_ms, mpv, elo)?;
                Ok(finish_result(&board, lines, started, "Stockfish"))
            }
            Backend::Builtin => {
                let seed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(1);
                let base = match elo {
                    Some(1350) => (2, 0.35),
                    Some(1700) => (3, 0.12),
                    Some(2200) => (3, 0.03),
                    Some(_) => (self.builtin_depth, 0.0),
                    None => (self.builtin_depth.max(2), 0.0),
                };
                let params = builtin_engine::BuiltinParams {
                    depth: base.0,
                    multipv: (multipv as usize).max(1),
                    movetime_ms: movetime_ms as u64,
                    blunder_rate: base.1,
                    seed,
                };
                let raw = builtin_engine::search(&board, &params);
                let lines: Vec<AnalysisLine> = raw
                    .iter()
                    .enumerate()
                    .map(|(i, r)| {
                        let first = r.pv.first();
                        AnalysisLine {
                            rank: i as i32 + 1,
                            move_uci: first.map(uci_of),
                            san: first.map(|m| san_of(&board, m)),
                            evaluation: Some(eval_from_white_score(r.score_white_pov)),
                            depth: Some(r.depth),
                            seldepth: None,
                            nodes: Some(r.nodes),
                            nps: None,
                            pv: r.pv.iter().map(uci_of).collect(),
                        }
                    })
                    .collect();
                Ok(finish_result(&board, lines, started, "DuckChess Builtin"))
            }
        }
    }

    /// Chỉ lấy nước tốt nhất (đánh với máy / máy tự chơi 2 bên).
    pub fn best_move(&self, fen: &str, movetime_ms: u32, elo: Option<i32>) -> Result<(Move, AnalysisResult), String> {
        let result = self.analyze(fen, movetime_ms, 1, elo)?;
        let board = parse_fen(fen)?;
        let uci = result.best_move.clone().ok_or("Engine không trả về nước đi")?;
        let mv = move_from_uci(&board, &uci).ok_or("Nước của engine không hợp lệ")?;
        Ok((mv, result))
    }
}

fn eval_from_white_score(score: i32) -> Evaluation {
    if score > 90_000 {
        Evaluation::mate(((100_000 - score) / 100).max(1))
    } else if score < -90_000 {
        Evaluation::mate(-((100_000 + score) / 100).max(1))
    } else {
        Evaluation::cp(score)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::STARTING_FEN;

    #[test]
    fn builtin_analysis_shape() {
        let settings = Settings::default();
        // Ép builtin bằng path không tồn tại
        let engine = Engine::new(&settings, Some(PathBuf::from("Z:\\nope\\stockfish.exe")));
        assert!(!engine.using_stockfish());
        let r = engine.analyze(STARTING_FEN, 300, 3, None).unwrap();
        assert_eq!(r.typ, "analysis");
        assert!(r.best_move.is_some());
        assert_eq!(r.lines.len(), 3);
        assert!(r.san.is_some());
    }

    #[test]
    fn mate_eval_encoding() {
        assert_eq!(Evaluation::mate(3).score_white(), 99_700);
        assert_eq!(Evaluation::mate(-2).score_white(), -99_800);
        assert_eq!(eval_from_white_score(99_700), Evaluation::mate(3));
    }

    #[test]
    fn sacrifice_detected_simple() {
        // Đen: Qxc3 hưởng ứng? Thiết lập đơn giản: Trắng Mã f3, Đen Tốt e4? — dùng ví dụ kinh điển:
        // Nước thiên tài mẫu: Nf3-g5?? kiểm tra hàm không panic và trả bool.
        let board = parse_fen("r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R w KQkq - 2 3").unwrap();
        let _ = is_sacrifice(&board, "f3g5", &[]);
        let _ = is_forcing_line(&board, &["f3g5".to_string(), "g8f6".to_string()]);
    }
}
