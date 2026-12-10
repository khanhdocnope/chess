//! Tab "Theo dõi trực tiếp": chụp màn hình liên tục, tự dò bàn cờ, theo dõi ván và phân tích bằng Stockfish.
//! Cũng cho phép hiệu chỉnh/nhận diện từ ảnh lưu sẵn.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use duckchess_core::capture::{capture_supported, list_monitors, MonitorInfo};
use duckchess_core::chessx::*;
use duckchess_core::config::{app_data_dir, Settings};
use duckchess_core::engine::Analysis;
use duckchess_core::game::GameState;
use duckchess_core::imgops::Img;
use duckchess_core::live::{LiveEngine, LiveRunner, LiveStatus, LiveStep};
use duckchess_core::vision::{Orientation, TemplateRecognizer};
use eframe::egui::{self, Color32, RichText};
use shakmaty::Chess;

use crate::board::{self, Arrow, BoardView};
use crate::engine_bridge::Analyzer;

pub struct LiveTab {
    analyzer: Arc<Analyzer>,
    engine: Arc<Mutex<LiveEngine>>,
    game: Arc<GameState>,
    runner: Option<LiveRunner>,
    monitors: Vec<MonitorInfo>,
    monitor_idx: usize,
    shared_status: Arc<Mutex<String>>,
    path_input: String,
    fen_input: String,
    black_view: bool,
    status: String,
    analysis: Option<Analysis>,
    pending: Option<(String, Receiver<Result<Analysis, String>>)>,
    last_fen: String,
    interval_ms: u64,
}

fn describe(step: &LiveStep) -> String {
    let base = match step.status {
        LiveStatus::NoBoard => "Chưa thấy bàn cờ trên màn hình",
        LiveStatus::Stabilizing => "Đang chờ khung hình ổn định…",
        LiveStatus::NeedsCalibration => "Cần hiệu chỉnh (hoặc mở ván mới ở thế khai cuộc)",
        LiveStatus::AutoCalibrated => "Đã tự hiệu chỉnh từ thế khai cuộc",
        LiveStatus::NewGame => "Phát hiện ván mới",
        LiveStatus::Unchanged => "Thế cờ không đổi",
        LiveStatus::Advanced => "Đã cập nhật nước đi",
        LiveStatus::Resynced => "Đã đồng bộ lại",
        LiveStatus::Rejected => "Không khớp nước đi hợp lệ nào",
        LiveStatus::Ambiguous => "Có nhiều khả năng, chờ thêm khung hình",
        LiveStatus::LowConfidence => "Độ tin cậy thấp",
        LiveStatus::Duplicate => "Khung hình trùng",
        LiveStatus::Error => "Lỗi",
    };
    match (&step.detail, step.moves_san.is_empty()) {
        (_, false) => format!("{base}: {}", step.moves_san.join(" ")),
        (Some(d), true) => format!("{base} — {d}"),
        _ => base.to_string(),
    }
}

impl LiveTab {
    pub fn new(analyzer: Arc<Analyzer>) -> Self {
        let settings = Settings::load();
        let cal: PathBuf = app_data_dir().join("calibration").join("default.json");
        let recognizer = TemplateRecognizer::new(&cal).unwrap_or_else(|_| TemplateRecognizer::new(&cal.with_extension("new")).unwrap());
        let game = Arc::new(GameState::new());
        let engine = Arc::new(Mutex::new(LiveEngine::new(recognizer, game.clone(), settings.stable_frames, settings.stable_threshold, settings.min_recognition_confidence)));
        let monitors = list_monitors().unwrap_or_default();
        let primary = monitors.iter().position(|m| m.primary).unwrap_or(0);
        Self {
            analyzer, engine, game, runner: None, monitors, monitor_idx: primary, shared_status: Arc::new(Mutex::new(String::new())),
            path_input: String::new(), fen_input: STARTING_FEN.into(), black_view: false,
            status: if capture_supported() { "Mở ván trên màn hình rồi bấm “Bắt đầu theo dõi”.".into() } else { "Bản build này không có chụp màn hình; dùng ảnh lưu sẵn.".into() },
            analysis: None, pending: None, last_fen: String::new(), interval_ms: 300,
        }
    }

    fn load_image(&self) -> Result<Img, String> {
        Img::load(std::path::Path::new(self.path_input.trim().trim_matches('"')))
    }

