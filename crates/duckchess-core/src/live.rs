//! Vòng theo dõi trực tiếp: màn hình → dò bàn cờ → nhận diện → đẩy ván bằng nước hợp lệ (port rút gọn của `desktop/worker.py`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use shakmaty::Color;

use crate::chessx::*;
use crate::game::GameState;
use crate::highlight::*;
use crate::imgops::{resize_area, Img};
use crate::locate::{board_pattern_score, locate_board, BoardRegion};
use crate::vision::{Frame, Orientation, TemplateRecognizer};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LiveStatus {
    NoBoard,
    Stabilizing,
    NeedsCalibration,
    AutoCalibrated,
    NewGame,
    Unchanged,
    Advanced,
    Resynced,
    Rejected,
    Ambiguous,
    LowConfidence,
    Duplicate,
    Error,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveStep {
    pub status: LiveStatus,
    pub detail: Option<String>,
    pub moves_uci: Vec<String>,
    pub moves_san: Vec<String>,
    pub confidence: Option<f64>,
    pub region: Option<(usize, usize, usize)>,
}

impl LiveStep {
    fn new(status: LiveStatus) -> Self {
        Self { status, detail: None, moves_uci: vec![], moves_san: vec![], confidence: None, region: None }
    }
    fn detail(mut self, d: impl Into<String>) -> Self {
        self.detail = Some(d.into());
        self
    }
    pub fn changed_game(&self) -> bool {
        matches!(self.status, LiveStatus::Advanced | LiveStatus::Resynced | LiveStatus::NewGame | LiveStatus::AutoCalibrated)
    }
}

/// Hình chữ nhật (điểm ảnh của ảnh chụp) cần che đi trước khi dò bàn cờ, ví dụ cửa sổ của chính app.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExclRect {
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
}

/// Ảnh thu nhỏ của màn hình + vùng bàn cờ đang theo dõi (để người dùng kiểm tra app đang nhìn đâu).
#[derive(Clone)]
pub struct Preview {
    pub image: Img,
    pub screen_size: (usize, usize),
    pub region: Option<(usize, usize, usize)>,
    pub excluded: Vec<ExclRect>,
}

pub type SharedExclusions = Arc<Mutex<Vec<ExclRect>>>;
pub type SharedPreview = Arc<Mutex<Option<Preview>>>;

fn mask_exclusions(screen: &Img, rects: &[ExclRect]) -> Option<Img> {
    if rects.is_empty() {
        return None;
    }
    let mut out = screen.clone();
    for r in rects {
        let x0 = r.x.clamp(0, screen.w as i64) as usize;
        let y0 = r.y.clamp(0, screen.h as i64) as usize;
        let x1 = (r.x + r.w).clamp(0, screen.w as i64) as usize;
        let y1 = (r.y + r.h).clamp(0, screen.h as i64) as usize;
        for y in y0..y1 {
            for x in x0..x1 {
                out.px[y * screen.w + x] = [40, 40, 40];
            }
        }
    }
    Some(out)
}

pub struct LiveEngine {
    pub recognizer: TemplateRecognizer,
    pub game: Arc<GameState>,
    region: Option<BoardRegion>,
    prev_gray: Option<Vec<f32>>,
    stable: u32,
    last_processed: Option<Vec<f32>>,
    reject_streak: u32,
    pub stable_frames: u32,
    pub stable_threshold: f64,
    pub min_confidence: f64,
    pub exclusions: SharedExclusions,
    pub preview: SharedPreview,
}

fn gray96(img: &Img) -> Vec<f32> {
    let src: Vec<f32> = img.px.iter().flat_map(|p| [p[0] as f32, p[1] as f32, p[2] as f32]).collect();
    resize_area(&src, img.w, img.h, 3, 96, 96)
        .chunks_exact(3)
        .map(|c| ((c[0] * 4899.0 + c[1] * 9617.0 + c[2] * 1868.0) / 16384.0).round())
        .collect()
}

fn mean_abs_diff(a: &[f32], b: &[f32]) -> f64 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs() as f64).sum::<f64>() / a.len() as f64
}

/// Hai khung được coi là ổn định nếu độ lệch trung bình và độ lệch lớn nhất theo ô 12×12 đều nhỏ.
fn frames_stable(a: &[f32], b: &[f32], threshold: f64) -> bool {
    if mean_abs_diff(a, b) > threshold {
        return false;
    }
    let tile_limit = 2.5f64.max(threshold * 1.8);
    for ty in 0..8 {
        for tx in 0..8 {
            let mut sum = 0f64;
            for y in 0..12 {
                for x in 0..12 {
                    let i = (ty * 12 + y) * 96 + tx * 12 + x;
                    sum += (a[i] - b[i]).abs() as f64;
                }
            }
            if sum / 144.0 > tile_limit {
                return false;
            }
        }
    }
    true
}

