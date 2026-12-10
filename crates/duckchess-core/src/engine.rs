//! Giao tiếp Stockfish cục bộ qua giao thức UCI (không phụ thuộc crate ngoài).

use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use shakmaty::{Chess, Color, Position};

use crate::chessx::*;
use crate::config::Settings;
use crate::quality::*;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("{0}")]
    Unavailable(String),
    #[error("đã huỷ phân tích")]
    Cancelled,
}

#[derive(Clone, Debug, Serialize)]
pub struct Analysis {
    #[serde(rename = "type")]
    pub kind: String,
    pub analysis_id: String,
    pub fen: String,
    pub best_move: Option<String>,
    pub san: Option<String>,
    pub evaluation: Option<Eval>,
    pub depth: Option<u32>,
    pub nodes: Option<u64>,
    pub pv: Vec<String>,
    pub lines: Vec<AnalysisLine>,
    pub best_move_quality: String,
    pub quality_reason: Option<String>,
    pub suggestions: Vec<Suggestion>,
    pub latency_ms: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct EngineStatus {
    pub available: bool,
    pub running: bool,
    pub path: Option<String>,
    pub threads: u32,
    pub hash_mb: u32,
}

#[derive(Default, Clone, Debug)]
struct RawInfo {
    depth: Option<u32>,
    seldepth: Option<u32>,
    nodes: Option<u64>,
    nps: Option<u64>,
    cp: Option<i64>,
    mate: Option<i64>,
    bound: bool,
    pv: Vec<String>,
}

struct UciProcess {
    child: Child,
    stdin: Arc<Mutex<ChildStdin>>,
    rx: Receiver<String>,
    options: HashSet<String>,
}

impl UciProcess {
    fn send(&self, line: &str) -> std::io::Result<()> {
        let mut g = self.stdin.lock().unwrap();
        writeln!(g, "{line}")?;
        g.flush()
    }

    fn spawn(path: &Path) -> Result<Self, EngineError> {
        let mut cmd = Command::new(path);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| EngineError::Unavailable(format!("Không thể khởi động Stockfish: {e}")))?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut p = UciProcess { child, stdin: Arc::new(Mutex::new(stdin)), rx, options: HashSet::new() };
        p.send("uci").map_err(|e| EngineError::Unavailable(format!("Không thể khởi động Stockfish: {e}")))?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match p.rx.recv_timeout(left) {
                Ok(line) => {
                    if let Some(rest) = line.strip_prefix("option name ") {
                        let name = rest.split(" type ").next().unwrap_or(rest).trim();
                        p.options.insert(name.to_string());
                    } else if line.trim() == "uciok" {
                        break;
                    }
                }
                Err(_) => {
                    let _ = p.child.kill();
                    return Err(EngineError::Unavailable("Stockfish không phản hồi lệnh uci".into()));
                }
            }
        }
        Ok(p)
    }

    fn set_option(&self, name: &str, value: &str) -> std::io::Result<()> {
        if self.options.contains(name) {
            self.send(&format!("setoption name {name} value {value}"))?;
        }
        Ok(())
    }

    fn wait_ready(&self) -> Result<(), EngineError> {
        self.send("isready").map_err(|e| EngineError::Unavailable(e.to_string()))?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(l) if l.trim() == "readyok" => return Ok(()),
                Ok(_) => {}
                Err(_) => return Err(EngineError::Unavailable("Stockfish không trả lời isready".into())),
            }
        }
    }
}

