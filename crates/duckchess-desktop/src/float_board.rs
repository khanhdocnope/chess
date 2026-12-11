//! Bảng cờ chỉ dẫn nổi: cửa sổ riêng luôn nằm trên cùng, hiện thế cờ đang theo dõi, mũi tên gợi ý và đánh giá.

use std::sync::{Arc, Mutex};

use eframe::egui::{self, Color32, RichText, ViewportBuilder, ViewportId};
use shakmaty::{Chess, Square};

use crate::board::{self, Arrow, BoardView};

#[derive(Default)]
pub struct FloatShared {
    pub pos: Chess,
    pub flipped: bool,
    pub last_move: Option<(Square, Square)>,
    pub arrows: Vec<(Square, Square, Color32)>,
    pub check_square: Option<Square>,
    pub cp: Option<i64>,
    pub mate: Option<i64>,
    pub eval_text: String,
    pub turn_text: String,
    pub lines: Vec<(String, Color32)>,
    pub status: String,
    /// Vị trí cửa sổ nổi trên màn hình (điểm egui) — dùng để loại khỏi vùng quét.
    pub outer_rect: Option<egui::Rect>,
    pub close_requested: bool,
}

pub type Shared = Arc<Mutex<FloatShared>>;

/// Gọi mỗi khung hình khi bảng đang bật (egui đóng cửa sổ phụ nếu không được gọi lại).
pub fn show(ctx: &egui::Context, shared: Shared) {
    let id = ViewportId::from_hash_of("duckchess-float-board");
    let builder = ViewportBuilder::default()
        .with_title("duckchess · chỉ dẫn")
        .with_inner_size([380.0, 540.0])
        .with_min_inner_size([250.0, 360.0])
        .with_always_on_top();
    ctx.show_viewport_deferred(id, builder, move |ctx, _class| {
        let mut s = shared.lock().unwrap();
        s.outer_rect = ctx.input(|i| i.viewport().outer_rect);
        if ctx.input(|i| i.viewport().close_requested()) {
            s.close_requested = true;
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(Color32::from_rgb(24, 26, 31)).inner_margin(egui::Margin::same(12.0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&s.turn_text).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(&s.eval_text).strong().color(Color32::from_rgb(255, 196, 61)));
                    });
                });
                ui.add_space(4.0);
                let size = (ui.available_width() - 34.0).min(ui.available_height() - 150.0).max(160.0);
                let arrows: Vec<Arrow> = s.arrows.iter().map(|(f, t, c)| Arrow { from: *f, to: *t, color: *c }).collect();
                let view = BoardView { last_move: s.last_move, arrows: &arrows, check_square: s.check_square, ..Default::default() };
                ui.horizontal(|ui| {
                    board::eval_bar(ui, size, s.cp, s.mate);
                    board::draw(ui, &s.pos, s.flipped, size, &view);
                });
                ui.add_space(6.0);
                if s.lines.is_empty() {
                    ui.weak(if s.status.is_empty() { "Đang chờ thế cờ…" } else { &s.status });
                }
                for (text, color) in &s.lines {
                    ui.label(RichText::new(text).color(*color));
                }
            });
    });
}
