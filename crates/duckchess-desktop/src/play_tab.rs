//! Tab "Chơi": đấu với máy (Elo 1350 / 1700 / 2200 / Max) hoặc máy tự đánh hai bên, kèm đánh giá và gợi ý.

use std::sync::mpsc::Receiver;
use std::sync::Arc;

use duckchess_core::chessx::*;
use duckchess_core::engine::Analysis;
use duckchess_core::game::GameState;
use duckchess_core::openings::{apply_opening_preference, openings};
use eframe::egui::{self, Color32, RichText};
use shakmaty::{Chess, Color, Position, Square};

use crate::board::{self, Arrow, BoardView};
use crate::engine_bridge::Analyzer;

#[derive(PartialEq, Clone, Copy)]
enum Mode { VsEngine, SelfPlay }

pub struct PlayTab {
    analyzer: Arc<Analyzer>,
    game: GameState,
    pos: Chess,
    start_fen: String,
    sans: Vec<String>,
    last_move: Option<(Square, Square)>,
    user_color: Color,
    flipped: bool,
    mode: Mode,
    paused: bool,
    elo_idx: usize,
    selected: Option<Square>,
    pending: Option<(String, bool, Receiver<Result<Analysis, String>>)>, // (fen, là_nước_máy, rx)
    analysis: Option<Analysis>,
    show_suggestions: bool,
    fen_input: String,
    status: String,
    opening_white: usize,
    opening_black: usize,
}

const ELOS: [(&str, Option<i32>); 4] = [("1350", Some(1350)), ("1700", Some(1700)), ("2200", Some(2200)), ("Max", None)];

impl PlayTab {
    pub fn new(analyzer: Arc<Analyzer>) -> Self {
        Self {
            analyzer, game: GameState::new(), pos: Chess::default(), start_fen: STARTING_FEN.into(), sans: vec![], last_move: None,
            user_color: Color::White, flipped: false, mode: Mode::VsEngine, paused: false, elo_idx: 1, selected: None, pending: None,
            analysis: None, show_suggestions: true, fen_input: String::new(), status: String::new(), opening_white: 0, opening_black: 0,
        }
    }

    fn new_game(&mut self, fen: &str) {
        match parse_fen(fen) {
            Ok(p) => {
                self.pos = p;
                self.game.reset(fen).ok();
                self.start_fen = fen.into();
                self.sans.clear();
                self.last_move = None;
                self.selected = None;
                self.analysis = None;
                self.pending = None;
                self.analyzer.cancel();
                self.flipped = self.mode == Mode::VsEngine && self.user_color == Color::Black;
                self.status = "Ván mới.".into();
            }
            Err(e) => self.status = format!("FEN không hợp lệ: {e}"),
        }
    }

    fn over(&self) -> Option<String> {
        if let Some(o) = self.pos.outcome() { return Some(o.to_string()); }
        if self.pos.halfmoves() >= 100 { return Some("1/2-1/2".into()); }
        None
    }

    fn do_move(&mut self, m: &shakmaty::Move) {
        self.sans.push(san_of(&self.pos, m));
        self.last_move = Some(move_squares(m));
        let _ = self.game.apply_uci(&uci_of(m));
        push(&mut self.pos, m);
        self.analysis = None;
        self.pending = None;
        self.selected = None;
    }

    fn engine_turn(&self) -> bool {
        self.mode == Mode::SelfPlay || self.pos.turn() != self.user_color
    }

    fn pump(&mut self, ctx: &egui::Context) {
        // nhận kết quả
        if let Some((fen, is_move, rx)) = &self.pending {
            if let Ok(res) = rx.try_recv() {
                let (fen, is_move) = (fen.clone(), *is_move);
                self.pending = None;
                if fen == fen_of(&self.pos) {
                    match res {
                        Ok(a) => {
                            if is_move {
                                let key = if self.pos.turn() == Color::White { self.opening_white_key() } else { self.opening_black_key() };
                                let book = if key.is_empty() { None } else { apply_opening_preference(&fen, vec![], &key).first().map(|s| s.mv.clone()) };
                                let uci = book.or_else(|| a.best_move.clone());
                                if let Some(m) = uci.and_then(|u| parse_uci(&self.pos, &u)) { self.do_move(&m); }
                            } else {
                                self.analysis = Some(a);
                            }
                        }
                        Err(e) => { if e != "đã huỷ phân tích" { self.status = e; } }
                    }
                }
            }
        }
        if self.pending.is_some() || self.over().is_some() { return; }
        let fen = fen_of(&self.pos);
        if self.engine_turn() {
            if self.mode == Mode::SelfPlay && self.paused { return; }
            let elo = if self.mode == Mode::SelfPlay { None } else { ELOS[self.elo_idx].1 };
            let rx = self.analyzer.request(ctx, fen.clone(), 450, 1, elo);
            self.pending = Some((fen, true, rx));
        } else if self.analysis.is_none() && self.show_suggestions {
            let rx = self.analyzer.request(ctx, fen.clone(), 220, 3, None);
            self.pending = Some((fen, false, rx));
        }
    }