    fn start_live(&mut self, ctx: &egui::Context) {
        let (ctx2, status) = (ctx.clone(), self.shared_status.clone());
        self.runner = Some(LiveRunner::start(self.engine.clone(), self.monitor_idx, Duration::from_millis(self.interval_ms), move |step| {
            if !matches!(step.status, LiveStatus::Duplicate | LiveStatus::Stabilizing) || step.detail.is_some() {
                *status.lock().unwrap() = describe(&step);
            }
            ctx2.request_repaint();
        }));
    }

    fn stop_live(&mut self) {
        if let Some(r) = self.runner.take() { r.stop(); }
    }

    fn schedule(&mut self, ctx: &egui::Context) {
        let fen = self.game.snapshot().fen;
        if fen != self.last_fen {
            self.last_fen = fen.clone();
            self.analysis = None;
            let rx = self.analyzer.request(ctx, fen.clone(), 250, 3, None);
            self.pending = Some((fen, rx));
        }
    }

    pub fn shutdown(&mut self) { self.stop_live(); }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if let Some((fen, rx)) = &self.pending {
            if let Ok(r) = rx.try_recv() {
                if *fen == self.game.snapshot().fen { if let Ok(a) = r { self.analysis = Some(a); } }
                self.pending = None;
            } else { ctx.request_repaint_after(Duration::from_millis(60)); }
        }
        if self.runner.is_some() { ctx.request_repaint_after(Duration::from_millis(250)); }
        let live_status = self.shared_status.lock().unwrap().clone();
        ui.label(RichText::new(if self.runner.is_some() && !live_status.is_empty() { &live_status } else { &self.status }).italics());

