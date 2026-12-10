//! Widget bàn cờ: quân SVG, tô ô nước đi cuối, ô đi hợp lệ, mũi tên gợi ý, thanh đánh giá.

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use shakmaty::{Chess, Color, Piece, Position, Role, Square};

pub fn piece_uri(p: Piece) -> &'static str {
    match (p.color, p.role) {
        (Color::White, Role::Pawn) => "bytes://wp.svg",
        (Color::White, Role::Knight) => "bytes://wn.svg",
        (Color::White, Role::Bishop) => "bytes://wb.svg",
        (Color::White, Role::Rook) => "bytes://wr.svg",
        (Color::White, Role::Queen) => "bytes://wq.svg",
        (Color::White, Role::King) => "bytes://wk.svg",
        (Color::Black, Role::Pawn) => "bytes://bp.svg",
        (Color::Black, Role::Knight) => "bytes://bn.svg",
        (Color::Black, Role::Bishop) => "bytes://bb.svg",
        (Color::Black, Role::Rook) => "bytes://br.svg",
        (Color::Black, Role::Queen) => "bytes://bq.svg",
        (Color::Black, Role::King) => "bytes://bk.svg",
    }
}

pub fn piece_bytes() -> [(&'static str, &'static [u8]); 12] {
    [
        ("bytes://wp.svg", include_bytes!("../assets/wp.svg")),
        ("bytes://wn.svg", include_bytes!("../assets/wn.svg")),
        ("bytes://wb.svg", include_bytes!("../assets/wb.svg")),
        ("bytes://wr.svg", include_bytes!("../assets/wr.svg")),
        ("bytes://wq.svg", include_bytes!("../assets/wq.svg")),
        ("bytes://wk.svg", include_bytes!("../assets/wk.svg")),
        ("bytes://bp.svg", include_bytes!("../assets/bp.svg")),
        ("bytes://bn.svg", include_bytes!("../assets/bn.svg")),
        ("bytes://bb.svg", include_bytes!("../assets/bb.svg")),
        ("bytes://br.svg", include_bytes!("../assets/br.svg")),
        ("bytes://bq.svg", include_bytes!("../assets/bq.svg")),
        ("bytes://bk.svg", include_bytes!("../assets/bk.svg")),
    ]
}

pub struct Arrow {
    pub from: Square,
    pub to: Square,
    pub color: Color32,
}

#[derive(Default)]
pub struct BoardView<'a> {
    pub selected: Option<Square>,
    pub targets: &'a [Square],
    pub last_move: Option<(Square, Square)>,
    pub arrows: &'a [Arrow],
    pub check_square: Option<Square>,
}

fn square_center(rect: Rect, sq: Square, flipped: bool) -> Pos2 {
    let (f, r) = (sq as usize % 8, sq as usize / 8);
    let (col, row) = if flipped { (7 - f, r) } else { (f, 7 - r) };
    let cell = rect.width() / 8.0;
    Pos2::new(rect.left() + (col as f32 + 0.5) * cell, rect.top() + (row as f32 + 0.5) * cell)
}

/// Vẽ bàn cờ và trả về ô được bấm (nếu có).
pub fn draw(ui: &mut egui::Ui, pos: &Chess, flipped: bool, size: f32, view: &BoardView) -> Option<Square> {
    let (resp, painter) = ui.allocate_painter(Vec2::splat(size), Sense::click());
    let rect = resp.rect;
    let cell = size / 8.0;
    let light = Color32::from_rgb(0xf0, 0xd9, 0xb5);
    let dark = Color32::from_rgb(0xb5, 0x88, 0x63);
    for idx in 0..64u32 {
        let sq = Square::new(idx);
        let c = square_center(rect, sq, flipped);
        let r = Rect::from_center_size(c, Vec2::splat(cell));
        let is_light = (sq as usize % 8 + sq as usize / 8) % 2 == 1;
        painter.rect_filled(r, 0.0, if is_light { light } else { dark });
        if let Some((a, b)) = view.last_move {
            if sq == a || sq == b {
                painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(255, 215, 0, 90));
            }
        }
        if view.check_square == Some(sq) {
            painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(220, 40, 40, 140));
        }
        if view.selected == Some(sq) {
            painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(80, 160, 255, 120));
        }
    }
    // toạ độ
    for i in 0..8usize {
        let file_sq = Square::new(if flipped { 7 - i } else { i } as u32);
        let c = square_center(rect, file_sq, flipped);
        painter.text(Pos2::new(c.x + cell * 0.5 - 3.0, rect.bottom() - 2.0), Align2::RIGHT_BOTTOM, (b'a' + file_sq as u8 % 8) as char, FontId::proportional(10.0), if (file_sq as usize % 8) % 2 == 1 { Color32::from_black_alpha(150) } else { Color32::from_white_alpha(180) });
        let rank_sq = Square::new((if flipped { i } else { 7 - i } * 8) as u32);
        let c = square_center(rect, rank_sq, flipped);
        painter.text(Pos2::new(rect.left() + 2.0, c.y - cell * 0.5 + 2.0), Align2::LEFT_TOP, (rank_sq as usize / 8 + 1).to_string(), FontId::proportional(10.0), if (rank_sq as usize / 8) % 2 == 1 { Color32::from_black_alpha(150) } else { Color32::from_white_alpha(180) });
    }
    for t in view.targets {
        let c = square_center(rect, *t, flipped);
        if pos.board().piece_at(*t).is_some() {
            painter.circle_stroke(c, cell * 0.45, Stroke::new(3.0, Color32::from_rgba_unmultiplied(0, 0, 0, 70)));
        } else {
            painter.circle_filled(c, cell * 0.15, Color32::from_rgba_unmultiplied(0, 0, 0, 70));
        }
    }
    for (sq, piece) in pos.board().clone() {
        let c = square_center(rect, sq, flipped);
        let r = Rect::from_center_size(c, Vec2::splat(cell * 0.94));
        egui::Image::new(piece_uri(piece)).paint_at(ui, r);
    }
    for a in view.arrows {
        let (p0, p1) = (square_center(rect, a.from, flipped), square_center(rect, a.to, flipped));
        let dir = (p1 - p0).normalized();
        painter.arrow(p0 + dir * cell * 0.15, (p1 - p0) - dir * cell * 0.3, Stroke::new(cell * 0.14, a.color));
    }
    if resp.clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            let col = (((p.x - rect.left()) / cell) as usize).min(7);
            let row = (((p.y - rect.top()) / cell) as usize).min(7);
            let (f, r) = if flipped { (7 - col, row) } else { (col, 7 - row) };
            return Some(Square::new((r * 8 + f) as u32));
        }
    }
    None
}

