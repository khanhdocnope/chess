#![windows_subsystem = "windows"]
//! DuckChess desktop GUI (egui) — port giao diện PySide6 bản gốc.
//!
//! 3 tab: Theo dõi trực tiếp (chụp màn hình + nhận diện + reconcile + gợi ý nước),
//! Chơi từ ảnh chụp (kéo-thả / Ctrl+V / đường dẫn), Học & Chiến thuật (46 puzzle có giải thích).
//! Engine chạy trên thread riêng; không có Stockfish vẫn dùng engine dự phòng thuần Rust.

use duckchess::capture::{self, MonitorInfo, ScreenRegion};
use duckchess::config::{calibration_path, Settings};
use duckchess::engine::{
    delete_managed_stockfish, download_stockfish, managed_stockfish_path, AnalysisResult, Engine,
    Evaluation,
};
use duckchess::game::{
    fen_of, move_from_uci, move_squares, parse_fen, piece_char_at, sq_index, sq_name,
    square_from_index, GameState, STARTING_FEN,
};
use duckchess::openings;
use duckchess::sounds;
use duckchess::tactics;
use duckchess::updater::{self, UpdateInfo};
use duckchess::vision::{self, Recognition, Recognizer, StableFilter};
use eframe::egui::{self, Align2, Color32, FontFamily, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use image::{DynamicImage, RgbImage};
use shakmaty::{Chess, Color, Piece, Position, Square};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

const LIGHT_SQ: Color32 = Color32::from_rgb(240, 217, 181);
const DARK_SQ: Color32 = Color32::from_rgb(181, 136, 99);
const ELO_LEVELS: [(&str, Option<i32>); 5] = [
    ("Người mới (~1350)", Some(1350)),
    ("Trung bình (~1700)", Some(1700)),
    ("Khá (~2200)", Some(2200)),
    ("Cao thủ (~2600)", Some(2600)),
    ("Tối đa", None),
];

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Live,
    Image,
    Learn,
}

struct AnalysisRequestMsg {
    fen: String,
    movetime_ms: u32,
    multipv: u32,
    elo: Option<i32>,
}

enum AnalysisReply {
    Ok(Box<AnalysisResult>),
    Err(String),
}

fn glyph_for(ch: char) -> &'static str {
    match ch {
        'K' => "♔",
        'Q' => "♕",
        'R' => "♖",
        'B' => "♗",
        'N' => "♘",
        'P' => "♙",
        'k' => "♚",
        'q' => "♛",
        'r' => "♜",
        'b' => "♝",
        'n' => "♞",
        'p' => "♟",
        _ => "",
    }
}

fn piece_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("pieces".into()))
}

fn visual_to_square(vr: usize, vc: usize, orientation_white: bool) -> Square {
    let idx = if orientation_white {
        (7 - vr) * 8 + vc
    } else {
        vr * 8 + (7 - vc)
    };
    square_from_index(idx)
}

fn square_to_visual(sq: Square, orientation_white: bool) -> (usize, usize) {
    let idx = sq_index(sq);
    let rank = idx / 8;
    let file = idx % 8;
    if orientation_white {
        (7 - rank, file)
    } else {
        (rank, 7 - file)
    }
}

fn legal_targets(pos: &Chess, from: Square) -> HashSet<Square> {
    let mut out = HashSet::new();
    for mv in pos.legal_moves() {
        if mv.from() == Some(from) {
            out.insert(mv.to());
        }
    }
    out
}

fn try_move_uci(pos: &Chess, from: Square, to: Square) -> Option<String> {
    let base = format!("{}{}", sq_name(from), sq_name(to));
    if move_from_uci(pos, &base).is_some() {
        return Some(base);
    }
    let promo = format!("{base}q");
    if move_from_uci(pos, &promo).is_some() {
        return Some(promo);
    }
    None
}

fn board_crop_of(image: &DynamicImage) -> RgbImage {
    match vision::locate_board(image) {
        Some(region) => vision::crop_region(image, &region),
        None => image.to_rgb8(),
    }
}

fn eval_text(ev: &Evaluation) -> String {
    if ev.typ == "mate" {
        if ev.value > 0 {
            format!("Mate {}", ev.value)
        } else if ev.value < 0 {
            format!("Mate {}", ev.value)
        } else {
            "0.00".to_string()
        }
    } else {
        format!("{:+.2}", ev.value as f64 / 100.0)
    }
}

fn eval_white_fraction(ev: &Evaluation) -> f32 {
    if ev.typ == "mate" {
        return if ev.value > 0 { 0.995 } else { 0.005 };
    }
    let cp = ev.value.clamp(-1500, 1500) as f32;
    0.5 + 0.5 * (cp / 350.0).tanh()
}

fn sound_for_move(before: &Chess, uci: &str, after: &Chess, enabled: bool) {
    if !enabled {
        return;
    }
    if let Some(mv) = move_from_uci(before, uci) {
        sounds::play_sound(sounds::classify_move_sound(before, &mv, after));
    }
}