fn parse_info(line: &str) -> Option<(u32, RawInfo)> {
    let mut it = line.split_whitespace().peekable();
    if it.next()? != "info" {
        return None;
    }
    let mut info = RawInfo::default();
    let mut multipv = 1u32;
    let mut has_score = false;
    while let Some(tok) = it.next() {
        match tok {
            "depth" => info.depth = it.next().and_then(|v| v.parse().ok()),
            "seldepth" => info.seldepth = it.next().and_then(|v| v.parse().ok()),
            "multipv" => multipv = it.next().and_then(|v| v.parse().ok()).unwrap_or(1),
            "nodes" => info.nodes = it.next().and_then(|v| v.parse().ok()),
            "nps" => info.nps = it.next().and_then(|v| v.parse().ok()),
            "score" => {
                match it.next() {
                    Some("cp") => info.cp = it.next().and_then(|v| v.parse().ok()),
                    Some("mate") => info.mate = it.next().and_then(|v| v.parse().ok()),
                    _ => {}
                }
                has_score = true;
            }
            "lowerbound" | "upperbound" => info.bound = true,
            "pv" => {
                info.pv = it.by_ref().map(str::to_string).collect();
                break;
            }
            _ => {}
        }
    }
    if info.pv.is_empty() && !has_score {
        return None;
    }
    Some((multipv, info))
}

pub struct StockfishService {
    config: Settings,
    path: Mutex<Option<PathBuf>>,
    engine: Mutex<Option<UciProcess>>,
    configured_elo: Mutex<Option<i32>>,
    active_stdin: Mutex<Option<Arc<Mutex<ChildStdin>>>>,
}

impl StockfishService {
    pub fn new(config: &Settings) -> Self {
        Self {
            path: Mutex::new(config.resolve_stockfish()),
            config: config.clone(),
            engine: Mutex::new(None),
            configured_elo: Mutex::new(None),
            active_stdin: Mutex::new(None),
        }
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.path.lock().unwrap().clone()
    }
    pub fn available(&self) -> bool {
        self.path.lock().unwrap().is_some()
    }
    /// Dừng engine hiện tại và tìm lại Stockfish (sau khi cài hoặc xoá).
    pub fn reload(&self) {
        self.close();
        *self.path.lock().unwrap() = self.config.resolve_stockfish();
    }
    pub fn running(&self) -> bool {
        self.engine.lock().unwrap().is_some()
    }

    pub fn start(&self) -> Result<(), EngineError> {
        let mut guard = self.engine.lock().unwrap();
        if guard.is_some() {
            return Ok(());
        }
        let Some(path) = self.path() else {
            return Err(EngineError::Unavailable(
                "Không tìm thấy Stockfish. Chạy scripts/install-stockfish.ps1 hoặc đặt CHESSAI_STOCKFISH_PATH."
                    .into(),
            ));
        };
        log::info!("Starting Stockfish from {}", path.display());
        let p = UciProcess::spawn(&path)?;
        p.set_option("Threads", &self.config.stockfish_threads.to_string())
            .and_then(|_| p.set_option("Hash", &self.config.stockfish_hash_mb.to_string()))
            .map_err(|e| EngineError::Unavailable(format!("Không thể khởi động Stockfish: {e}")))?;
        p.wait_ready()?;
        *self.configured_elo.lock().unwrap() = None;
        *guard = Some(p);
        Ok(())
    }

    pub fn analyze_sync(
        &self,
        fen: &str,
        movetime_ms: Option<u64>,
        multipv: Option<u32>,
        cancel: Option<&AtomicBool>,
        elo: Option<i32>,
    ) -> Result<Analysis, EngineError> {
        if cancel.map(|c| c.load(Ordering::SeqCst)).unwrap_or(false) {
            return Err(EngineError::Cancelled);
        }
        let board = parse_fen(fen).map_err(|e| EngineError::Unavailable(format!("FEN không hợp lệ: {e}")))?;
        if !self.running() {
            self.start()?;
        }
        self.analyze_board_sync(
            &board,
            movetime_ms.unwrap_or(self.config.default_movetime_ms),
            multipv.unwrap_or(self.config.default_multipv),
            new_id(),
            cancel,
            elo,
        )
    }

