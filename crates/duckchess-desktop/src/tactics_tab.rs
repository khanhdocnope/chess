//! Tab "Học & Chiến thuật": 8 chủ đề đòn chiến thuật + 100 puzzle khoá tiến độ theo thứ tự.

use std::collections::BTreeSet;
use std::path::PathBuf;

use duckchess_core::chessx::*;
use duckchess_core::config::app_data_dir;
use duckchess_core::tactics::*;
use eframe::egui::{self, Color32, RichText};
use shakmaty::{Chess, Position, Square};

use crate::board::{self, Arrow, BoardView};

#[derive(PartialEq, Clone, Copy)]
enum Pool { Tactics, General }

pub struct TacticsTab {
    pool: Pool,
    category: usize,
    difficulty: String,
    selected: usize,
    pos: Chess,
    step: usize,
    selected_sq: Option<Square>,
    last_move: Option<(Square, Square)>,
    message: String,
    explanation: String,
    hint_level: u8,
    solved: bool,
    done: BTreeSet<String>,
    progress_path: PathBuf,
}

impl TacticsTab {
    pub fn new() -> Self {
        let progress_path = app_data_dir().join("tactics_progress.json");
        let done: BTreeSet<String> = std::fs::read(&progress_path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut t = Self {
            pool: Pool::General, category: 0, difficulty: "Tất cả".into(), selected: 0, pos: Chess::default(), step: 0,
            selected_sq: None, last_move: None, message: String::new(), explanation: String::new(), hint_level: 0, solved: false, done, progress_path,
        };
        t.load_selected();
        t
    }

    fn list(&self) -> Vec<&'static TacticPuzzle> {
        let src = if self.pool == Pool::Tactics { tactic_puzzles() } else { general_puzzles() };
        let cats = categories();
        src.iter()
            .filter(|p| self.pool == Pool::General || self.category == 0 || p.category == cats[self.category])
            .filter(|p| self.difficulty == "Tất cả" || p.difficulty == self.difficulty)
            .collect()
    }

    fn unlocked(&self, idx_in_pool: usize) -> bool {
        if self.pool == Pool::Tactics { return true; }
        idx_in_pool == 0 || general_puzzles().get(idx_in_pool - 1).map(|p| self.done.contains(&p.id)).unwrap_or(true)
    }

