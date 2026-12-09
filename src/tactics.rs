//! 46 puzzle chiến thuật từ `desktop/tactics_data.py` (puzzles.json), kèm
//! `explain_tactic_move` port nguyên bản sang Rust (giải thích tiếng Việt theo từng nước).

use crate::game::{move_from_uci, parse_fen, san_of, sq_name};
use serde::Deserialize;
use shakmaty::{Color, Position, Role};
use std::sync::OnceLock;

#[derive(Debug, Deserialize, Clone)]
pub struct TacticPuzzle {
    pub id: String,
    pub title: String,
    pub category: String,
    pub difficulty: String,
    pub fen: String,
    pub orientation: String,
    pub solution: Vec<String>,
    pub hint: String,
    pub explanation: String,
}

#[derive(Debug, Deserialize)]
struct PuzzlesData {
    categories: Vec<String>,
    puzzles: Vec<TacticPuzzle>,
}

static DATA: OnceLock<PuzzlesData> = OnceLock::new();

fn data() -> &'static PuzzlesData {
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/puzzles.json")).expect("puzzles.json hợp lệ")
    })
}

pub fn categories() -> &'static [String] {
    &data().categories
}

pub fn puzzles() -> &'static [TacticPuzzle] {
    &data().puzzles
}

pub fn puzzle_by_id(id: &str) -> Option<&'static TacticPuzzle> {
    puzzles().iter().find(|p| p.id == id)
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

fn piece_value(role: Role) -> i32 {
    match role {
        Role::Pawn => 1,
        Role::Knight => 3,
        Role::Bishop => 3,
        Role::Rook => 5,
        Role::Queen => 9,
        Role::King => 100,
    }
}

/// Port `explain_tactic_move`: vì sao nước ở bước `step_index` lại hiệu quả.
pub fn explain_tactic_move(puzzle: &TacticPuzzle, step_index: usize) -> String {
    if step_index >= puzzle.solution.len() {
        return puzzle.explanation.clone();
    }
    let mut board = match parse_fen(&puzzle.fen) {
        Ok(b) => b,
        Err(_) => return puzzle.explanation.clone(),
    };
    for uci in &puzzle.solution[..step_index] {
        let mv = match move_from_uci(&board, uci) {
            Some(m) => m,
            None => return puzzle.explanation.clone(),
        };
        board = match board.clone().play(&mv) {
            Ok(b) => b,
            Err(_) => return puzzle.explanation.clone(),
        };
    }
    let mv = match move_from_uci(&board, &puzzle.solution[step_index]) {
        Some(m) => m,
        None => return puzzle.explanation.clone(),
    };
    let san = san_of(&board, &mv);
    let (from_sq, to_sq) = (mv.from(), crate::game::move_squares(&mv).1);
    let mover_name = from_sq
        .and_then(|f| board.board().piece_at(f))
        .map(|p| piece_vn(p.role))
        .unwrap_or("Quân");
    let captured_name: Option<String> = if mv.is_en_passant() {
        Some("Tốt".to_string())
    } else if mv.is_capture() {
        mv.capture().map(|r| piece_vn(r).to_lowercase())
    } else {
        None
    };
    let after = match board.clone().play(&mv) {
        Ok(b) => b,
        Err(_) => return puzzle.explanation.clone(),
    };

    let mut reasons: Vec<String> = Vec::new();
    match &captured_name {
        Some(cn) => reasons.push(format!("ăn {cn} tại {}", sq_name(to_sq))),
        None => reasons.push(format!("đưa {mover_name} tới {}", sq_name(to_sq))),
    }
    if let Some(promo) = mv.promotion() {
        reasons.push(format!("phong cấp {}", piece_vn(promo)));
    }
    let is_mate = after.is_checkmate();
    if is_mate {
        reasons.push("chiếu hết ngay lập tức vì Vua đối thủ không còn ô thoát".to_string());
    } else {
        if after.is_check() {
            reasons.push("chiếu Vua buộc đối thủ phải xử lý".to_string());
        }
        // Các quân bị nước mới tấn công (đúng điều kiện bản gốc: giá trị >=3 hoặc không bị bảo vệ ngược).
        let occ = after.board().occupied();
        let mut targets: Vec<String> = Vec::new();
        for sq in after.board().attacks_from(to_sq) {
            if let Some(target) = after.board().piece_at(sq) {
                if target.color == after.turn() {
                    let defended = !after.board().attacks_to(sq, after.turn(), occ).is_empty();
                    if piece_value(target.role) >= 3 || !defended {
                        targets.push(format!("{} {}", piece_vn(target.role), sq_name(sq)));
                    }
                }
            }
        }
        if targets.len() >= 2 {
            reasons.push(format!("tấn công cùng lúc {} và {}", targets[0], targets[1]));
        }
        // Ghim: quân của ta (vừa đi) ghim chặt quân địch nào đó vào Vua địch.
        'outer: for sq in after.board().occupied() {
            if let Some(piece) = after.board().piece_at(sq) {
                if piece.color == after.turn() && piece.role != Role::King {
                    if is_pinned(&after, after.turn(), sq) {
                        reasons.push(format!(
                            "ghim chặt {} {} vào Vua",
                            piece_vn(piece.role),
                            sq_name(sq)
                        ));
                        break 'outer;
                    }
                }
            }
        }
    }
    let cat_hint = match puzzle.category.as_str() {
        "Đòn đôi (Fork)" => Some("tạo đòn đôi khiến đối thủ chỉ cứu được một quân"),
        "Ghim quân (Pin)" => Some("khai thác quân bị ghim không thể di chuyển"),
        "Xiên quân (Skewer)" => Some("xiên quân đứng sau khi quân phía trước buộc phải né"),
        "Chiếu mở (Discovered)" => Some("mở đường cho quân phía sau tung đòn bất ngờ"),
        "Đánh lạc hướng (Deflection)" => Some("kéo quân phòng thủ rời khỏi vị trí then chốt"),
        "Chiếu hết kinh điển (Mate)" => Some("khép kín mọi đường thoát của Vua đối thủ"),
        "Hy sinh phá thành (Sacrifice)" => Some("hy sinh có tính toán để phá vỡ hệ thống phòng thủ"),
        "Tàn cuộc chiến thuật (Endgame)" => Some("tạo lợi thế quyết định trong tàn cuộc"),
        _ => Some("giành ưu thế chiến thuật quyết định"),
    };
    if !after.is_checkmate() {
        if let Some(h) = cat_hint {
            reasons.push(h.to_string());
        }
    }
    format!("Vì sao đi {san}: {}.", reasons.join(", "))
}