    pub fn analyze_board_sync(
        &self,
        board: &Chess,
        movetime_ms: u64,
        multipv: u32,
        analysis_id: String,
        cancel: Option<&AtomicBool>,
        elo: Option<i32>,
    ) -> Result<Analysis, EngineError> {
        let started = Instant::now();
        let legal = board.legal_moves().len() as u32;
        let primary = multipv.min(legal).max(1);
        let infos: BTreeMap<u32, RawInfo>;
        {
            let mut guard = self.engine.lock().unwrap();
            let Some(proc_) = guard.as_mut() else {
                return Err(EngineError::Unavailable("Stockfish chưa chạy".into()));
            };
            let result = self.search_locked(proc_, board, movetime_ms, primary, cancel, elo);
            match result {
                Ok(i) => infos = i,
                Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
                Err(e) => {
                    if let Some(mut dead) = guard.take() {
                        let _ = dead.child.kill();
                    }
                    *self.configured_elo.lock().unwrap() = None;
                    return Err(match e {
                        EngineError::Unavailable(m) => {
                            EngineError::Unavailable(format!("Stockfish dừng khi đang phân tích: {m}"))
                        }
                        other => other,
                    });
                }
            }
        }

        let lines: Vec<AnalysisLine> = infos
            .values()
            .enumerate()
            .map(|(rank, info)| serialize_line(board, rank + 1, info))
            .collect();
        let best = lines.first();
        let (quality, reason) = classify_best_move_quality(board, &lines);
        let suggestions = build_move_suggestions(board, &lines, &quality, reason.as_deref());
        Ok(Analysis {
            kind: "analysis".into(),
            analysis_id,
            fen: fen_of(board),
            best_move: best.and_then(|l| l.mv.clone()),
            san: best.and_then(|l| l.san.clone()),
            evaluation: best.and_then(|l| l.evaluation.clone()),
            depth: best.and_then(|l| l.depth),
            nodes: best.and_then(|l| l.nodes),
            pv: best.map(|l| l.pv.clone()).unwrap_or_default(),
            lines,
            best_move_quality: quality,
            quality_reason: reason,
            suggestions,
            latency_ms: (started.elapsed().as_secs_f64() * 10_000.0).round() / 10.0,
        })
    }