/// Thanh đánh giá dọc (Trắng ở dưới). `cp_white` = centipawn góc nhìn Trắng; `mate` ưu tiên nếu có.
pub fn eval_bar(ui: &mut egui::Ui, height: f32, cp_white: Option<i64>, mate: Option<i64>) {
    let (resp, painter) = ui.allocate_painter(Vec2::new(22.0, height), Sense::hover());
    let r = resp.rect;
    painter.rect_filled(r, 3.0, Color32::from_gray(40));
    let border = Stroke::new(1.0, Color32::from_gray(110));
    painter.line_segment([r.min, Pos2::new(r.max.x, r.min.y)], border);
    painter.line_segment([Pos2::new(r.max.x, r.min.y), r.max], border);
    painter.line_segment([r.max, Pos2::new(r.min.x, r.max.y)], border);
    painter.line_segment([Pos2::new(r.min.x, r.max.y), r.min], border);
    let frac = match (mate, cp_white) {
        (Some(m), _) => if m > 0 { 1.0 } else { 0.0 },
        (None, Some(cp)) => 0.5 + 0.5 * (cp as f32 / 100.0 / 4.0).tanh(),
        _ => 0.5,
    };
    let white_h = r.height() * frac;
    painter.rect_filled(Rect::from_min_max(Pos2::new(r.left(), r.bottom() - white_h), r.max), 3.0, Color32::from_gray(235));
    let label = match (mate, cp_white) {
        (Some(m), _) => format!("M{}", m.abs()),
        (None, Some(cp)) => format!("{:+.1}", cp as f32 / 100.0),
        _ => "0.0".into(),
    };
    let (anchor, col) = if frac >= 0.5 { (Align2::CENTER_BOTTOM, Color32::BLACK) } else { (Align2::CENTER_TOP, Color32::WHITE) };
    let y = if frac >= 0.5 { r.bottom() - 2.0 } else { r.top() + 2.0 };
    painter.text(Pos2::new(r.center().x, y), anchor, label, FontId::proportional(10.5), col);
}

pub fn eval_text(kind: &str, value: i64) -> String {
    if kind == "mate" { format!("#{value}") } else { format!("{:+.2}", value as f64 / 100.0) }
}

/// Các ô đích hợp lệ của quân tại `from` (nhập thành tính theo ô vua đến, như UCI).
pub fn legal_targets(pos: &Chess, from: Square) -> Vec<Square> {
    use duckchess_core::chessx::move_squares;
    let mut v: Vec<Square> = pos.legal_moves().iter().filter(|m| move_squares(m).0 == from).map(|m| move_squares(m).1).collect();
    v.sort();
    v.dedup();
    v
}

/// Tìm nước đi hợp lệ `from→to`; phong cấp mặc định là Hậu (hoặc quân `promo` nếu chỉ định).
pub fn find_move(pos: &Chess, from: Square, to: Square, promo: Option<Role>) -> Option<shakmaty::Move> {
    use duckchess_core::chessx::move_squares;
    let cands: Vec<_> = pos.legal_moves().iter().filter(|m| move_squares(m) == (from, to)).cloned().collect();
    if cands.is_empty() { return None; }
    cands.iter().find(|m| m.promotion() == Some(promo.unwrap_or(Role::Queen))).or_else(|| cands.first()).cloned()
}

pub fn king_in_check(pos: &Chess) -> Option<Square> {
    if pos.is_check() { pos.board().king_of(pos.turn()) } else { None }
}