/// Vẽ bàn cờ, trả về ô được nhấp (nếu có).
#[allow(clippy::too_many_arguments)]
fn paint_board(
    ui: &mut egui::Ui,
    pos: &Chess,
    orientation_white: bool,
    selected: Option<Square>,
    targets: &HashSet<Square>,
    last_move: Option<(Square, Square)>,
    arrow: Option<(Square, Square)>,
    size: f32,
) -> Option<Square> {
    let side = size.max(160.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let painter = ui.painter().clone();
    let cell = side / 8.0;
    painter.rect_filled(rect, 0.0, Color32::from_rgb(60, 42, 28));

    let center_of = |sq: Square| -> Pos2 {
        let (vr, vc) = square_to_visual(sq, orientation_white);
        Pos2::new(
            rect.min.x + (vc as f32 + 0.5) * cell,
            rect.min.y + (vr as f32 + 0.5) * cell,
        )
    };

    for vr in 0..8 {
        for vc in 0..8 {
            let x = rect.min.x + vc as f32 * cell;
            let y = rect.min.y + vr as f32 * cell;
            let sq_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::splat(cell));
            let light = (vr + vc) % 2 == 0;
            painter.rect_filled(sq_rect, 0.0, if light { LIGHT_SQ } else { DARK_SQ });
            let sq = visual_to_square(vr, vc, orientation_white);
            if let Some((f, t)) = last_move {
                if sq == f || sq == t {
                    painter.rect_filled(
                        sq_rect,
                        0.0,
                        Color32::from_rgba_unmultiplied(255, 215, 90, 110),
                    );
                }
            }
        }
    }

    for vr in 0..8usize {
        for vc in 0..8usize {
            let sq = visual_to_square(vr, vc, orientation_white);
            let idx = sq_index(sq);
            let ch = piece_char_at(pos, idx);
            if ch == '.' {
                continue;
            }
            let c = center_of(sq);
            let glyph = glyph_for(ch);
            let font = piece_font(cell * 0.82);
            let white = ch.is_ascii_uppercase();
            let outline = if white { Color32::BLACK } else { Color32::WHITE };
            for (dx, dy) in [(1.2f32, 0.0f32), (-1.2, 0.0), (0.0, 1.2), (0.0, -1.2)] {
                painter.text(
                    Pos2::new(c.x + dx, c.y + dy),
                    Align2::CENTER_CENTER,
                    glyph,
                    font.clone(),
                    outline,
                );
            }
            painter.text(
                c,
                Align2::CENTER_CENTER,
                glyph,
                font,
                if white {
                    Color32::WHITE
                } else {
                    Color32::from_rgb(22, 22, 24)
                },
            );
        }
    }

    if let Some(sel) = selected {
        let (vr, vc) = square_to_visual(sel, orientation_white);
        let x = rect.min.x + vc as f32 * cell;
        let y = rect.min.y + vr as f32 * cell;
        let r = Rect::from_min_size(Pos2::new(x, y), Vec2::splat(cell));
        let stroke = Stroke::new(3.0, Color32::from_rgb(40, 180, 80));
        painter.line_segment([r.min, Pos2::new(r.max.x, r.min.y)], stroke);
        painter.line_segment([Pos2::new(r.max.x, r.min.y), r.max], stroke);
        painter.line_segment([r.max, Pos2::new(r.min.x, r.max.y)], stroke);
        painter.line_segment([Pos2::new(r.min.x, r.max.y), r.min], stroke);
    }

    for &t in targets.iter() {
        let c = center_of(t);
        let occupied = piece_char_at(pos, sq_index(t)) != '.';
        if occupied {
            painter.circle_stroke(
                c,
                cell * 0.42,
                Stroke::new(3.0, Color32::from_rgba_unmultiplied(40, 160, 70, 200)),
            );
        } else {
            painter.circle_filled(
                c,
                cell * 0.13,
                Color32::from_rgba_unmultiplied(40, 160, 70, 170),
            );
        }
    }

    if let Some((f, t)) = arrow {
        let a = center_of(f);
        let b = center_of(t);
        let color = Color32::from_rgba_unmultiplied(30, 160, 60, 210);
        let dir = (b - a).normalized();
        let end = b - dir * cell * 0.18;
        painter.line_segment([a, end], Stroke::new(cell * 0.16, color));
        let perp = Vec2::new(-dir.y, dir.x);
        let head = cell * 0.34;
        painter.line_segment(
            [end, end - dir * head + perp * head * 0.55],
            Stroke::new(cell * 0.16, color),
        );
        painter.line_segment(
            [end, end - dir * head - perp * head * 0.55],
            Stroke::new(cell * 0.16, color),
        );
        painter.circle_filled(end, cell * 0.10, color);
    }

    // Nhãn toạ độ: hàng theo cột trái, cột theo hàng dưới.
    let label_color = Color32::from_rgb(40, 30, 20);
    for i in 0..8 {
        let (file_s, rank_s) = if orientation_white {
            ((b'a' + i as u8) as char, (b'1' + (7 - i) as u8) as char)
        } else {
            ((b'a' + (7 - i) as u8) as char, (b'1' + i as u8) as char)
        };
        let fx = rect.min.x + (i as f32 + 0.92) * cell;
        let fy = rect.min.y + 7.92 * cell;
        painter.text(
            Pos2::new(fx, fy),
            Align2::CENTER_CENTER,
            file_s.to_string(),
            FontId::proportional(11.0),
            label_color,
        );
        let rx = rect.min.x + 0.08 * cell;
        let ry = rect.min.y + (i as f32 + 0.08) * cell;
        painter.text(
            Pos2::new(rx, ry),
            Align2::CENTER_CENTER,
            rank_s.to_string(),
            FontId::proportional(11.0),
            label_color,
        );
    }

    if response.clicked() {
        if let Some(p) = response.interact_pointer_pos() {
            let vc = ((p.x - rect.min.x) / cell).floor().clamp(0.0, 7.0) as usize;
            let vr = ((p.y - rect.min.y) / cell).floor().clamp(0.0, 7.0) as usize;
            return Some(visual_to_square(vr, vc, orientation_white));
        }
    }
    None
}

struct DuckApp {
    settings: Settings,
    tab: Tab,
    // Live
    game: GameState,
    recognizer: Recognizer,
    filter: StableFilter,
    monitors: Vec<MonitorInfo>,
    monitor_idx: usize,
    region_x: i32,
    region_y: i32,
    region_w: u32,
    region_h: u32,
    capturing: bool,
    capture_stop: Option<Arc<AtomicBool>>,
    capture_rx: Option<mpsc::Receiver<RgbImage>>,
    last_frame: Option<RgbImage>,
    last_recognition: Option<Recognition>,
    calib_fen: String,
    status_msg: String,
    selected_live: Option<Square>,
    // Image tab
    img_game: GameState,
    img_image: Option<DynamicImage>,
    img_recognition: Option<Recognition>,
    img_path: String,
    img_selected: Option<Square>,
    img_status: String,
    // Analysis
    engine_tx: mpsc::Sender<AnalysisRequestMsg>,
    engine_rx: mpsc::Receiver<AnalysisReply>,
    engine_name: String,
    using_stockfish: bool,
    stockfish_dl_rx: Option<mpsc::Receiver<Result<PathBuf, String>>>,
    stockfish_status: String,
    stockfish_delete_armed: bool,
    movetime_ms: u32,
    multipv: u32,
    elo_idx: usize,
    analysis: Option<AnalysisResult>,
    analysis_pending: bool,
    analysis_error: String,
    analysis_target: AnalysisTarget,
    opening_key: String,
    sound_enabled: bool,
    // Learn
    tactic_board: Chess,
    tactic_selected: Option<Square>,
    tactic_category: String,
    tactic_puzzle_id: String,
    tactic_step: usize,
    tactic_feedback: String,
    tactic_attempts: u32,
    // Update
    update_rx: Option<mpsc::Receiver<Result<Option<UpdateInfo>, String>>>,
    update_info: Option<UpdateInfo>,
    update_checked: bool,
}

#[derive(PartialEq, Clone, Copy)]
enum AnalysisTarget {
    Live,
    Image,
}

fn engine_display_name(engine: &Engine) -> String {
    format!(
        "{} {}",
        engine.backend_name(),
        engine
            .stockfish_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    )
    .trim()
    .to_string()
}

