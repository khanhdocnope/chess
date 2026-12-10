//! 8 chủ đề chiến thuật + 100 puzzle luyện tập (dữ liệu trích sang `data/puzzles.json`).

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use shakmaty::{Chess, Color, Move, Position, Role};

use crate::chessx::*;

const RAW: &str = include_str!("../data/puzzles.json");

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TacticPuzzle {
    pub id: String,
    pub title: String,
    pub category: String,
    pub difficulty: String, // "Dễ" | "Cơ bản" | "Trung bình" | "Nâng cao"
    pub fen: String,
    pub orientation: String, // "white" | "black"
    pub solution: Vec<String>,
    pub hint: String,
    pub explanation: String,
}

#[derive(Deserialize)]
struct RawPuzzles {
    categories: Vec<String>,
    tactics: Vec<TacticPuzzle>,
    general: Vec<TacticPuzzle>,
}

fn raw() -> &'static RawPuzzles {
    static CELL: OnceLock<RawPuzzles> = OnceLock::new();
    CELL.get_or_init(|| serde_json::from_str(RAW).expect("puzzles.json hợp lệ"))
}

pub fn categories() -> &'static [String] {
    &raw().categories
}
/// Các đòn chiến thuật theo chủ đề (tab "Đòn chiến thuật").
pub fn tactic_puzzles() -> &'static [TacticPuzzle] {
    &raw().tactics
}
/// 100 puzzle chung (Dễ / Trung bình / Nâng cao) đã kiểm chứng bằng Stockfish.
pub fn general_puzzles() -> &'static [TacticPuzzle] {
    &raw().general
}

fn piece_vn(role: Role) -> &'static str {
    match role {
        Role::Pawn => "Tốt",
        Role::Knight => "Mã",
        Role::Bishop => "Tượng",
        Role::Rook => "Xe",
        Role::Queen => "Hậu",
        Role::King => "Vua",
    }
}

fn tactic_value(role: Role) -> i32 {
    if role == Role::King { 100 } else { piece_value(role) }
}

fn category_hint(cat: &str) -> Option<&'static str> {
    Some(match cat {
        "Đòn đôi (Fork)" => "tạo đòn đôi khiến đối thủ chỉ cứu được một quân",
        "Ghim quân (Pin)" => "khai thác quân bị ghim không thể di chuyển",
        "Xiên quân (Skewer)" => "xiên quân đứng sau khi quân phía trước buộc phải né",
        "Chiếu mở (Discovered)" => "mở đường cho quân phía sau tung đòn bất ngờ",
        "Đánh lạc hướng (Deflection)" => "kéo quân phòng thủ rời khỏi vị trí then chốt",
        "Chiếu hết kinh điển (Mate)" => "khép kín mọi đường thoát của Vua đối thủ",
        "Hy sinh phá thành (Sacrifice)" => "hy sinh có tính toán để phá vỡ hệ thống phòng thủ",
        "Tàn cuộc chiến thuật (Endgame)" => "tạo lợi thế quyết định trong tàn cuộc",
        "Puzzle" => "giành ưu thế chiến thuật quyết định",
        _ => return None,
    })
}

/// Giải thích tiếng Việt vì sao nước `step_index` của lời giải có hiệu lực.
pub fn explain_tactic_move(puzzle: &TacticPuzzle, step_index: usize) -> String {
    if step_index >= puzzle.solution.len() {
        return puzzle.explanation.clone();
    }
    let Ok(mut board) = parse_fen(&puzzle.fen) else { return puzzle.explanation.clone() };
    for uci in &puzzle.solution[..step_index] {
        match parse_uci(&board, uci) {
            Some(m) => push(&mut board, &m),
            None => return puzzle.explanation.clone(),
        }
    }
    let Some(mv) = parse_uci(&board, &puzzle.solution[step_index]) else {
        return puzzle.explanation.clone();
    };
    let san = san_of(&board, &mv);
    let (from, to) = move_squares(&mv);
    let mover_name = board.board().piece_at(from).map(|p| piece_vn(p.role)).unwrap_or("Quân");
    let to_name = square_name(to);
    let captured_name: Option<&str> = match (&mv, board.board().piece_at(to)) {
        (Move::EnPassant { .. }, _) => Some("Tốt"),
        (_, Some(p)) => Some(piece_vn(p.role)),
        _ => None,
    };
    let after_pos: Chess = after(&board, &mv);

    let mut reasons: Vec<String> = vec![];
    match captured_name {
        Some(c) => reasons.push(format!("ăn {c} tại {to_name}")),
        None => reasons.push(format!("đưa {mover_name} tới {to_name}")),
    }
    if let Some(promo) = mv.promotion() {
        reasons.push(format!("phong cấp {}", piece_vn(promo)));
    }
    let is_mate = after_pos.is_checkmate();
    if is_mate {
        reasons.push("chiếu hết ngay lập tức vì Vua đối thủ không còn ô thoát".into());
    } else {
        if after_pos.is_check() {
            reasons.push("chiếu Vua buộc đối thủ phải xử lý".into());
        }
        let side = after_pos.turn();
        let mut targets: Vec<String> = vec![];
        for sq in after_pos.board().attacks_from(to) {
            if let Some(t) = after_pos.board().piece_at(sq) {
                if t.color == side && (tactic_value(t.role) >= 3 || !is_attacked_by(&after_pos, side, sq)) {
                    targets.push(format!("{} {}", piece_vn(t.role), square_name(sq)));
                }
            }
        }
        if targets.len() >= 2 {
            reasons.push(format!("tấn công cùng lúc {} và {}", targets[0], targets[1]));
        }
        // python-chess duyệt piece_map từ h8 xuống a1
        let mut pieces: Vec<_> = after_pos.board().clone().into_iter().collect();
        pieces.sort_by_key(|(sq, _)| std::cmp::Reverse(*sq as u32));
        for (sq, piece) in pieces {
            if piece.color == side && piece.role != Role::King && is_pinned(&after_pos, side, sq) {
                reasons.push(format!("ghim chặt {} {} vào Vua", piece_vn(piece.role), square_name(sq)));
                break;
            }
        }
    }
    if let Some(h) = category_hint(&puzzle.category) {
        if !is_mate {
            reasons.push(h.into());
        }
    }
    format!("Vì sao đi {san}: {}.", reasons.join(", "))
}

pub fn side_name(c: Color) -> &'static str {
    if c == Color::White { "Trắng" } else { "Đen" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_solutions_are_legal() {
        assert_eq!(tactic_puzzles().len(), 46);
        assert_eq!(general_puzzles().len(), 100);
        for p in tactic_puzzles().iter().chain(general_puzzles()) {
            let mut b = parse_fen(&p.fen).unwrap_or_else(|e| panic!("{}: {e}", p.id));
            for u in &p.solution {
                let m = parse_uci(&b, u).unwrap_or_else(|| panic!("{}: {u} bất hợp lệ", p.id));
                push(&mut b, &m);
            }
            // ô cờ của người chơi = bên đi đầu tiên
            let turn = parse_fen(&p.fen).unwrap().turn();
            assert_eq!(color_name(turn), p.orientation, "{}", p.id);
        }
    }

    #[test]
    fn explanation_for_first_fork() {
        let p = &tactic_puzzles()[0];
        let s = explain_tactic_move(p, 0);
        assert!(s.starts_with("Vì sao đi Ne2+: "), "{s}");
    }

    #[test]
    fn out_of_range_returns_static_explanation() {
        let p = &tactic_puzzles()[0];
        assert_eq!(explain_tactic_move(p, 99), p.explanation);
    }
}