/// Kiểm tra quân tại `sq` của `color` có bị ghim tuyệt đối vào Vua không (đường thẳng qua Vua).
fn is_pinned(pos: &shakmaty::Chess, color: Color, sq: shakmaty::Square) -> bool {
    let board = pos.board();
    let king_sq = match board.king_of(color) {
        Some(k) => k,
        None => return false,
    };
    // Nếu sq thẳng hàng với Vua theo hàng/cột/chéo và giữa sq–Vua trống, kiểm tra quân địch đầu đường còn lại.
    let kf = king_sq.file() as i32;
    let kr = king_sq.rank() as i32;
    let pf = sq.file() as i32;
    let pr = sq.rank() as i32;
    let df_raw = pf - kf;
    let dr_raw = pr - kr;
    let df = df_raw.signum();
    let dr = dr_raw.signum();
    if df == 0 && dr == 0 {
        return false;
    }
    if !(df_raw == 0 || dr_raw == 0 || df_raw.abs() == dr_raw.abs()) {
        return false;
    }
    // Các ô giữa Vua và quân đang xét phải trống.
    let mut f = kf + df;
    let mut r = kr + dr;
    while (f, r) != (pf, pr) {
        let mid = shakmaty::Square::from_coords(
            shakmaty::File::new(f as u32),
            shakmaty::Rank::new(r as u32),
        );
        if board.piece_at(mid).is_some() {
            return false;
        }
        f += df;
        r += dr;
    }
    // Từ quân đang xét đi tiếp cùng hướng phải gặp quân địch trượt (Xe/Hậu theo hàng cột, Tượng/Hậu chéo).
    let diagonal = df != 0 && dr != 0;
    let mut f = pf + df;
    let mut r = pr + dr;
    while (0..8).contains(&f) && (0..8).contains(&r) {
        let s = shakmaty::Square::from_coords(
            shakmaty::File::new(f as u32),
            shakmaty::Rank::new(r as u32),
        );
        if let Some(p) = board.piece_at(s) {
            if p.color != color {
                let ok = if diagonal {
                    matches!(p.role, Role::Bishop | Role::Queen)
                } else {
                    matches!(p.role, Role::Rook | Role::Queen)
                };
                return ok;
            }
            return false;
        }
        f += df;
        r += dr;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puzzles_loaded_and_legal() {
        assert_eq!(puzzles().len(), 46);
        assert_eq!(categories().len(), 9);
        for p in puzzles() {
            let mut pos = parse_fen(&p.fen).unwrap_or_else(|e| panic!("{}: {e}", p.id));
            for uci in &p.solution {
                let mv = move_from_uci(&pos, uci).unwrap_or_else(|| panic!("{}: {uci}", p.id));
                pos = pos.clone().play(&mv).unwrap();
            }
        }
    }

    #[test]
    fn explain_first_move() {
        let p = &puzzles()[0];
        let txt = explain_tactic_move(p, 0);
        assert!(txt.starts_with("Vì sao đi "), "txt={txt}");
        assert!(explain_tactic_move(p, 99) == p.explanation);
    }

    #[test]
    fn orientation_matches_turn() {
        for p in puzzles() {
            let pos = parse_fen(&p.fen).unwrap();
            let turn_white = pos.turn() == Color::White;
            assert_eq!(turn_white, p.orientation == "white", "{}", p.id);
        }
    }
}