    fn current(&self) -> Option<&'static TacticPuzzle> {
        self.list().get(self.selected).copied()
    }

    fn load_selected(&mut self) {
        self.step = 0;
        self.selected_sq = None;
        self.last_move = None;
        self.hint_level = 0;
        self.solved = false;
        self.message = "Hãy tìm nước đi tốt nhất!".into();
        self.explanation.clear();
        if let Some(p) = self.current() {
            self.pos = parse_fen(&p.fen).unwrap_or_default();
        }
    }

    fn save_progress(&self) {
        if let Some(d) = self.progress_path.parent() { let _ = std::fs::create_dir_all(d); }
        let _ = std::fs::write(&self.progress_path, serde_json::to_vec(&self.done).unwrap_or_default());
    }

    fn play_solution_move(&mut self, p: &TacticPuzzle) {
        if let Some(m) = parse_uci(&self.pos, &p.solution[self.step]) {
            self.last_move = Some(move_squares(&m));
            push(&mut self.pos, &m);
            self.step += 1;
        }
    }

    fn on_click(&mut self, sq: Square) {
        let Some(p) = self.current() else { return };
        if self.solved { return; }
        if let Some(from) = self.selected_sq {
            if let Some(m) = board::find_move(&self.pos, from, sq, None) {
                let uci = uci_of(&m);
                let want = &p.solution[self.step];
                let ok = &uci == want || (uci.len() == 4 && want.starts_with(&uci)) || (uci.len() == 5 && uci[..4] == want[..want.len().min(4)] && want.len() == 4);
                if ok {
                    let mv = parse_uci(&self.pos, want).unwrap_or(m);
                    self.explanation = explain_tactic_move(p, self.step);
                    self.last_move = Some(move_squares(&mv));
                    push(&mut self.pos, &mv);
                    self.step += 1;
                    self.hint_level = 0;
                    self.selected_sq = None;
                    if self.step >= p.solution.len() {
                        self.finish(p);
                    } else {
                        self.play_solution_move(p);
                        if self.step >= p.solution.len() { self.finish(p); } else { self.message = "Chính xác! Tiếp tục nào.".into(); }
                    }
                } else {
                    self.message = "Chưa đúng, hãy thử lại! (có thể xem gợi ý)".into();
                    self.selected_sq = None;
                }
                return;
            }
        }
        self.selected_sq = if self.pos.board().color_at(sq) == Some(self.pos.turn()) { Some(sq) } else { None };
    }

    fn finish(&mut self, p: &TacticPuzzle) {
        self.solved = true;
        self.message = "Hoàn thành puzzle! 🎉".into();
        self.done.insert(p.id.clone());
        self.save_progress();
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let mut changed = false;
            changed |= ui.selectable_value(&mut self.pool, Pool::General, "100 Puzzle").changed();
            changed |= ui.selectable_value(&mut self.pool, Pool::Tactics, "Đòn chiến thuật").changed();
            if self.pool == Pool::Tactics {
                egui::ComboBox::from_id_salt("cat").selected_text(&categories()[self.category]).show_ui(ui, |ui| {
                    for (i, c) in categories().iter().enumerate() { changed |= ui.selectable_value(&mut self.category, i, c).changed(); }
                });
            }
            egui::ComboBox::from_id_salt("diff").selected_text(&self.difficulty).show_ui(ui, |ui| {
                for d in ["Tất cả", "Dễ", "Cơ bản", "Trung bình", "Nâng cao"] { changed |= ui.selectable_value(&mut self.difficulty, d.to_string(), d).changed(); }
            });
            if changed { self.selected = 0; self.load_selected(); }
            ui.label(format!("Đã giải: {}/{}", general_puzzles().iter().filter(|p| self.done.contains(&p.id)).count(), general_puzzles().len()));
        });
        ui.separator();
        let list = self.list();
        let mut pick: Option<usize> = None;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(250.0);
                egui::ScrollArea::vertical().id_salt("plist").max_height(520.0).auto_shrink([false, false]).show(ui, |ui| {
                    for (i, p) in list.iter().enumerate() {
                        let pool_idx = general_puzzles().iter().position(|g| g.id == p.id).unwrap_or(0);
                        let open = self.unlocked(pool_idx);
                        let mark = if self.done.contains(&p.id) { "✔ " } else if open { "" } else { "🔒 " };
                        let selected = i == self.selected;
                        let text = egui::RichText::new(format!("{mark}{} · {}", p.title, p.difficulty)).color(if open { Color32::from_gray(225) } else { Color32::from_gray(120) });
                        let btn = egui::Button::new(text).truncate().fill(if selected { Color32::from_rgb(66, 92, 150) } else { Color32::TRANSPARENT });
                        if ui.add_enabled(open, btn.min_size(egui::vec2(236.0, 26.0))).clicked() { pick = Some(i); }
                    }
                });
            });
            ui.vertical(|ui| {
                if let Some(p) = self.current() {
                    ui.heading(&p.title);
                    ui.label(format!("{} · {} · {} đi trước", p.category, p.difficulty, side_name(self.pos.turn())));
                    let mut arrows = vec![];
                    let mut targets: Vec<Square> = vec![];
                    if let Some(s) = self.selected_sq { targets = board::legal_targets(&self.pos, s); }
                    if self.hint_level >= 2 && !self.solved && self.step < p.solution.len() {
                        if let Some(m) = parse_uci(&self.pos, &p.solution[self.step]) {
                            let (a, b) = move_squares(&m);
                            arrows.push(Arrow { from: a, to: b, color: Color32::from_rgba_unmultiplied(40, 200, 80, 200) });
                        }
                    }
                    let flipped = p.orientation == "black";
                    let view = BoardView { selected: self.selected_sq, targets: &targets, last_move: self.last_move, arrows: &arrows, check_square: board::king_in_check(&self.pos) };
                    if let Some(sq) = board::draw(ui, &self.pos, flipped, 480.0, &view) { self.on_click(sq); }
                } else {
                    ui.label("Không có puzzle nào khớp bộ lọc.");
                }
            });
            ui.vertical(|ui| {
                ui.set_width(300.0);
                ui.label(RichText::new(&self.message).strong());
                if let Some(p) = self.current() {
                    ui.horizontal(|ui| {
                        if ui.button("💡 Gợi ý").clicked() { self.hint_level = (self.hint_level + 1).min(2); }
                        if ui.button("👁 Xem đáp án").clicked() && !self.solved {
                            while self.step < p.solution.len() { self.explanation = explain_tactic_move(p, self.step); self.play_solution_move(p); }
                            self.solved = true;
                            self.message = "Đây là lời giải.".into();
                        }
                        if ui.button("↺ Làm lại").clicked() { self.load_selected(); }
                    });
                    if self.hint_level >= 1 { ui.label(format!("Gợi ý: {}", p.hint)); }
                    if self.hint_level >= 2 { ui.label("(Mũi tên xanh = nước đi tiếp theo)"); }
                    if !self.explanation.is_empty() { ui.separator(); ui.label(&self.explanation); }
                    if self.solved { ui.separator(); ui.label(&p.explanation); }
                    if self.solved && self.selected + 1 < list.len() && ui.button("Puzzle tiếp theo ▶").clicked() { pick = Some(self.selected + 1); }
                }
            });
        });
        if let Some(i) = pick { self.selected = i; self.load_selected(); }
    }
}