/// Khởi động thread worker sở hữu Engine; kênh cũ bị đóng khi sender bị thay thế.
fn spawn_engine_worker(engine: Engine) -> (mpsc::Sender<AnalysisRequestMsg>, mpsc::Receiver<AnalysisReply>) {
    let (req_tx, req_rx) = mpsc::channel::<AnalysisRequestMsg>();
    let (rep_tx, rep_rx) = mpsc::channel::<AnalysisReply>();
    std::thread::spawn(move || {
        while let Ok(req) = req_rx.recv() {
            let reply = match engine.analyze(&req.fen, req.movetime_ms, req.multipv, req.elo) {
                Ok(r) => AnalysisReply::Ok(Box::new(r)),
                Err(e) => AnalysisReply::Err(e),
            };
            if rep_tx.send(reply).is_err() {
                break;
            }
        }
    });
    (req_tx, rep_rx)
}

impl DuckApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        load_fonts(&cc.egui_ctx);
        let settings = Settings::from_env();
        let recognizer = Recognizer::load(&calibration_path());
        let monitors = capture::list_monitors().unwrap_or_default();
        let primary = monitors
            .iter()
            .position(|m| m.is_primary)
            .unwrap_or(0);
        let (rx0, ry0, rw0, rh0) = monitors
            .get(primary)
            .map(|m| (m.x, m.y, m.width, m.height))
            .unwrap_or((0, 0, 1280, 720));

        // Engine worker thread (sở hữu Engine).
        let engine = Engine::new(&settings, None);
        let using_stockfish = engine.using_stockfish();
        let engine_name = engine_display_name(&engine);
        let (req_tx, rep_rx) = spawn_engine_worker(engine);

        // Updater thread.
        let update_rx = if settings.update_check_enabled {
            let (tx, rx) = mpsc::channel();
            let repo = settings.update_repo.clone();
            let version = settings.app_version.clone();
            let timeout = settings.update_check_timeout_sec;
            std::thread::spawn(move || {
                let _ = tx.send(updater::fetch_latest_release(&repo, &version, timeout));
            });
            Some(rx)
        } else {
            None
        };

        let movetime = settings.default_movetime_ms;
        let multipv = settings.default_multipv;
        let stable_frames = settings.stable_frames;
        let stable_threshold = settings.stable_threshold;
        let calib_fen = STARTING_FEN.to_string();
        let game = GameState::default();
        let img_game = GameState::default();

        DuckApp {
            settings,
            tab: Tab::Live,
            game,
            recognizer,
            filter: StableFilter::new(stable_frames, stable_threshold),
            monitors,
            monitor_idx: primary,
            region_x: rx0,
            region_y: ry0,
            region_w: rw0.max(320),
            region_h: rh0.max(320),
            capturing: false,
            capture_stop: None,
            capture_rx: None,
            last_frame: None,
            last_recognition: None,
            calib_fen,
            status_msg: "Sẵn sàng. Chọn vùng màn hình rồi bấm Bắt đầu theo dõi.".to_string(),
            selected_live: None,
            img_game,
            img_image: None,
            img_recognition: None,
            img_path: String::new(),
            img_selected: None,
            img_status: "Kéo-thả ảnh vào cửa sổ, bấm Ctrl+V hoặc nhập đường dẫn ảnh.".to_string(),
            engine_tx: req_tx,
            engine_rx: rep_rx,
            engine_name,
            using_stockfish,
            stockfish_dl_rx: None,
            stockfish_status: String::new(),
            stockfish_delete_armed: false,
            movetime_ms: movetime,
            multipv,
            elo_idx: 3,
            analysis: None,
            analysis_pending: false,
            analysis_error: String::new(),
            analysis_target: AnalysisTarget::Live,
            opening_key: String::new(),
            sound_enabled: true,
            tactic_board: parse_fen(STARTING_FEN).expect("fen khởi đầu"),
            tactic_selected: None,
            tactic_category: String::new(),
            tactic_puzzle_id: String::new(),
            tactic_step: 0,
            tactic_feedback: String::new(),
            tactic_attempts: 0,
            update_rx,
            update_info: None,
            update_checked: false,
        }
    }

    fn elo(&self) -> Option<i32> {
        ELO_LEVELS.get(self.elo_idx).and_then(|(_, v)| *v)
    }

    fn trigger_analysis(&mut self, target: AnalysisTarget, fen: &str) {
        if self.analysis_pending {
            return;
        }
        self.analysis_target = target;
        self.analysis_pending = true;
        self.analysis_error.clear();
        let _ = self.engine_tx.send(AnalysisRequestMsg {
            fen: fen.to_string(),
            movetime_ms: self.movetime_ms.clamp(25, 5000),
            multipv: self.multipv.clamp(1, 5),
            elo: self.elo(),
        });
    }

    fn poll_analysis(&mut self) {
        loop {
            match self.engine_rx.try_recv() {
                Ok(AnalysisReply::Ok(mut r)) => {
                    self.analysis_pending = false;
                    if !self.opening_key.is_empty() {
                        r.suggestions = openings::apply_opening_preference(
                            &r.fen,
                            std::mem::take(&mut r.suggestions),
                            &self.opening_key,
                        );
                    }
                    self.analysis = Some(*r);
                }
                Ok(AnalysisReply::Err(e)) => {
                    self.analysis_pending = false;
                    self.analysis_error = e;
                }
                Err(_) => break,
            }
        }
    }

    fn poll_update(&mut self) {
        if let Some(rx) = &self.update_rx {
            if let Ok(res) = rx.try_recv() {
                self.update_checked = true;
                match res {
                    Ok(Some(info)) => self.update_info = Some(info),
                    _ => {}
                }
            }
        }
    }

    /// Thay engine worker bằng một bản mới (Stockfish vừa tải / vừa xóa).
    fn restart_engine(&mut self, explicit: Option<PathBuf>) {
        let engine = Engine::new(&self.settings, explicit);
        self.using_stockfish = engine.using_stockfish();
        self.engine_name = engine_display_name(&engine);
        let (tx, rx) = spawn_engine_worker(engine);
        self.engine_tx = tx;
        self.engine_rx = rx;
        self.analysis_pending = false;
        self.analysis = None;
        self.analysis_error.clear();
    }

    fn start_stockfish_download(&mut self) {
        if self.stockfish_dl_rx.is_some() {
            return;
        }
        self.stockfish_delete_armed = false;
        self.stockfish_status = "Đang tải Stockfish (vài chục MB), giữ nguyên cửa sổ…".to_string();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(download_stockfish());
        });
        self.stockfish_dl_rx = Some(rx);
    }

    fn poll_stockfish_download(&mut self) {
        if let Some(rx) = self.stockfish_dl_rx.take() {
            match rx.try_recv() {
                Ok(Ok(path)) => {
                    self.stockfish_status = format!("Đã tải Stockfish: {}", path.display());
                    self.restart_engine(Some(path));
                    let target = self.analysis_target;
                    let fen_now = match target {
                        AnalysisTarget::Live => self.game.snapshot().fen,
                        AnalysisTarget::Image => self.img_game.snapshot().fen,
                    };
                    self.trigger_analysis(target, &fen_now);
                }
                Ok(Err(e)) => {
                    self.stockfish_status = format!("Tải Stockfish thất bại: {e}");
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.stockfish_dl_rx = Some(rx);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.stockfish_status = "Luồng tải Stockfish bị ngắt.".to_string();
                }
            }
        }
    }

    fn start_capture(&mut self) {
        self.stop_capture();
        let region = ScreenRegion::new(self.region_x, self.region_y, self.region_w, self.region_h);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let (tx, rx) = mpsc::sync_channel::<RgbImage>(2);
        std::thread::spawn(move || loop {
            if stop_thread.load(Ordering::Relaxed) {
                break;
            }
            match capture::grab_region(&region) {
                Ok(img) => {
                    let _ = tx.try_send(img);
                }
                Err(_) => {}
            }
            std::thread::sleep(Duration::from_millis(100));
        });
        self.capture_stop = Some(stop);
        self.capture_rx = Some(rx);
        self.capturing = true;
        self.filter.reset();
        self.status_msg = "Đang theo dõi màn hình…".to_string();
    }

    fn stop_capture(&mut self) {
        if let Some(stop) = self.capture_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.capture_rx = None;
        self.capturing = false;
    }

    fn drain_capture(&mut self) {
        let Some(rx) = self.capture_rx.take() else { return };
        let mut latest: Option<RgbImage> = None;
        loop {
            match rx.try_recv() {
                Ok(img) => latest = Some(img),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        self.capture_rx = Some(rx);
        if let Some(img) = latest {
            self.last_frame = Some(img.clone());
            if self.filter.ingest(&img).is_some() {
                self.process_live_frame(img);
            }
        }
    }

    fn process_live_frame(&mut self, img: RgbImage) {
        let dyn_img = DynamicImage::ImageRgb8(img);
        let Some((rec, _region)) = self.recognizer.recognize_full(&dyn_img) else {
            self.status_msg = "Không định vị được bàn cờ trong khung hình.".to_string();
            return;
        };
        self.last_recognition = Some(rec.clone());
        if rec.confidence < self.settings.min_recognition_confidence {
            self.status_msg = format!(
                "Nhận diện chưa chắc chắn ({:.0}%). Hãy hiệu chỉnh lại nếu thế cờ không khớp.",
                rec.confidence * 100.0
            );
            // Vẫn thử reconcile chỉ-khi-occupancy; reconcile tự nó sẽ từ chối nếu không khớp.
        }
        let before = self.game.board().clone();
        let before_fen = fen_of(&before);
        let result = match self
            .game
            .reconcile_piece_placement(&rec.board_fen, 2, rec.highlighted, 3)
        {
            Ok(r) if r.status == "rejected" || r.status == "ambiguous" => self
                .game
                .reconcile_occupancy(
                    rec.occupied,
                    rec.highlighted,
                    Some(&rec.board_fen),
                    4,
                    3,
                    Some(250.0),
                    1,
                )
                .unwrap_or(r),
            Ok(r) => r,
            Err(_) => return,
        };
        match result.status.as_str() {
            "advanced" => {
                if let Some(uci) = &result.move_uci {
                    sound_for_move(&before, uci, self.game.board(), self.sound_enabled);
                }
                if let Some(d) = &result.detail {
                    self.status_msg = d.clone();
                } else {
                    self.status_msg = format!(
                        "Đã đi: {}",
                        result.move_san.as_deref().unwrap_or("?")
                    );
                }
                let fen_now = self.game.snapshot().fen;
                self.selected_live = None;
                self.trigger_analysis(AnalysisTarget::Live, &fen_now);
            }
            "unchanged" => {
                self.status_msg = "Thế cờ không đổi.".to_string();
            }
            other => {
                let _ = before_fen;
                self.status_msg = format!(
                    "Chưa khớp được nước hợp lệ ({other}). {}",
                    result.detail.as_deref().unwrap_or("")
                );
            }
        }
    }

    fn calibrate_from(&mut self, image: &DynamicImage) {
        let crop = board_crop_of(image);
        let white = self.recognizer.orientation_white;
        self.recognizer.calibrate(&crop, &self.calib_fen, white);
        if let Err(e) = self.recognizer.save(&calibration_path()) {
            self.status_msg = format!("Không lưu được hiệu chỉnh: {e}");
        } else {
            self.status_msg = format!(
                "Đã hiệu chỉnh ({} lớp, {} mẫu).",
                self.recognizer.class_count(),
                self.recognizer.sample_count()
            );
        }
        if let Ok(snap) = self.game.reset(&self.calib_fen) {
            self.filter.reset();
            self.trigger_analysis(AnalysisTarget::Live, &snap.fen);
        }
    }

    fn set_image(&mut self, img: DynamicImage) {
        self.img_image = Some(img);
        self.img_recognition = None;
        self.img_selected = None;
        self.img_status = "Đã nạp ảnh. Bấm Nhận diện để đọc bàn cờ.".to_string();
        self.tab = Tab::Image;
    }

    fn recognize_image(&mut self) {
        let Some(img) = self.img_image.clone() else {
            self.img_status = "Chưa có ảnh.".to_string();
            return;
        };
        match self.recognizer.recognize_full(&img) {
            Some((rec, region)) => {
                self.img_status = format!(
                    "Nhận diện: {} (tin cậy {:.0}%, vùng x={} y={} size={})",
                    rec.board_fen,
                    rec.confidence * 100.0,
                    region.x,
                    region.y,
                    region.size
                );
                self.img_recognition = Some(rec);
            }
            None => {
                self.img_status = "Không tìm thấy bàn cờ trong ảnh.".to_string();
            }
        }
    }

    fn sync_image_to_game(&mut self) {
        let Some(rec) = self.img_recognition.clone() else {
            self.img_status = "Hãy nhận diện ảnh trước.".to_string();
            return;
        };
        let white = self.recognizer.orientation_white;
        let hl_uci = rec.highlighted.map(|(f, t)| format!("{}{}", sq_name(f), sq_name(t)));
        // Lượt đi suy từ highlight nếu có, ngược lại giữ lượt của ván ảnh hiện tại.
        let turn_white = if hl_uci.is_some() {
            !self.img_game.snapshot().turn.contains("white")
        } else {
            self.img_game.snapshot().turn == "white" || white
        };
        match self
            .img_game
            .resync_piece_placement(&rec.board_fen, turn_white, hl_uci.as_deref())
        {
            Ok(snap) => {
                self.img_status = format!("Đã đồng bộ vào ván ảnh: {}", snap.fen);
                self.trigger_analysis(AnalysisTarget::Image, &snap.fen);
            }
            Err(e) => {
                self.img_status = format!("Thế nhận diện không hợp lệ: {e}");
            }
        }
    }

    fn handle_board_click_live(&mut self, clicked: Square) {
        let pos = self.game.board().clone();
        if let Some(sel) = self.selected_live {
            if sel == clicked {
                self.selected_live = None;
                return;
            }
            if let Some(uci) = try_move_uci(&pos, sel, clicked) {
                let before = pos.clone();
                match self.game.apply_uci(&uci) {
                    Ok(snap) => {
                        sound_for_move(&before, &uci, self.game.board(), self.sound_enabled);
                        self.selected_live = None;
                        self.trigger_analysis(AnalysisTarget::Live, &snap.fen);
                        return;
                    }
                    Err(e) => self.status_msg = e,
                }
            }
        }
        let piece = pos.board().piece_at(clicked);
        if piece.map(|p| p.color) == Some(pos.turn()) {
            self.selected_live = Some(clicked);
        } else {
            self.selected_live = None;
        }
    }

    fn handle_board_click_image(&mut self, clicked: Square) {
        let pos = self.img_game.board().clone();
        if let Some(sel) = self.img_selected {
            if sel == clicked {
                self.img_selected = None;
                return;
            }
            if let Some(uci) = try_move_uci(&pos, sel, clicked) {
                let before = pos.clone();
                match self.img_game.apply_uci(&uci) {
                    Ok(snap) => {
                        sound_for_move(&before, &uci, self.img_game.board(), self.sound_enabled);
                        self.img_selected = None;
                        self.img_status = format!("Đã đi {}", uci);
                        self.trigger_analysis(AnalysisTarget::Image, &snap.fen);
                        return;
                    }
                    Err(e) => self.img_status = e,
                }
            }
        }
        let piece = pos.board().piece_at(clicked);
        if piece.map(|p| p.color) == Some(pos.turn()) {
            self.img_selected = Some(clicked);
        } else {
            self.img_selected = None;
        }
    }

    fn load_tactic(&mut self, id: &str) {
        let Some(p) = tactics::puzzle_by_id(id) else { return };
        self.tactic_puzzle_id = id.to_string();
        self.tactic_board = parse_fen(&p.fen).unwrap_or_else(|_| parse_fen(STARTING_FEN).unwrap());
        self.tactic_step = 0;
        self.tactic_attempts = 0;
        self.tactic_selected = None;
        self.tactic_feedback = format!(
            "{} — {} ({}). Hãy đi nước đầu tiên.",
            p.title, p.category, p.difficulty
        );
    }

    fn handle_tactic_click(&mut self, clicked: Square) {
        let Some(p) = tactics::puzzle_by_id(&self.tactic_puzzle_id.clone()).cloned() else {
            return;
        };
        if self.tactic_step >= p.solution.len() {
            return;
        }
        let pos = self.tactic_board.clone();
        if let Some(sel) = self.tactic_selected {
            if sel == clicked {
                self.tactic_selected = None;
                return;
            }
            if let Some(uci) = try_move_uci(&pos, sel, clicked) {
                let expected = &p.solution[self.tactic_step];
                if &uci == expected {
                    let explain = tactics::explain_tactic_move(&p, self.tactic_step);
                    if let Some(mv) = move_from_uci(&pos, &uci) {
                        if let Ok(next) = pos.clone().play(&mv) {
                            sound_for_move(&pos, &uci, &next, self.sound_enabled);
                            self.tactic_board = next;
                        }
                    }
                    self.tactic_step += 1;
                    self.tactic_selected = None;
                    self.tactic_attempts = 0;
                    self.tactic_feedback = if self.tactic_step >= p.solution.len() {
                        format!("Hoàn thành! {explain}")
                    } else {
                        explain
                    };
                    return;
                }
                self.tactic_attempts += 1;
                self.tactic_feedback = if self.tactic_attempts >= 2 {
                    format!("Chưa đúng. Gợi ý: {}", p.hint)
                } else {
                    "Nước đó chưa đúng ý đồ bài tập — thử lại.".to_string()
                };
                self.tactic_selected = None;
                return;
            }
            self.tactic_selected = None;
        }
        let piece = pos.board().piece_at(clicked);
        if piece.map(|pl: Piece| pl.color) == Some(pos.turn()) {
            self.tactic_selected = Some(clicked);
        }
    }

    fn apply_solution_step(&mut self) {
        let Some(p) = tactics::puzzle_by_id(&self.tactic_puzzle_id.clone()).cloned() else {
            return;
        };
        if self.tactic_step >= p.solution.len() {
            return;
        }
        let uci = p.solution[self.tactic_step].clone();
        let explain = tactics::explain_tactic_move(&p, self.tactic_step);
        if let Some(mv) = move_from_uci(&self.tactic_board, &uci) {
            if let Ok(next) = self.tactic_board.clone().play(&mv) {
                self.tactic_board = next;
            }
        }
        self.tactic_step += 1;
        self.tactic_selected = None;
        self.tactic_feedback = explain;
    }

    fn ui_live(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button(if self.capturing { "■ Dừng" } else { "▶ Bắt đầu theo dõi" }).clicked() {
                if self.capturing {
                    self.stop_capture();
                    self.status_msg = "Đã dừng theo dõi.".to_string();
                } else {
                    self.start_capture();
                }
            }
            ui.separator();
            ui.label("Màn hình:");
            let labels: Vec<String> = self
                .monitors
                .iter()
                .map(|m| format!("{} ({}×{}, x={}, y={})", m.name, m.width, m.height, m.x, m.y))
                .collect();
            if labels.is_empty() {
                ui.label("(không đọc được màn hình)");
            } else {
                let cur = labels.get(self.monitor_idx).cloned().unwrap_or_default();
                egui::ComboBox::from_id_salt("monitor")
                    .selected_text(cur)
                    .show_ui(ui, |ui| {
                        for (i, l) in labels.iter().enumerate() {
                            if ui.selectable_value(&mut self.monitor_idx, i, l).clicked() {
                                if let Some(m) = self.monitors.get(i) {
                                    self.region_x = m.x;
                                    self.region_y = m.y;
                                    self.region_w = m.width;
                                    self.region_h = m.height;
                                }
                            }
                        }
                    });
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Vùng chụp (x, y, rộng, cao):");
            ui.add(egui::DragValue::new(&mut self.region_x).speed(4.0));
            ui.add(egui::DragValue::new(&mut self.region_y).speed(4.0));
            ui.add(egui::DragValue::new(&mut self.region_w).speed(4.0).range(160..=4096));
            ui.add(egui::DragValue::new(&mut self.region_h).speed(4.0).range(160..=4096));
            ui.separator();
            ui.checkbox(&mut self.recognizer.orientation_white, "Bàn nhìn từ Trắng");
            ui.checkbox(&mut self.sound_enabled, "Âm thanh");
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Hiệu chỉnh theo khung hình hiện tại").clicked() {
                if let Some(frame) = self.last_frame.clone() {
                    let img = DynamicImage::ImageRgb8(frame);
                    self.calibrate_from(&img);
                } else {
                    self.status_msg = "Chưa có khung hình — hãy bắt đầu theo dõi trước.".to_string();
                }
            }
            if ui.button("Hiệu chỉnh thế xuất phát").clicked() {
                if let Some(frame) = self.last_frame.clone() {
                    self.calib_fen = STARTING_FEN.to_string();
                    let img = DynamicImage::ImageRgb8(frame);
                    self.calibrate_from(&img);
                } else {
                    self.status_msg = "Chưa có khung hình — hãy bắt đầu theo dõi trước.".to_string();
                }
            }
            ui.label(format!(
                "Trạng thái nhận diện: {}",
                if self.recognizer.calibrated { "đã hiệu chỉnh" } else { "chưa hiệu chỉnh" }
            ));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("FEN hiệu chỉnh:");
            ui.add(
                egui::TextEdit::singleline(&mut self.calib_fen)
                    .desired_width(420.0)
                    .hint_text(STARTING_FEN),
            );
        });
        ui.separator();
        // Tính cỡ bàn từ vùng còn trống của panel dọc bên ngoài (available_height
        // bên trong hàng ngang thường bị thu hẹp theo hàng đầu tiên).
        let avail0 = ui.available_size();
        let side_len = (avail0.x - 380.0).min(avail0.y - 120.0).clamp(300.0, 1200.0);
        ui.horizontal(|ui| {
            // Eval bar + board + side panel
            paint_eval_bar_elec(self, ui, side_len);
            let clicked = {
                let sel = self.selected_live;
                let targets = sel.map(|s| legal_targets(self.game.board(), s)).unwrap_or_default();
                let last = self.game.last_move_squares();
                let arrow = self.best_arrow();
                paint_board(ui, self.game.board(), self.recognizer.orientation_white, sel, &targets, last, arrow, side_len)
            };
            if let Some(sq) = clicked {
                self.handle_board_click_live(sq);
            }
            ui.vertical(|ui| {
                ui.set_width(300.0);
                self.ui_analysis_panel(ui);
            });
        });
        ui.label(&self.status_msg);
        if let Some(rec) = &self.last_recognition {
            ui.label(format!(
                "Nhận diện gần nhất: {} (tin cậy {:.0}%)",
                rec.board_fen,
                rec.confidence * 100.0
            ));
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Đặt lại thế xuất phát").clicked() {
                match self.game.reset(STARTING_FEN) {
                    Ok(snap) => {
                        self.selected_live = None;
                        self.filter.reset();
                        self.status_msg = "Đã đặt lại ván.".to_string();
                        self.trigger_analysis(AnalysisTarget::Live, &snap.fen);
                    }
                    Err(e) => self.status_msg = e,
                }
            }
            if ui.button("Sao chép PGN").clicked() {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    let _ = cb.set_text(self.game.pgn());
                    self.status_msg = "Đã chép PGN vào clipboard.".to_string();
                }
            }
            ui.label(format!("FEN: {}", self.game.snapshot().fen));
        });
    }

    fn ui_image(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Đường dẫn ảnh:");
            ui.add(egui::TextEdit::singleline(&mut self.img_path).desired_width(380.0));
            if ui.button("Nạp ảnh").clicked() {
                let p = self.img_path.trim().to_string();
                match image::open(&p) {
                    Ok(img) => self.set_image(img),
                    Err(e) => self.img_status = format!("Không mở được ảnh: {e}"),
                }
            }
            if ui.button("Dán từ clipboard (Ctrl+V)").clicked() {
                match capture::clipboard_image() {
                    Some(img) => self.set_image(img),
                    None => self.img_status = "Clipboard không có ảnh.".to_string(),
                }
            }
            if ui.button("Dùng khung hình live").clicked() {
                match self.last_frame.clone() {
                    Some(f) => self.set_image(DynamicImage::ImageRgb8(f)),
                    None => self.img_status = "Chưa có khung hình live.".to_string(),
                }
            }
        });
        ui.label("Kéo-thả file ảnh (.png/.jpg) vào cửa sổ này, hoặc nhấn Ctrl+V.");
        ui.horizontal_wrapped(|ui| {
            if ui.button("Nhận diện ảnh").clicked() {
                self.recognize_image();
            }
            if ui.button("Đồng bộ vào ván").clicked() {
                self.sync_image_to_game();
            }
            ui.checkbox(&mut self.recognizer.orientation_white, "Bàn nhìn từ Trắng");
            if ui.button("Hiệu chỉnh bằng ảnh này").clicked() {
                if let Some(img) = self.img_image.clone() {
                    self.calibrate_from(&img);
                }
            }
        });
        ui.label(&self.img_status);
        ui.separator();
        let avail0 = ui.available_size();
        let side_len = (avail0.x - 380.0).min(avail0.y - 120.0).clamp(300.0, 1200.0);
        ui.horizontal(|ui| {
            let clicked = {
                let sel = self.img_selected;
                let targets = sel.map(|s| legal_targets(self.img_game.board(), s)).unwrap_or_default();
                let last = self.img_game.last_move_squares();
                paint_board(ui, self.img_game.board(), self.recognizer.orientation_white, sel, &targets, last, None, side_len)
            };
            if let Some(sq) = clicked {
                self.handle_board_click_image(sq);
            }
            ui.vertical(|ui| {
                ui.set_width(300.0);
                self.ui_analysis_panel(ui);
            });
        });
        if let Some(img) = &self.img_image {
            ui.label(format!("Ảnh: {}×{}", img.width(), img.height()));
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Đặt lại thế xuất phát").clicked() {
                let _ = self.img_game.reset(STARTING_FEN);
                self.img_selected = None;
            }
            ui.label(format!("Ván ảnh: {}", self.img_game.snapshot().fen));
        });
    }

    fn ui_learn(&mut self, ui: &mut egui::Ui) {
        // Lọc theo nhóm
        let mut cats: Vec<String> = vec![String::new()];
        cats.extend(tactics::categories().iter().cloned());
        let cur_label = if self.tactic_category.is_empty() {
            "Tất cả".to_string()
        } else {
            self.tactic_category.clone()
        };
        ui.horizontal_wrapped(|ui| {
            ui.label("Nhóm:");
            egui::ComboBox::from_id_salt("tactic_cat")
                .selected_text(cur_label)
                .show_ui(ui, |ui| {
                    for c in &cats {
                        let label = if c.is_empty() { "Tất cả" } else { c.as_str() };
                        ui.selectable_value(&mut self.tactic_category, c.clone(), label);
                    }
                });
            ui.label(format!("{} bài tập", tactics::puzzles().len()));
        });
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(250.0);
                egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                    for p in tactics::puzzles().iter() {
                        if !self.tactic_category.is_empty() && p.category != self.tactic_category {
                            continue;
                        }
                        if ui
                            .selectable_label(self.tactic_puzzle_id == p.id, format!("{} — {}", p.title, p.difficulty))
                            .clicked()
                        {
                            self.load_tactic(&p.id);
                        }
                    }
                });
            });
            ui.separator();
            ui.vertical(|ui| {
                if let Some(p) = tactics::puzzle_by_id(&self.tactic_puzzle_id.clone()).cloned() {
                    let white = p.orientation != "black";
                    let avail = ui.available_size();
                    let side_len = (avail.y.max(240.0)).min(560.0).max(240.0);
                    let clicked = {
                        let sel = self.tactic_selected;
                        let targets = sel.map(|s| legal_targets(&self.tactic_board, s)).unwrap_or_default();
                        paint_board(ui, &self.tactic_board, white, sel, &targets, None, None, side_len)
                    };
                    if let Some(sq) = clicked {
                        self.handle_tactic_click(sq);
                    }
                    ui.label(format!("{} • {} • {}", p.title, p.category, p.difficulty));
                    ui.label(format!("Bước {}/{} — nhấn vào quân rồi ô đích.", self.tactic_step, p.solution.len()));
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Xem nước đúng").clicked() {
                            self.apply_solution_step();
                        }
                        if ui.button("Làm lại").clicked() {
                            self.load_tactic(&p.id.clone());
                        }
                        if ui.button("Gợi ý").clicked() {
                            self.tactic_feedback = format!("Gợi ý: {}", p.hint);
                        }
                    });
                    ui.label(&self.tactic_feedback);
                    ui.label(&p.explanation);
                } else {
                    ui.label("Chọn một bài tập ở danh sách bên trái.");
                    let first = tactics::puzzles().first().map(|p| p.id.clone());
                    if let Some(id) = first {
                        if ui.button("Bắt đầu bài đầu tiên").clicked() {
                            self.load_tactic(&id);
                        }
                    }
                }
            });
        });
    }

    fn ui_analysis_panel(&mut self, ui: &mut egui::Ui) {
        ui.vertical(|ui| {
            ui.heading("Gợi ý của máy");
            ui.label(format!("Engine: {}", self.engine_name));
            ui.horizontal_wrapped(|ui| {
                if !self.using_stockfish {
                    if self.stockfish_dl_rx.is_some() {
                        ui.label("Đang tải Stockfish…");
                    } else if ui.button("Tải Stockfish").clicked() {
                        self.start_stockfish_download();
                    }
                }
                if managed_stockfish_path().is_file() {
                    let label = if self.stockfish_delete_armed {
                        "Chắc chắn xóa? Bấm lại để xóa"
                    } else {
                        "Xóa Stockfish đã tải"
                    };
                    if ui.button(label).clicked() {
                        if self.stockfish_delete_armed {
                            self.stockfish_delete_armed = false;
                            match delete_managed_stockfish() {
                                Ok(()) => {
                                    self.stockfish_status =
                                        "Đã xóa Stockfish đã tải. Đang dùng engine dự phòng (hoặc Stockfish hệ thống nếu có).".to_string();
                                    self.restart_engine(None);
                                }
                                Err(e) => {
                                    self.stockfish_status = format!("Xóa Stockfish thất bại: {e}");
                                }
                            }
                        } else {
                            self.stockfish_delete_armed = true;
                        }
                    }
                }
            });
            if !self.stockfish_status.is_empty() {
                ui.label(&self.stockfish_status);
            }
            if self.analysis_pending {
                ui.label("Đang phân tích…");
            }
            if !self.analysis_error.is_empty() {
                ui.label(format!("Lỗi engine: {}", self.analysis_error));
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Thời gian:");
                ui.add(egui::Slider::new(&mut self.movetime_ms, 25..=2000).text("ms"));
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Độ sâu:");
                ui.add(egui::Slider::new(&mut self.multipv, 1..=5));
                ui.label("Mức máy:");
                let cur = ELO_LEVELS.get(self.elo_idx).map(|(l, _)| *l).unwrap_or("");
                egui::ComboBox::from_id_salt("elo")
                    .selected_text(cur)
                    .show_ui(ui, |ui| {
                        for (i, (label, _)) in ELO_LEVELS.iter().enumerate() {
                            ui.selectable_value(&mut self.elo_idx, i, *label);
                        }
                    });
            });
            // Chọn khai cuộc theo lượt
            let turn_white = match self.analysis_target {
                AnalysisTarget::Live => self.game.snapshot().turn == "white",
                AnalysisTarget::Image => self.img_game.snapshot().turn == "white",
            };
            let entries = if turn_white {
                openings::white_openings().to_vec()
            } else {
                openings::black_openings().to_vec()
            };
            ui.horizontal_wrapped(|ui| {
                ui.label("Khai cuộc:");
                let cur = entries
                    .iter()
                    .find(|e| e.key == self.opening_key)
                    .map(|e| e.label.clone())
                    .unwrap_or_else(|| "Không chọn".to_string());
                egui::ComboBox::from_id_salt("opening")
                    .selected_text(cur)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(self.opening_key.is_empty(), "Không chọn").clicked() {
                            self.opening_key.clear();
                        }
                        for e in entries.iter() {
                            if ui
                                .selectable_label(self.opening_key == e.key, &e.label)
                                .clicked()
                            {
                                self.opening_key = e.key.clone();
                            }
                        }
                    });
            });
            if openings::warning_keys().iter().any(|k| k == &self.opening_key) {
                ui.label("Lưu ý: biến khai cuộc này trong sách gốc có cảnh báo (bẫy phổ biến).");
            }
            let fen_now = match self.analysis_target {
                AnalysisTarget::Live => self.game.snapshot().fen,
                AnalysisTarget::Image => self.img_game.snapshot().fen,
            };
            if ui.button("Phân tích ngay").clicked() {
                self.analysis_pending = false;
                self.trigger_analysis(self.analysis_target, &fen_now);
            }
            ui.separator();
            if let Some(r) = &self.analysis {
                if let Some(ev) = &r.evaluation {
                    ui.label(format!("Đánh giá: {} ({})", eval_text(ev), r.engine_name));
                }
                if !r.best_move_quality.is_empty() {
                    ui.label(format!("Chất lượng nước tốt nhất: {}", r.best_move_quality));
                }
                if let Some(reason) = &r.quality_reason {
                    ui.label(reason);
                }
                if let Some(bm) = &r.best_move {
                    ui.label(format!(
                        "Nước tốt nhất: {}",
                        r.san.as_deref().unwrap_or(bm.as_str())
                    ));
                }
                ui.separator();
                for s in &r.suggestions {
                    let cat = match s.category.as_str() {
                        "brilliant" => "Hay!!",
                        "best" => "Tốt nhất",
                        _ => "Tốt",
                    };
                    let san_txt = s.san.as_deref().unwrap_or(&s.move_uci);
                    ui.label(format!("• {} — {} ({})", san_txt, s.move_uci, cat));
                    if let Some(ev) = &s.evaluation {
                        ui.label(format!("   {}", eval_text(ev)));
                    }
                    if let Some(reason) = &s.reason {
                        ui.label(format!("   {reason}"));
                    }
                }
                if r.suggestions.is_empty() && !r.pv.is_empty() {
                    ui.label(format!("PV: {}", r.pv.join(" ")));
                }
                for line in &r.lines {
                    if let (Some(m), Some(san)) = (&line.move_uci, &line.san) {
                        ui.label(format!("{}. {} ({})", line.rank, san, m));
                    }
                }
            } else {
                ui.label("Chưa có kết quả phân tích.");
            }
        });
    }

    fn best_arrow(&self) -> Option<(Square, Square)> {
        let r = self.analysis.as_ref()?;
        let bm = r.best_move.as_ref()?;
        let pos = self.game.board();
        let mv = move_from_uci(pos, bm)?;
        let (f, t) = move_squares(&mv);
        f.map(|f| (f, t))
    }
}