    fn opening_white_key(&self) -> String { openings().white.get(self.opening_white).map(|x| x.1.clone()).unwrap_or_default() }
    fn opening_black_key(&self) -> String { openings().black.get(self.opening_black).map(|x| x.1.clone()).unwrap_or_default() }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.pump(&ctx);
        if self.pending.is_some() { ctx.request_repaint_after(std::time::Duration::from_millis(50)); }
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.mode, Mode::VsEngine, "Đấu với máy");
            ui.selectable_value(&mut self.mode, Mode::SelfPlay, "Máy tự đánh 2 bên");
            if self.mode == Mode::VsEngine {
                egui::ComboBox::from_id_salt("elo").selected_text(format!("Elo {}", ELOS[self.elo_idx].0)).show_ui(ui, |ui| {
                    for (i, (n, _)) in ELOS.iter().enumerate() { ui.selectable_value(&mut self.elo_idx, i, *n); }
                });
                egui::ComboBox::from_id_salt("side").selected_text(if self.user_color == Color::White { "Bạn cầm Trắng" } else { "Bạn cầm Đen" }).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.user_color, Color::White, "Bạn cầm Trắng");
                    ui.selectable_value(&mut self.user_color, Color::Black, "Bạn cầm Đen");
                });
            } else if ui.button(if self.paused { "▶" } else { "⏸" }).clicked() { self.paused = !self.paused; }
            if ui.button("Ván mới").clicked() { let f = self.start_fen.clone(); self.new_game(&f); }
            if ui.button("Lật bàn").clicked() { self.flipped = !self.flipped; }
            ui.checkbox(&mut self.show_suggestions, "Gợi ý");
        });
        ui.collapsing("Khai cuộc & nạp thế (FEN/PGN)", |ui| {
        ui.horizontal(|ui| {
            ui.label("Khai cuộc máy (Trắng/Đen):");
            egui::ComboBox::from_id_salt("ow").width(200.0).selected_text(openings().white[self.opening_white].0.clone()).show_ui(ui, |ui| {
                for (i, (n, _)) in openings().white.iter().enumerate() { ui.selectable_value(&mut self.opening_white, i, n); }
            });
            egui::ComboBox::from_id_salt("ob").width(200.0).selected_text(openings().black[self.opening_black].0.clone()).show_ui(ui, |ui| {
                for (i, (n, _)) in openings().black.iter().enumerate() { ui.selectable_value(&mut self.opening_black, i, n); }
            });
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.fen_input).hint_text("Dán FEN để tiếp tục ván…").desired_width(420.0));
            if ui.button("Tải FEN").clicked() { let f = self.fen_input.trim().to_string(); self.new_game(&f); }
            if ui.button("Sao chép PGN").clicked() { ui.ctx().copy_text(self.game.pgn()); self.status = "Đã sao chép PGN.".into(); }
        });
        });
        ui.separator();
        let avail = ui.available_size();
        let board_size = (avail.x - 380.0).min(avail.y - 24.0).clamp(320.0, 1200.0);
        ui.horizontal_top(|ui| {
            let (mut cp, mut mate) = (None, None);
            if let Some(a) = &self.analysis { if let Some(e) = &a.evaluation { if e.kind == "mate" { mate = Some(e.value) } else { cp = Some(e.value) } } }
            ui.add_space(8.0);
            board::eval_bar(ui, board_size, cp, mate);
            let mut arrows = vec![];
            if self.show_suggestions && !self.engine_turn() {
                if let Some(a) = &self.analysis {
                    for (i, s) in a.suggestions.iter().take(3).enumerate() {
                        if let Some(m) = parse_uci(&self.pos, &s.mv) {
                            let (f, t) = move_squares(&m);
                            let col = match (s.category.as_str(), i) {
                                ("brilliant", _) => Color32::from_rgba_unmultiplied(0, 200, 220, 200),
                                ("best", 0) => Color32::from_rgba_unmultiplied(40, 200, 80, 210),
                                ("best", _) => Color32::from_rgba_unmultiplied(120, 200, 60, 160),
                                _ => Color32::from_rgba_unmultiplied(240, 190, 40, 150),
                            };
                            arrows.push(Arrow { from: f, to: t, color: col });
                        }
                    }
                }
            }
            let targets = self.selected.map(|s| board::legal_targets(&self.pos, s)).unwrap_or_default();
            let view = BoardView { selected: self.selected, targets: &targets, last_move: self.last_move, arrows: &arrows, check_square: board::king_in_check(&self.pos) };
            if let Some(sq) = board::draw(ui, &self.pos, self.flipped, board_size, &view) {
                if !self.engine_turn() && self.over().is_none() {
                    if let Some(from) = self.selected {
                        if let Some(m) = board::find_move(&self.pos, from, sq, None) { self.do_move(&m); self.analyzer.cancel(); }
                        else { self.selected = if self.pos.board().color_at(sq) == Some(self.pos.turn()) { Some(sq) } else { None }; }
                    } else if self.pos.board().color_at(sq) == Some(self.pos.turn()) { self.selected = Some(sq); }
                }
            }
            ui.vertical(|ui| {
                ui.set_width(320.0);
                crate::ui_common::section(ui, "Trạng thái", |ui| {
                    ui.label(RichText::new(match self.over() {
                        Some(r) => format!("Kết thúc: {r}"),
                        None => format!("Lượt: {}", if self.pos.turn() == Color::White { "Trắng" } else { "Đen" }),
                    }).strong().size(15.0));
                    if !self.status.is_empty() { ui.label(RichText::new(&self.status).weak()); }
                });
                crate::ui_common::section(ui, "Gợi ý", |ui| {
                    if self.engine_turn() {
                        ui.label(RichText::new("Máy đang nghĩ…").weak());
                    } else if !self.show_suggestions {
                        ui.label(RichText::new("Đang tắt gợi ý.").weak());
                    } else {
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
                    }
                });
                crate::ui_common::section(ui, "Biên bản nước đi", |ui| {
                    egui::ScrollArea::vertical().max_height(330.0).show(ui, |ui| {
                        for (i, pair) in self.sans.chunks(2).enumerate() {
                            ui.label(format!("{}. {} {}", i + 1, pair[0], pair.get(1).cloned().unwrap_or_default()));
                        }
                    });
                });
            });
        });
    }
}