        ui.horizontal(|ui| {
            if capture_supported() {
                ui.label("Màn hình:");
                let selected = self.monitors.get(self.monitor_idx).map(|m| format!("{} ({}×{})", m.name, m.width, m.height)).unwrap_or_else(|| "Không có màn hình".into());
                egui::ComboBox::from_id_salt("mon").selected_text(selected).show_ui(ui, |ui| {
                    for (i, m) in self.monitors.iter().enumerate() {
                        ui.selectable_value(&mut self.monitor_idx, i, format!("{} ({}×{}){}", m.name, m.width, m.height, if m.primary { " · chính" } else { "" }));
                    }
                });
                if self.runner.is_none() {
                    if ui.button("Bắt đầu theo dõi").clicked() { self.start_live(&ctx); }
                } else if ui.button("Dừng theo dõi").clicked() { self.stop_live(); }
                ui.add(egui::Slider::new(&mut self.interval_ms, 120..=1000).text("ms/khung"));
                if ui.button("Ván mới / xoá hiệu chỉnh").clicked() {
                    let _ = self.game.reset(STARTING_FEN);
                    self.engine.lock().unwrap().reset_tracking();
                    self.last_fen.clear();
                }
            }
            ui.checkbox(&mut self.black_view, "Lật bàn (góc nhìn Đen)");
        });
        ui.collapsing("Dùng ảnh lưu sẵn / hiệu chỉnh bằng FEN", |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.path_input).hint_text("Đường dẫn ảnh (.png/.jpg)").desired_width(420.0));
            });
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.fen_input).desired_width(420.0));
                if ui.button("Hiệu chỉnh").clicked() {
                    self.status = match self.load_image() {
                        Err(e) => format!("Không mở được ảnh: {e}"),
                        Ok(img) => {
                            let ori = if self.black_view { Orientation::Black } else { Orientation::White };
                            let crop = duckchess_core::locate::locate_board(&img).map(|r| r.crop(&img)).unwrap_or(img);
                            let mut e = self.engine.lock().unwrap();
                            match e.recognizer.calibrate(&crop, self.fen_input.trim(), ori) {
                                Ok(meta) => { let _ = self.game.reset(self.fen_input.trim()); self.last_fen.clear(); format!("Đã hiệu chỉnh (độ tin cậy {:.3}).", meta["confidence"].as_f64().unwrap_or(0.0)) }
                                Err(er) => er.to_string(),
                            }
                        }
                    };
                }
                if ui.button("Nhận diện ảnh").clicked() {
                    self.status = match self.load_image() {
                        Err(e) => format!("Không mở được ảnh: {e}"),
                        Ok(img) => {
                            let mut e = self.engine.lock().unwrap();
                            let mut step = e.step(&img);
                            for _ in 0..3 { if step.status == LiveStatus::Stabilizing { step = e.step(&img); } }
                            describe(&step)
                        }
                    };
                }
            });
        });
        self.schedule(&ctx);
        ui.separator();
        let pos: Chess = self.game.board_copy();
        let snap = self.game.snapshot();
        let (theme_count, calibrated) = { let e = self.engine.lock().unwrap(); (e.recognizer.theme_count(), e.recognizer.calibrated()) };
        let avail = ui.available_size();
        let board_size = (avail.x - 380.0).min(avail.y - 24.0).clamp(320.0, 1200.0);
        ui.horizontal_top(|ui| {
            let (mut cp, mut mate) = (None, None);
            if let Some(a) = &self.analysis { if let Some(e) = &a.evaluation { if e.kind == "mate" { mate = Some(e.value) } else { cp = Some(e.value) } } }
            ui.add_space(8.0);
            board::eval_bar(ui, board_size, cp, mate);
            let mut arrows = vec![];
            if let Some(a) = &self.analysis {
                for (i, s) in a.suggestions.iter().take(3).enumerate() {
                    if let Some(m) = parse_uci(&pos, &s.mv) {
                        let (f, t) = move_squares(&m);
                        let col = if s.category == "brilliant" { Color32::from_rgba_unmultiplied(0, 200, 220, 200) } else if i == 0 { Color32::from_rgba_unmultiplied(40, 200, 80, 210) } else { Color32::from_rgba_unmultiplied(240, 190, 40, 150) };
                        arrows.push(Arrow { from: f, to: t, color: col });
                    }
                }
            }
            let last = snap.last_move.as_deref().and_then(|u| match shakmaty::uci::UciMove::from_ascii(u.as_bytes()) {
                Ok(shakmaty::uci::UciMove::Normal { from, to, .. }) => Some((from, to)),
                _ => None,
            });
            let view = BoardView { last_move: last, arrows: &arrows, check_square: board::king_in_check(&pos), ..Default::default() };
            let flipped = self.black_view != (self.engine.lock().unwrap().recognizer.orientation() == Orientation::Black && false);
            board::draw(ui, &pos, flipped, board_size, &view);
            ui.vertical(|ui| {
                ui.set_width(320.0);
                crate::ui_common::section(ui, "Lượt đi & gợi ý", |ui| {
                    ui.label(RichText::new(format!("Lượt: {} · nước {}", if snap.turn == "white" { "Trắng" } else { "Đen" }, snap.fullmove_number)).strong().size(15.0));
                    if let Some(s) = &snap.last_move_san { ui.label(format!("Nước cuối: {s}")); }
                    if snap.game_over { ui.label(format!("Kết thúc: {}", snap.outcome.clone().unwrap_or_default())); }
                    match &self.analysis {
                        Some(a) => {
                            if let Some(e) = &a.evaluation { ui.label(RichText::new(format!("Đánh giá: {} (độ sâu {})", board::eval_text(&e.kind, e.value), a.depth.unwrap_or(0))).weak()); }
                            for s in &a.suggestions {
                                let (tag, col) = match s.category.as_str() {
                                    "brilliant" => ("Thiên tài", crate::ui_common::BRILLIANT),
                                    "best" => ("Tốt nhất", crate::ui_common::GOOD),
                                    _ => ("Khá", crate::ui_common::MUTED),
                                };
                                let main = s.san.clone().unwrap_or_else(|| s.mv.clone());
                                let detail = s.reason.as_ref().map(|r| format!("— {r}")).unwrap_or_default();
                                crate::ui_common::suggestion_row(ui, tag, &main, &detail, col);
                            }
                        }
                        None => { ui.label(RichText::new("Chưa có gợi ý — đang chờ phân tích…").weak()); }
                    }
                });
                crate::ui_common::section(ui, "Nhận diện", |ui| {
                    if calibrated {
                        crate::ui_common::pill(ui, &format!("Đã hiệu chỉnh · {theme_count} giao diện đã học"), crate::ui_common::PillTone::Good);
                    } else {
                        crate::ui_common::pill(ui, "Chưa hiệu chỉnh", crate::ui_common::PillTone::Warn);
                        ui.label(RichText::new("Nhập FEN của thế đang hiển thị ở mục ảnh lưu sẵn để hiệu chỉnh.").weak());
                    }
                });
            });
        });
    }
}