fn paint_eval_bar_elec(app: &DuckApp, ui: &mut egui::Ui, height: f32) {
    // Dùng lại widget thanh đánh giá đơn giản (phần đánh giá nằm ở panel phải).
    ui.add_space(8.0);
    let (rect, _resp) = ui.allocate_exact_size(Vec2::new(22.0, height), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 2.0, Color32::from_rgb(35, 35, 40));
    let frac = app
        .analysis
        .as_ref()
        .and_then(|r| r.evaluation.as_ref())
        .map(eval_white_fraction)
        .unwrap_or(0.5);
    let white_h = rect.height() * frac;
    painter.rect_filled(
        Rect::from_min_size(
            Pos2::new(rect.min.x, rect.min.y + rect.height() - white_h),
            Vec2::new(rect.width(), white_h),
        ),
        2.0,
        Color32::from_rgb(238, 238, 232),
    );
    painter.rect_filled(
        Rect::from_min_size(
            Pos2::new(rect.min.x, rect.min.y + rect.height() * 0.48),
            Vec2::new(rect.width(), 2.0),
        ),
        0.0,
        Color32::from_rgb(200, 60, 60),
    );
}

fn load_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    // Font UI: ưu tiên Arial (hỗ trợ tiếng Việt) nếu có trên Windows.
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\arial.ttf") {
        fonts
            .font_data
            .insert("arial".to_string(), Arc::new(egui::FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "arial".to_string());
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "arial".to_string());
    }
    // Font quân cờ: Segoe UI Symbol có đủ ♔–♟; dự phòng DejaVu.
    for path in [r"C:\Windows\Fonts\seguisym.ttf", r"C:\Windows\Fonts\DejaVuSans.ttf"] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("pieces".to_string(), Arc::new(egui::FontData::from_owned(bytes)));
            fonts
                .families
                .insert(FontFamily::Name("pieces".into()), vec!["pieces".to_string()]);
            break;
        }
    }
    ctx.set_fonts(fonts);
}

