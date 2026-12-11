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
use duckchess_core::live::{ExclRect, LiveEngine, LiveRunner, LiveStatus, LiveStep, SharedExclusions, SharedPreview};
use duckchess_core::vision::{Orientation, TemplateRecognizer};
use eframe::egui::{self, Color32, RichText};
use shakmaty::Chess;

use crate::board::{self, Arrow, BoardView};
use crate::engine_bridge::Analyzer;
use crate::float_board::{self, FloatShared};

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
    exclusions: SharedExclusions,
    preview: SharedPreview,
    exclude_self: bool,
    texture: Option<egui::TextureHandle>,
    self_rect_known: bool,
    float_on: bool,
    float: float_board::Shared,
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
        let (exclusions, preview) = { let e = engine.lock().unwrap(); (e.exclusions.clone(), e.preview.clone()) };
        let monitors = list_monitors().unwrap_or_default();
        let primary = monitors.iter().position(|m| m.primary).unwrap_or(0);
        Self {
            analyzer, engine, game, runner: None, monitors, monitor_idx: primary, shared_status: Arc::new(Mutex::new(String::new())),
            path_input: String::new(), fen_input: STARTING_FEN.into(), black_view: false,
            status: if capture_supported() { "Mở ván trên màn hình rồi bấm “Bắt đầu theo dõi”.".into() } else { "Bản build này không có chụp màn hình; dùng ảnh lưu sẵn.".into() },
            analysis: None, pending: None, last_fen: String::new(), interval_ms: 300, exclusions, preview, exclude_self: true, texture: None, self_rect_known: true, float_on: std::env::var("DUCKCHESS_FLOAT").is_ok(), float: Arc::new(Mutex::new(FloatShared::default())),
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

    /// Đẩy thế cờ + gợi ý sang bảng nổi rồi (tiếp tục) hiển thị nó.
    fn sync_float(&mut self, ctx: &egui::Context, pos: &Chess, snap: &duckchess_core::game::GameSnapshot, flipped: bool, last: Option<(shakmaty::Square, shakmaty::Square)>) {
        {
            let mut f = self.float.lock().unwrap();
            if f.close_requested { f.close_requested = false; self.float_on = false; return; }
            f.pos = pos.clone();
            f.flipped = flipped;
            f.last_move = last;
            f.check_square = board::king_in_check(pos);
            f.turn_text = format!("Lượt: {} · nước {}", if snap.turn == "white" { "Trắng" } else { "Đen" }, snap.fullmove_number);
            f.arrows.clear();
            f.lines.clear();
            f.cp = None;
            f.mate = None;
            f.eval_text.clear();
            f.status = if self.runner.is_some() { "Đang phân tích…".into() } else { "Bấm “Bắt đầu theo dõi” ở cửa sổ chính".into() };
            if let Some(a) = &self.analysis {
                if let Some(e) = &a.evaluation {
                    if e.kind == "mate" { f.mate = Some(e.value) } else { f.cp = Some(e.value) }
                    f.eval_text = board::eval_text(&e.kind, e.value);
                }
                for (i, s) in a.suggestions.iter().take(3).enumerate() {
                    if let Some(m) = parse_uci(pos, &s.mv) {
                        let (from, to) = move_squares(&m);
                        let (col, tag) = match (s.category.as_str(), i) {
                            ("brilliant", _) => (Color32::from_rgb(0, 200, 220), "!! "),
                            (_, 0) => (Color32::from_rgb(40, 200, 80), "★ "),
                            _ => (Color32::from_rgb(240, 190, 40), "• "),
                        };
                        f.arrows.push((from, to, col.gamma_multiply(0.85)));
                        f.lines.push((format!("{tag}{}", s.san.clone().unwrap_or_else(|| s.mv.clone())), col));
                    }
                }
            }
        }
        float_board::show(ctx, self.float.clone());
    }

    /// Vùng cửa sổ của chính app, đổi sang điểm ảnh của ảnh chụp màn hình để che đi trước khi dò bàn cờ.
    fn update_self_exclusion(&mut self, ctx: &egui::Context) {
        let mut rects = vec![];
        self.self_rect_known = true;
        if self.exclude_self && self.runner.is_some() {
            let mut own: Vec<egui::Rect> = vec![];
            match ctx.input(|i| i.viewport().outer_rect) {
                Some(r) => own.push(r),
                None => self.self_rect_known = false,
            }
            if self.float_on {
                if let Some(r) = self.float.lock().unwrap().outer_rect { own.push(r); }
            }
            if let Some(m) = self.monitors.get(self.monitor_idx) {
                let ppp = ctx.pixels_per_point();
                let k = if cfg!(target_os = "macos") { 1.0 } else { ppp };
                let scale = self.preview.lock().unwrap().as_ref().map(|p| p.screen_size.0 as f32 / m.width.max(1) as f32).unwrap_or(1.0);
                let margin = 6.0;
                for r in own {
                    rects.push(ExclRect {
                        x: ((r.min.x * k - m.x as f32) * scale - margin) as i64,
                        y: ((r.min.y * k - m.y as f32) * scale - margin) as i64,
                        w: (r.width() * k * scale + 2.0 * margin) as i64,
                        h: (r.height() * k * scale + 2.0 * margin) as i64,
                    });
                }
            }
        }
        *self.exclusions.lock().unwrap() = rects;
    }

    fn preview_ui(&mut self, ui: &mut egui::Ui) {
        let Some(p) = self.preview.lock().unwrap().clone() else {
            ui.weak("Chưa có ảnh xem trước. Bấm “Bắt đầu theo dõi”.");
            return;
        };
        let img = egui::ColorImage::from_rgba_unmultiplied([p.image.w, p.image.h], &p.image.to_rgba());
        match &mut self.texture {
            Some(t) => t.set(img, egui::TextureOptions::LINEAR),
            None => self.texture = Some(ui.ctx().load_texture("live-preview", img, egui::TextureOptions::LINEAR)),
        }
        let width = ui.available_width().min(340.0);
        let height = width * p.image.h as f32 / p.image.w as f32;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        if let Some(t) = &self.texture {
            ui.painter().image(t.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        let k = width / p.screen_size.0 as f32;
        let to_rect = |x: f32, y: f32, w: f32, h: f32| egui::Rect::from_min_size(rect.min + egui::vec2(x * k, y * k), egui::vec2(w * k, h * k));
        for e in &p.excluded {
            let r = to_rect(e.x as f32, e.y as f32, e.w as f32, e.h as f32).intersect(rect);
            ui.painter().rect_stroke(r, 2.0, egui::Stroke::new(1.5, Color32::from_rgb(235, 90, 90)));
        }
        if let Some((x, y, s)) = p.region {
            ui.painter().rect_stroke(to_rect(x as f32, y as f32, s as f32, s as f32), 1.0, egui::Stroke::new(2.5, Color32::from_rgb(70, 220, 120)));
        }
        ui.horizontal(|ui| {
            ui.colored_label(Color32::from_rgb(70, 220, 120), "■ bàn đang theo dõi");
            ui.colored_label(Color32::from_rgb(235, 90, 90), "■ vùng app (bỏ qua)");
        });
    }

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
                let selected = self.monitors.get(self.monitor_idx).map(|m| format!("{} ({}×{})", m.name, m.width, m.height)).unwrap_or_else(|| "Không có màn hình".into());
                egui::ComboBox::from_id_salt("mon").selected_text(selected).show_ui(ui, |ui| {
                    for (i, m) in self.monitors.iter().enumerate() {
                        ui.selectable_value(&mut self.monitor_idx, i, format!("{} ({}×{}){}", m.name, m.width, m.height, if m.primary { " · chính" } else { "" }));
                    }
                });
                if self.runner.is_none() {
                    if ui.button("▶ Bắt đầu theo dõi").clicked() { self.start_live(&ctx); }
                } else if ui.button("⏹ Dừng").clicked() { self.stop_live(); }
                ui.add(egui::Slider::new(&mut self.interval_ms, 120..=1000).text("ms/khung"));
                if ui.button("Ván mới / xoá hiệu chỉnh").clicked() {
                    let _ = self.game.reset(STARTING_FEN);
                    self.engine.lock().unwrap().reset_tracking();
                    self.last_fen.clear();
                }
            }
            ui.checkbox(&mut self.black_view, "Lật bàn (góc nhìn Đen)");
            ui.checkbox(&mut self.float_on, "📌 Bảng chỉ dẫn nổi");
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
        self.update_self_exclusion(&ctx);
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.exclude_self, "Bỏ qua cửa sổ duckchess khi quét màn hình");
            if !self.self_rect_known { ui.colored_label(Color32::from_rgb(240, 180, 60), "⚠ Không xác định được vị trí cửa sổ app — hãy kéo app sang màn hình khác hoặc che bàn cờ của app."); }
        });
        self.schedule(&ctx);
        ui.separator();
        let pos: Chess = self.game.board_copy();
        let snap = self.game.snapshot();
        let (theme_count, calibrated) = { let e = self.engine.lock().unwrap(); (e.recognizer.theme_count(), e.recognizer.calibrated()) };
        ui.horizontal_top(|ui| {
            let (mut cp, mut mate) = (None, None);
            if let Some(a) = &self.analysis { if let Some(e) = &a.evaluation { if e.kind == "mate" { mate = Some(e.value) } else { cp = Some(e.value) } } }
            board::eval_bar(ui, 480.0, cp, mate);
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
            board::draw(ui, &pos, flipped, 480.0, &view);
            if self.float_on { self.sync_float(&ctx, &pos, &snap, flipped, last); }
            ui.vertical(|ui| {
                ui.set_width(350.0);
                ui.label(format!("Lượt: {} · nước {}", if snap.turn == "white" { "Trắng" } else { "Đen" }, snap.fullmove_number));
                if let Some(s) = &snap.last_move_san { ui.label(format!("Nước cuối: {s}")); }
                if snap.game_over { ui.label(format!("Kết thúc: {}", snap.outcome.clone().unwrap_or_default())); }
                if let Some(a) = &self.analysis {
                    if let Some(e) = &a.evaluation { ui.label(format!("Đánh giá: {} (độ sâu {})", board::eval_text(&e.kind, e.value), a.depth.unwrap_or(0))); }
                    for s in &a.suggestions {
                        let tag = match s.category.as_str() { "brilliant" => "!! Thiên tài", "best" => "★ Tốt nhất", _ => "• Khá" };
                        ui.label(format!("{tag}: {}{}", s.san.clone().unwrap_or_else(|| s.mv.clone()), s.reason.as_ref().map(|r| format!(" — {r}")).unwrap_or_default()));
                    }
                }
                ui.separator();
                ui.label(if calibrated { format!("Đã hiệu chỉnh · {theme_count} giao diện đã học") } else { "Chưa hiệu chỉnh".to_string() });
                ui.add_space(8.0);
                ui.label(RichText::new("Màn hình đang quét").strong());
                self.preview_ui(ui);
            });
        });
    }
}
