#![windows_subsystem = "windows"]
//! duckchess (Rust): trợ lý phân tích cờ vua, chơi từ ảnh chụp và luyện chiến thuật.

mod board;
mod engine_bridge;
mod live_tab;
mod play_tab;
mod tactics_tab;
mod ui_common;

use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use duckchess_core::config::Settings;
use duckchess_core::engine::StockfishService;
use duckchess_core::stockfish_install as sfi;
use duckchess_core::updater::{UpdateChecker, UpdateEvent};
use eframe::egui::{self, Color32};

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

/// Theme tối ấm: nền than nâu, nhấn hổ phách, nhịp khoảng cách thống nhất cho cả app.
fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    let panel = Color32::from_rgb(0x21, 0x1D, 0x19);
    let card = Color32::from_rgb(0x2B, 0x26, 0x20);
    let text = Color32::from_rgb(0xED, 0xE6, 0xDA);
    let muted = Color32::from_rgb(0xA7, 0x9B, 0x8A);
    visuals.panel_fill = panel;
    visuals.window_fill = card;
    visuals.extreme_bg_color = Color32::from_rgb(0x17, 0x14, 0x11);
    visuals.faint_bg_color = card;
    visuals.hyperlink_color = ui_common::ACCENT;
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(0xD9, 0xA4, 0x41, 90);
    visuals.selection.stroke.color = ui_common::ACCENT;
    visuals.widgets.noninteractive.bg_fill = panel;
    visuals.widgets.noninteractive.fg_stroke.color = muted;
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(0x37, 0x31, 0x28);
    visuals.widgets.inactive.fg_stroke.color = text;
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x45, 0x3C, 0x32);
    visuals.widgets.hovered.fg_stroke.color = text;
    visuals.widgets.active.bg_fill = ui_common::ACCENT;
    visuals.widgets.active.fg_stroke.color = panel;
    visuals.widgets.open.bg_fill = Color32::from_rgb(0x45, 0x3C, 0x32);
    visuals.widgets.open.fg_stroke.color = text;

    let mut style = egui::Style::default();
    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    ctx.set_style(style);
}

fn load_vi_fonts(ctx: &egui::Context) {
    // Font mặc định của egui thiếu nhiều dấu tiếng Việt (ữ, ộ, ể...) nên hiện thành ô vuông.
    // Ưu tiên font hệ thống có đầy đủ dấu; font mặc định vẫn giữ làm dự phòng cho ký hiệu.
    let candidates = [
        ("segoeui", r"C:\Windows\Fonts\segoeui.ttf"),
        ("arial", r"C:\Windows\Fonts\arial.ttf"),
        ("tahoma", r"C:\Windows\Fonts\tahoma.ttf"),
    ];
    let mut fonts = egui::FontDefinitions::default();
    let mut loaded = false;
    // Chèn ngược thứ tự để Segoe UI (nếu có) đứng đầu danh sách ưu tiên.
    for &(name, path) in candidates.iter().rev() {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert(name.to_string(), egui::FontData::from_owned(bytes));
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, name.to_string());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .insert(0, name.to_string());
            loaded = true;
        }
    }
    if loaded {
        ctx.set_fonts(fonts);
    }
}

impl DuckChess {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        load_vi_fonts(&cc.egui_ctx);
        egui_extras::install_image_loaders(&cc.egui_ctx);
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
        // Ép theme tối ấm mỗi frame để không bị theme hệ thống ghi đè.
        apply_theme(ctx);
        while let Ok(ev) = self.update_rx.try_recv() {
            match ev {
                UpdateEvent::Available(info, _) => self.update_msg = Some(format!("Có phiên bản mới {} — {}", info.latest_version, info.release_url)),
                UpdateEvent::UpToDate(v, true) => self.update_msg = Some(format!("Bạn đang dùng bản mới nhất ({v})")),
                UpdateEvent::Failed(e, true) => self.update_msg = Some(e),
                _ => {}
            }
        }
        egui::TopBottomPanel::top("tabs").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Live, "1. Theo dõi trực tiếp");
                ui.selectable_value(&mut self.tab, Tab::Play, "2. Chơi");
                ui.selectable_value(&mut self.tab, Tab::Tactics, "3. Học & Chiến thuật");
                if ui.small_button("Kiểm tra cập nhật").clicked() { self.checker.check_async(true); }
            });
            ui.separator();
            self.pump_install();
            let available = self.analyzer.engine.available();
            let managed = sfi::is_installed();
            ui.horizontal(|ui| {
                if let Some((r, t)) = self.sf_progress {
                    let frac = t.map(|t| r as f32 / t.max(1) as f32).unwrap_or(0.0);
                    ui.add(egui::ProgressBar::new(frac).desired_width(240.0).text(format!("Đang tải Stockfish… {:.1} MB", r as f64 / 1_048_576.0)));
                } else if self.sf_rx.is_some() {
                    ui.spinner();
                    ui.label(&self.sf_status);
                } else if !available {
                    ui.colored_label(egui::Color32::LIGHT_RED, "Chưa có Stockfish.");
                    if ui.button("Tải Stockfish").clicked() { self.start_install(ctx); }
                } else {
                    let p = self.analyzer.engine.path().map(|p| p.display().to_string()).unwrap_or_default();
                    ui.label(format!("Stockfish: {p}"));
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
                        } else if ui.button("Xóa Stockfish").clicked() { self.confirm_delete = true; }
                    } else {
                        ui.weak("(Stockfish ngoài ứng dụng — không xoá từ đây)");
                    }
                }
                if !self.sf_status.is_empty() && self.sf_rx.is_none() { ui.label(&self.sf_status); }
            });
            if let Some(m) = &self.update_msg { ui.label(m); }
        });
        egui::CentralPanel::default().show(ctx, |ui| match self.tab {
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

fn main() -> eframe::Result<()> {
    env_logger::init();
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1120.0, 720.0]).with_title("duckchess"),
        ..Default::default()
    };
    eframe::run_native("duckchess", opts, Box::new(|cc| Ok(Box::new(DuckChess::new(cc)))))
}
