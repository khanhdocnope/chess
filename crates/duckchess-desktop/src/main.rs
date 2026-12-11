//! duckchess (Rust): trợ lý phân tích cờ vua, chơi từ ảnh chụp và luyện chiến thuật.

mod board;
mod engine_bridge;
mod float_board;
mod live_tab;
mod play_tab;
mod tactics_tab;

use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use duckchess_core::config::Settings;
use duckchess_core::engine::StockfishService;
use duckchess_core::stockfish_install as sfi;
use duckchess_core::updater::{UpdateChecker, UpdateEvent};
use eframe::egui;

use engine_bridge::Analyzer;

#[derive(PartialEq, Clone, Copy)]
enum Tab { Live, Play, Tactics }

struct DuckChess {
    tab: Tab,
    live: live_tab::LiveTab,
    play: play_tab::PlayTab,
    tactics: tactics_tab::TacticsTab,
    analyzer: Arc<Analyzer>,
    update_rx: Receiver<UpdateEvent>,
    checker: UpdateChecker,
    update_msg: Option<String>,
    sf_rx: Option<Receiver<SfMsg>>,
    sf_status: String,
    sf_progress: Option<(u64, Option<u64>)>,
    confirm_delete: bool,
    timeout: f64,
}

enum SfMsg {
    Progress(sfi::Progress),
    Finished(Result<(), String>),
}

impl DuckChess {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        install_fonts(&cc.egui_ctx);
        apply_style(&cc.egui_ctx);
        for (uri, bytes) in board::piece_bytes() {
            cc.egui_ctx.include_bytes(uri, bytes);
        }
        let settings = Settings::load();
        let engine = Arc::new(StockfishService::new(&settings));
        let analyzer = Arc::new(Analyzer::new(engine));
        let (tx, update_rx) = channel();
        let checker = UpdateChecker::new(&settings.update_repo, &settings.app_version, settings.update_check_timeout_sec, tx);
        if settings.update_check_enabled { checker.check_async(false); }
        Self {
            tab: Tab::Live,
            live: live_tab::LiveTab::new(analyzer.clone()),
            play: play_tab::PlayTab::new(analyzer.clone()),
            tactics: tactics_tab::TacticsTab::new(),
            analyzer, update_rx, checker, update_msg: None, sf_rx: None, sf_status: String::new(), sf_progress: None, confirm_delete: false, timeout: settings.update_check_timeout_sec.max(10.0),
        }
    }
}

impl DuckChess {
    fn start_install(&mut self, ctx: &egui::Context) {
        if self.sf_rx.is_some() { return; }
        let (tx, rx) = channel();
        self.sf_rx = Some(rx);
        self.sf_status = "Đang chuẩn bị tải Stockfish…".into();
        self.confirm_delete = false;
        let (ctx, timeout) = (ctx.clone(), self.timeout);
        std::thread::spawn(move || {
            let tx2 = tx.clone();
            let ctx2 = ctx.clone();
            let r = sfi::install(timeout, &move |p| { let _ = tx2.send(SfMsg::Progress(p)); ctx2.request_repaint(); });
            let _ = tx.send(SfMsg::Finished(r.map(|_| ()).map_err(|e| e.0)));
            ctx.request_repaint();
        });
    }

    fn pump_install(&mut self) {
        let Some(rx) = &self.sf_rx else { return };
        let mut finished = None;
        while let Ok(m) = rx.try_recv() {
            match m {
                SfMsg::Progress(sfi::Progress::Resolving) => self.sf_status = "Đang tìm bản Stockfish phù hợp…".into(),
                SfMsg::Progress(sfi::Progress::Downloading { received, total }) => self.sf_progress = Some((received, total)),
                SfMsg::Progress(sfi::Progress::Extracting) => { self.sf_status = "Đang giải nén…".into(); self.sf_progress = None; }
                SfMsg::Progress(sfi::Progress::Done(_)) => {}
                SfMsg::Finished(r) => finished = Some(r),
            }
        }
        if let Some(r) = finished {
            self.sf_rx = None;
            self.sf_progress = None;
            self.analyzer.engine.reload();
            self.sf_status = match r { Ok(()) => "Đã cài Stockfish.".into(), Err(e) => e };
        }
    }
}