impl eframe::App for DuckApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Ghi đè theme hệ thống (eframe có thể áp theme sáng của Windows sau khi tạo app).
        ctx.set_visuals(egui::Visuals::dark());
        self.poll_analysis();
        self.poll_update();
        self.poll_stockfish_download();
        if self.stockfish_dl_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        if self.capturing {
            self.drain_capture();
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        if self.analysis_pending {
            ctx.request_repaint_after(Duration::from_millis(120));
        }

        // Kéo-thả ảnh + Ctrl+V (toàn cửa sổ).
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for f in dropped.iter().take(1) {
            let img = if let Some(path) = &f.path {
                image::open(path).ok()
            } else if let Some(bytes) = &f.bytes {
                image::load_from_memory(bytes).ok()
            } else {
                None
            };
            if let Some(img) = img {
                self.set_image(img);
            }
        }
        let paste = ctx.input(|i| {
            (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(egui::Key::V)
        });
        if paste {
            if let Some(img) = capture::clipboard_image() {
                self.set_image(img);
            }
        }

        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("DuckChess");
                ui.label(format!("v{}", duckchess::VERSION));
                ui.label(format!("Engine: {}", self.engine_name));
                if ui.selectable_label(self.tab == Tab::Live, "Theo dõi trực tiếp").clicked() {
                    self.tab = Tab::Live;
                }
                if ui.selectable_label(self.tab == Tab::Image, "Chơi từ ảnh chụp").clicked() {
                    self.tab = Tab::Image;
                }
                if ui.selectable_label(self.tab == Tab::Learn, "Học & Chiến thuật").clicked() {
                    self.tab = Tab::Learn;
                }
                if let Some(info) = &self.update_info {
                    ui.separator();
                    ui.label(format!("Có bản mới {} ({}).", info.latest_version, info.release_name));
                    if ui.button("Mở trang tải").clicked() {
                        let _ = open_url(&info.release_url);
                    }
                }
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| match self.tab {
            Tab::Live => self.ui_live(ui),
            Tab::Image => self.ui_image(ui),
            Tab::Learn => {
                self.analysis_target = AnalysisTarget::Live;
                self.ui_learn(ui)
            }
        });
    }

}

fn open_url(url: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn()?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Ok(())
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("DuckChess — trợ lý phân tích cờ vua thời gian thực");
        println!("Chạy không tham số để mở giao diện; xem README.md để biết cấu hình (.env / CHESSAI_*).");
        return;
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 820.0])
            .with_min_inner_size([900.0, 620.0])
            .with_title("DuckChess"),
        ..Default::default()
    };
    let result = eframe::run_native(
        "DuckChess",
        options,
        Box::new(|cc| Ok(Box::new(DuckApp::new(cc)))),
    );
    if let Err(e) = result {
        eprintln!("Lỗi khởi chạy GUI: {e}");
        std::process::exit(1);
    }
}