    fn search_locked(
        &self,
        p: &mut UciProcess,
        board: &Chess,
        movetime_ms: u64,
        multipv: u32,
        cancel: Option<&AtomicBool>,
        elo: Option<i32>,
    ) -> Result<BTreeMap<u32, RawInfo>, EngineError> {
        let io = |e: std::io::Error| EngineError::Unavailable(e.to_string());
        {
            let mut cur = self.configured_elo.lock().unwrap();
            if elo != *cur && p.options.contains("UCI_LimitStrength") {
                match elo {
                    None => p.set_option("UCI_LimitStrength", "false").map_err(io)?,
                    Some(e) => {
                        p.set_option("UCI_LimitStrength", "true").map_err(io)?;
                        p.set_option("UCI_Elo", &e.clamp(1320, 3190).to_string()).map_err(io)?;
                    }
                }
                *cur = elo;
            }
        }
        p.set_option("MultiPV", &multipv.max(1).to_string()).map_err(io)?;
        p.send(&format!("position fen {}", fen_of(board))).map_err(io)?;
        // Bỏ các dòng còn sót từ lần tìm kiếm trước.
        while p.rx.try_recv().is_ok() {}
        *self.active_stdin.lock().unwrap() = Some(p.stdin.clone());
        let cancelled_early = cancel.map(|c| c.load(Ordering::SeqCst)).unwrap_or(false);
        let mut cancelled = false;
        if !cancelled_early {
            p.send(&format!("go movetime {}", movetime_ms.max(1))).map_err(io)?;
        } else {
            *self.active_stdin.lock().unwrap() = None;
            return Err(EngineError::Cancelled);
        }
        let hard_deadline = Instant::now() + Duration::from_millis(movetime_ms + 8_000);
        let mut infos: BTreeMap<u32, RawInfo> = BTreeMap::new();
        let outcome = loop {
            if Instant::now() > hard_deadline {
                break Err(EngineError::Unavailable("Stockfish không trả bestmove".into()));
            }
            if !cancelled && cancel.map(|c| c.load(Ordering::SeqCst)).unwrap_or(false) {
                let _ = p.send("stop");
                cancelled = true;
            }
            match p.rx.recv_timeout(Duration::from_millis(15)) {
                Ok(line) => {
                    if line.starts_with("bestmove") {
                        break Ok(());
                    }
                    if let Some((mpv, info)) = parse_info(&line) {
                        if info.pv.is_empty() {
                            continue;
                        }
                        let keep_old = info.bound && infos.contains_key(&mpv);
                        if !keep_old {
                            infos.insert(mpv, info);
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    break Err(EngineError::Unavailable("Stockfish đã thoát".into()));
                }
            }
        };
        *self.active_stdin.lock().unwrap() = None;
        outcome?;
        if cancelled {
            return Err(EngineError::Cancelled);
        }
        Ok(infos)
    }

    /// Dừng tìm kiếm hiện tại để thế cờ mới được ưu tiên.
    pub fn stop_active_analysis(&self) {
        let stdin = self.active_stdin.lock().unwrap().clone();
        if let Some(s) = stdin {
            if let Ok(mut g) = s.lock() {
                let _ = writeln!(g, "stop");
                let _ = g.flush();
            }
        }
    }

    pub fn close(&self) {
        self.stop_active_analysis();
        let mut guard = self.engine.lock().unwrap();
        if let Some(mut p) = guard.take() {
            let _ = p.send("quit");
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match p.child.try_wait() {
                    Ok(Some(_)) => break,
                    _ if Instant::now() > deadline => {
                        let _ = p.child.kill();
                        break;
                    }
                    _ => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        }
        *self.configured_elo.lock().unwrap() = None;
    }

    pub fn status(&self) -> EngineStatus {
        EngineStatus {
            available: self.available(),
            running: self.running(),
            path: self.path().map(|p| p.display().to_string()),
            threads: self.config.stockfish_threads,
            hash_mb: self.config.stockfish_hash_mb,
        }
    }
}

impl Drop for StockfishService {
    fn drop(&mut self) {
        self.close();
    }
}

fn serialize_line(board: &Chess, rank: usize, info: &RawInfo) -> AnalysisLine {
    let first = info.pv.first().cloned();
    let san = first
        .as_deref()
        .and_then(|u| parse_uci(board, u))
        .map(|m| san_of(board, &m));
    let sign = if board.turn() == Color::White { 1 } else { -1 };
    let evaluation = if let Some(m) = info.mate {
        Some(Eval { kind: "mate".into(), value: m * sign })
    } else {
        info.cp.map(|c| Eval { kind: "cp".into(), value: c * sign })
    };
    AnalysisLine {
        rank,
        mv: first,
        san,
        evaluation,
        depth: info.depth,
        seldepth: info.seldepth,
        nodes: info.nodes,
        nps: info.nps,
        pv: info.pv.clone(),
    }
}

fn new_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{n:032x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_info_line() {
        let (mpv, i) = parse_info(
            "info depth 18 seldepth 25 multipv 2 score cp -31 nodes 123456 nps 900000 time 100 pv e7e5 g1f3",
        )
        .unwrap();
        assert_eq!(mpv, 2);
        assert_eq!(i.depth, Some(18));
        assert_eq!(i.cp, Some(-31));
        assert_eq!(i.pv, vec!["e7e5", "g1f3"]);
        let (_, m) = parse_info("info depth 5 score mate -3 pv a1a2").unwrap();
        assert_eq!(m.mate, Some(-3));
    }

    #[test]
    fn eval_is_white_pov() {
        let b = parse_fen("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1").unwrap();
        let info = RawInfo { cp: Some(30), pv: vec!["e7e5".into()], depth: Some(10), ..Default::default() };
        let l = serialize_line(&b, 1, &info);
        assert_eq!(l.evaluation, Some(Eval { kind: "cp".into(), value: -30 }));
        assert_eq!(l.san.as_deref(), Some("e5"));
    }
}