impl eframe::App for DuckChess {
    fn update(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) {
        while let Ok(ev) = self.update_rx.try_recv() {
            match ev {
                UpdateEvent::Available(info, _) => self.update_msg = Some(format!("Có phiên bản mới {} — {}", info.latest_version, info.release_url)),
                UpdateEvent::UpToDate(v, true) => self.update_msg = Some(format!("Bạn đang dùng bản mới nhất ({v})")),
                UpdateEvent::Failed(e, true) => self.update_msg = Some(e),
                _ => {}
            }
        }
        egui::TopBottomPanel::top("tabs").frame(egui::Frame::none().fill(egui::Color32::from_rgb(20, 21, 26)).inner_margin(egui::Margin::symmetric(16.0, 10.0))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::Image::new(egui::include_image!("../assets/duckchess-logo.png")).max_height(30.0));
                ui.label(egui::RichText::new("duckchess").heading().strong());
                ui.add_space(16.0);
                for (t, label) in [(Tab::Live, "🖥  Theo dõi trực tiếp"), (Tab::Play, "♟  Chơi"), (Tab::Tactics, "🎓  Học & Chiến thuật")] {
                    let selected = self.tab == t;
                    let text = egui::RichText::new(label).strong().color(if selected { egui::Color32::from_rgb(255, 196, 61) } else { egui::Color32::from_gray(190) });
                    if ui.add(egui::Button::new(text).fill(if selected { egui::Color32::from_rgb(48, 52, 62) } else { egui::Color32::TRANSPARENT })).clicked() { self.tab = t; }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Kiểm tra cập nhật").clicked() { self.checker.check_async(true); }
                    if let Some(m) = &self.update_msg { ui.label(egui::RichText::new(m).small().color(egui::Color32::from_rgb(255, 196, 61))); }
                });
            });
            self.pump_install();
            let available = self.analyzer.engine.available();
            let managed = sfi::is_installed();
            ui.horizontal(|ui| {
                if let Some((r, t)) = self.sf_progress {
                    let frac = t.map(|t| r as f32 / t.max(1) as f32).unwrap_or(0.0);
                    ui.add(egui::ProgressBar::new(frac).desired_width(260.0).text(format!("Đang tải Stockfish… {:.1} MB", r as f64 / 1_048_576.0)));
                } else if self.sf_rx.is_some() {
                    ui.spinner();
                    ui.label(&self.sf_status);
                } else if !available {
                    ui.colored_label(egui::Color32::from_rgb(240, 120, 110), "● Chưa có Stockfish");
                    if ui.button("⬇ Tải Stockfish").clicked() { self.start_install(ctx); }
                } else {
                    let p = self.analyzer.engine.path().map(|p| p.display().to_string()).unwrap_or_default();
                    ui.colored_label(egui::Color32::from_rgb(90, 210, 130), "● Stockfish sẵn sàng");
                    ui.weak(egui::RichText::new(p).small());
                    if managed {
                        if self.confirm_delete {
                            if ui.button("Xác nhận xoá").clicked() {
                                self.analyzer.cancel();
                                self.analyzer.engine.close();
                                self.sf_status = match sfi::uninstall() { Ok(_) => "Đã xoá Stockfish.".into(), Err(e) => e.0 };
                                self.analyzer.engine.reload();
                                self.confirm_delete = false;
                            }
                            if ui.button("Huỷ").clicked() { self.confirm_delete = false; }
                        } else if ui.small_button("🗑 Xóa Stockfish").clicked() { self.confirm_delete = true; }
                    }
                }
                if !self.sf_status.is_empty() && self.sf_rx.is_none() { ui.label(&self.sf_status); }
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::none().fill(egui::Color32::from_rgb(24, 26, 31)).inner_margin(egui::Margin::same(16.0))).show(ctx, |ui| match self.tab {
            Tab::Live => self.live.ui(ui),
            Tab::Play => self.play.ui(ui),
            Tab::Tactics => self.tactics.ui(ui),
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.live.shutdown();
        self.checker.close();
        self.analyzer.engine.close();
    }
}

/// Font mặc định của egui thiếu nhiều dấu tiếng Việt; thêm DejaVu Sans làm font dự phòng.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("dejavu".into(), egui::FontData::from_static(include_bytes!("../assets/DejaVuSans.ttf")));
    fonts.font_data.insert("dejavu-bold".into(), egui::FontData::from_static(include_bytes!("../assets/DejaVuSans-Bold.ttf")));
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let list = fonts.families.entry(family).or_default();
        list.push("dejavu".into());
        list.push("dejavu-bold".into());
    }
    ctx.set_fonts(fonts);
}

fn apply_style(ctx: &egui::Context) {
    use egui::{Color32, FontFamily, FontId, Rounding, Stroke, TextStyle};
    let mut v = egui::Visuals::dark();
    let bg = Color32::from_rgb(24, 26, 31);
    let panel = Color32::from_rgb(31, 34, 41);
    let accent = Color32::from_rgb(255, 196, 61);
    v.panel_fill = bg;
    v.window_fill = panel;
    v.extreme_bg_color = Color32::from_rgb(18, 19, 23);
    v.selection.bg_fill = Color32::from_rgb(66, 92, 150);
    v.hyperlink_color = accent;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(52, 56, 66));
    v.widgets.inactive.bg_fill = Color32::from_rgb(45, 49, 59);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(45, 49, 59);
    v.widgets.hovered.bg_fill = Color32::from_rgb(64, 70, 84);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(64, 70, 84);
    v.widgets.active.bg_fill = accent.gamma_multiply(0.8);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.rounding = Rounding::same(8.0);
    }
    v.window_rounding = Rounding::same(12.0);
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(10.0, 8.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.text_styles.insert(TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional));
        s.text_styles.insert(TextStyle::Body, FontId::new(14.5, FontFamily::Proportional));
        s.text_styles.insert(TextStyle::Button, FontId::new(14.5, FontFamily::Proportional));
    });
}

fn main() -> eframe::Result<()> {
    env_logger::init();
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1120.0, 720.0]).with_title("duckchess"),
        ..Default::default()
    };
    eframe::run_native("duckchess", opts, Box::new(|cc| Ok(Box::new(DuckChess::new(cc)))))
}