impl LiveEngine {
    pub fn new(recognizer: TemplateRecognizer, game: Arc<GameState>, stable_frames: u32, stable_threshold: f64, min_confidence: f64) -> Self {
        Self { recognizer, game, region: None, prev_gray: None, stable: 0, last_processed: None, reject_streak: 0, stable_frames, stable_threshold, min_confidence, exclusions: Arc::new(Mutex::new(vec![])), preview: Arc::new(Mutex::new(None)) }
    }

    pub fn region(&self) -> Option<BoardRegion> {
        self.region
    }
    pub fn reset_tracking(&mut self) {
        self.region = None;
        self.prev_gray = None;
        self.stable = 0;
        self.last_processed = None;
        self.reject_streak = 0;
    }

    fn ensure_region(&mut self, screen: &Img) -> Option<BoardRegion> {
        if let Some(r) = self.region {
            if r.left + r.size <= screen.w && r.top + r.size <= screen.h && board_pattern_score(&r.crop(screen)) >= 1.8 {
                return Some(r);
            }
        }
        self.region = locate_board(screen);
        self.region
    }

    fn calibrate_start(&mut self, crop: &Img, orientation_hint: Orientation) -> Result<(), String> {
        self.recognizer.calibrate(crop, STARTING_FEN, orientation_hint).map_err(|e| e.to_string())?;
        self.game.reset(STARTING_FEN).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Xử lý một ảnh chụp màn hình (hoặc một vùng đã cắt).
    pub fn step(&mut self, screen: &Img) -> LiveStep {
        let rects = self.exclusions.lock().unwrap().clone();
        let masked = mask_exclusions(screen, &rects);
        let screen: &Img = masked.as_ref().unwrap_or(screen);
        let step = self.step_inner(screen);
        self.store_preview(screen, step.region, rects);
        step
    }

    fn store_preview(&self, screen: &Img, region: Option<(usize, usize, usize)>, excluded: Vec<ExclRect>) {
        let scale = (360.0 / screen.w.max(1) as f64).min(1.0);
        let (w, h) = (((screen.w as f64 * scale) as usize).max(1), ((screen.h as f64 * scale) as usize).max(1));
        let image = crate::imgops::resize_img(screen, w, h);
        *self.preview.lock().unwrap() = Some(Preview { image, screen_size: (screen.w, screen.h), region, excluded });
    }

    fn step_inner(&mut self, screen: &Img) -> LiveStep {
        let Some(region) = self.ensure_region(screen) else {
            self.prev_gray = None;
            return LiveStep::new(LiveStatus::NoBoard).detail("Chưa tìm thấy bàn cờ trên màn hình");
        };
        let mut out = LiveStep::new(LiveStatus::Stabilizing);
        out.region = Some((region.left, region.top, region.size));
        let crop = region.crop(screen);

        // Lọc khung hình ổn định.
        let g = gray96(&crop);
        match &self.prev_gray {
            Some(p) if frames_stable(&g, p, self.stable_threshold) => self.stable += 1,
            _ => self.stable = 1,
        }
        self.prev_gray = Some(g.clone());
        if self.stable < self.stable_frames {
            return out;
        }
        if let Some(last) = &self.last_processed {
            if mean_abs_diff(&g, last) < 0.05 {
                out.status = LiveStatus::Duplicate;
                return out;
            }
        }
        self.last_processed = Some(g);

        let frame = match Frame::new(&crop) {
            Ok(f) => f,
            Err(e) => return LiveStep { status: LiveStatus::Error, detail: Some(e.to_string()), ..out },
        };
        let start_like = check_standard_start(&frame);

        // Chưa hiệu chỉnh: thế khai cuộc chuẩn thì tự học giao diện.
        if !self.recognizer.calibrated() {
            if start_like {
                let ori = self.recognizer.orientation();
                return match self.calibrate_start(&crop, ori) {
                    Ok(()) => LiveStep { status: LiveStatus::AutoCalibrated, detail: Some("Tự hiệu chỉnh từ thế khai cuộc".into()), ..out },
                    Err(e) => LiveStep { status: LiveStatus::Error, detail: Some(e), ..out },
                };
            }
            return LiveStep { status: LiveStatus::NeedsCalibration, detail: Some("Hãy hiệu chỉnh hoặc bắt đầu ván mới (thế khai cuộc)".into()), ..out };
        }

        // Ván mới: thế khai cuộc chuẩn xuất hiện trong khi ván cũ đã đi.
        let snap = self.game.snapshot();
        let at_start = snap.board_fen == "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR";
        if start_like && !at_start {
            self.recognizer.select_best_theme(&crop);
            let ori = self.recognizer.orientation();
            if self.calibrate_start(&crop, ori).is_ok() {
                self.reject_streak = 0;
                return LiveStep { status: LiveStatus::NewGame, detail: Some("Phát hiện ván mới".into()), ..out };
            }
        }

        let ori = self.recognizer.orientation();
        let rec = match self.recognizer.recognize_frame(&frame) {
            Ok(r) => r,
            Err(e) => return LiveStep { status: LiveStatus::Error, detail: Some(e.to_string()), ..out },
        };
        out.confidence = Some(rec.confidence);
        let highlighted = infer_highlighted_squares(&frame, ori);

        let rc = match self.game.reconcile_piece_placement(&rec.board_fen, 0, highlighted, 2) {
            Ok(r) => r,
            Err(e) => return LiveStep { status: LiveStatus::Error, detail: Some(e.to_string()), ..out },
        };
        let mut result = rc;
        if !matches!(result.status.as_str(), "advanced" | "unchanged") {
            // Đường dự phòng: chỉ dựa vào ô có quân (bền với quân cờ đọc sai loại).
            if let Ok(occ) = self.recognizer.recognize_occupancy_frame(&frame) {
                let r2 = self.game.reconcile_occupancy(occ.occupied, highlighted, Some(&rec.board_fen), 6, 4, Some(80.0), 2);
                if matches!(r2.status.as_str(), "advanced" | "unchanged") {
                    result = r2;
                }
            }
        }

        match result.status.as_str() {
            "advanced" => {
                self.reject_streak = 0;
                LiveStep { status: LiveStatus::Advanced, detail: result.detail, moves_uci: result.moves_uci, moves_san: result.moves_san, ..out }
            }
            "unchanged" => {
                self.reject_streak = 0;
                // Sửa lượt đi dựa vào ô tô sáng độc lập với loại quân.
                if let (Ok(occ), Ok(colors)) = (self.recognizer.recognize_occupancy_frame(&frame), self.recognizer.recognize_piece_colors_frame(&frame)) {
                    if let Some((uci, mover)) = infer_highlighted_transition(&frame, ori, occ.occupied, colors.white, colors.black) {
                        let s = self.game.snapshot();
                        let turn_now = if s.turn == "white" { Color::White } else { Color::Black };
                        if turn_now == mover && s.board_fen == rec.board_fen {
                            if self.game.correct_turn_from_highlight(&s.board_fen, !mover, &uci).is_ok() {
                                return LiveStep { status: LiveStatus::Resynced, detail: Some("Đã sửa lượt đi theo ô tô sáng".into()), ..out };
                            }
                        }
                    }
                }
                LiveStep { status: LiveStatus::Unchanged, ..out }
            }
            other => {
                if rec.confidence < self.min_confidence {
                    return LiveStep { status: LiveStatus::LowConfidence, detail: Some("Độ tin cậy nhận diện thấp".into()), ..out };
                }
                self.reject_streak += 1;
                // Thử giao diện khác đã học rồi phục hồi từ bố trí ổn định.
                if self.reject_streak == 2 && self.recognizer.select_best_theme(&crop) {
                    return LiveStep { status: LiveStatus::Stabilizing, detail: Some("Đã đổi sang giao diện bàn cờ khác".into()), ..out };
                }
                if self.reject_streak >= 4 {
                    let transition = match (self.recognizer.recognize_occupancy_frame(&frame), self.recognizer.recognize_piece_colors_frame(&frame)) {
                        (Ok(o), Ok(c)) => infer_highlighted_transition(&frame, ori, o.occupied, c.white, c.black),
                        _ => None,
                    };
                    let turn = match &transition {
                        Some((_, mover)) => !*mover,
                        None => if self.game.snapshot().turn == "white" { Color::White } else { Color::Black },
                    };
                    let last = transition.as_ref().map(|t| t.0.as_str());
                    if self.game.resync_piece_placement(&rec.board_fen, turn, last).is_ok() {
                        self.reject_streak = 0;
                        return LiveStep { status: LiveStatus::Resynced, detail: Some("Đã đồng bộ lại từ bố trí quân ổn định".into()), ..out };
                    }
                }
                let st = if other == "ambiguous" { LiveStatus::Ambiguous } else { LiveStatus::Rejected };
                LiveStep { status: st, detail: result.detail, ..out }
            }
        }
    }
}

/// Chạy vòng theo dõi ở thread nền: chụp màn hình định kỳ và gọi `on_step`.
pub struct LiveRunner {
    stop: Arc<AtomicBool>,
    handle: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl LiveRunner {
    pub fn start(
        engine: Arc<Mutex<LiveEngine>>,
        monitor: usize,
        interval: Duration,
        on_step: impl Fn(LiveStep) + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::Builder::new()
            .name("duckchess-live".into())
            .spawn(move || {
                while !flag.load(Ordering::SeqCst) {
                    let started = Instant::now();
                    match crate::capture::grab_monitor(monitor) {
                        Ok(img) => {
                            let step = engine.lock().unwrap().step(&img);
                            on_step(step);
                        }
                        Err(e) => {
                            on_step(LiveStep::new(LiveStatus::Error).detail(e));
                            std::thread::sleep(Duration::from_secs(1));
                        }
                    }
                    let elapsed = started.elapsed();
                    if elapsed < interval {
                        std::thread::sleep(interval - elapsed);
                    }
                }
            })
            .ok();
        Self { stop, handle: Mutex::new(handle) }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.lock().unwrap().take() {
            let _ = h.join();
        }
    }
}

impl Drop for LiveRunner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}
