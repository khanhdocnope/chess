//! Engine cờ vua dự phòng thuần Rust (negamax alpha-beta + quiescence + PST).
//!
//! Bản Python bắt buộc có Stockfish; bản Rust tự động dùng engine này khi không tìm thấy
//! Stockfish, và dùng nó cho các mức Elo thấp khi chơi với máy (1350/1700/2200) để mô phỏng
//! sức cờ người. Khi có Stockfish, UCI_Elo được dùng thay thế ở các mức đó.

use shakmaty::{Chess, Color, Move, Piece, Position, Role, Square};
use std::time::Instant;

pub const MATE_SCORE: i32 = 100_000;

fn piece_value(role: Role) -> i32 {
    match role {
        Role::Pawn => 100,
        Role::Knight => 320,
        Role::Bishop => 330,
        Role::Rook => 500,
        Role::Queen => 950,
        Role::King => 20_000,
    }
}

// PST từ góc nhìn Trắng, chỉ số theo rank-major từ rank 8 xuống rank 1 (a8..h1) như bảng kinh điển.
const PST_PAWN: [i32; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0, //
    50, 50, 50, 50, 50, 50, 50, 50, //
    10, 10, 20, 30, 30, 20, 10, 10, //
    5, 5, 10, 25, 25, 10, 5, 5, //
    0, 0, 0, 20, 20, 0, 0, 0, //
    5, -5, -10, 0, 0, -10, -5, 5, //
    5, 10, 10, -20, -20, 10, 10, 5, //
    0, 0, 0, 0, 0, 0, 0, 0,
];
const PST_KNIGHT: [i32; 64] = [
    -50, -40, -30, -30, -30, -30, -40, -50, //
    -40, -20, 0, 0, 0, 0, -20, -40, //
    -30, 0, 10, 15, 15, 10, 0, -30, //
    -30, 5, 15, 20, 20, 15, 5, -30, //
    -30, 0, 15, 20, 20, 15, 0, -30, //
    -30, 5, 10, 15, 15, 10, 5, -30, //
    -40, -20, 0, 5, 5, 0, -20, -40, //
    -50, -40, -30, -30, -30, -30, -40, -50,
];
const PST_BISHOP: [i32; 64] = [
    -20, -10, -10, -10, -10, -10, -10, -20, //
    -10, 0, 0, 0, 0, 0, 0, -10, //
    -10, 0, 5, 10, 10, 5, 0, -10, //
    -10, 5, 5, 10, 10, 5, 5, -10, //
    -10, 0, 10, 10, 10, 10, 0, -10, //
    -10, 10, 10, 10, 10, 10, 10, -10, //
    -10, 5, 0, 0, 0, 0, 5, -10, //
    -20, -10, -10, -10, -10, -10, -10, -20,
];
const PST_ROOK: [i32; 64] = [
    0, 0, 0, 0, 0, 0, 0, 0, //
    5, 10, 10, 10, 10, 10, 10, 5, //
    -5, 0, 0, 0, 0, 0, 0, -5, //
    -5, 0, 0, 0, 0, 0, 0, -5, //
    -5, 0, 0, 0, 0, 0, 0, -5, //
    -5, 0, 0, 0, 0, 0, 0, -5, //
    -5, 0, 0, 0, 0, 0, 0, -5, //
    0, 0, 0, 5, 5, 0, 0, 0,
];
const PST_QUEEN: [i32; 64] = [
    -20, -10, -10, -5, -5, -10, -10, -20, //
    -10, 0, 0, 0, 0, 0, 0, -10, //
    -10, 0, 5, 5, 5, 5, 0, -10, //
    -5, 0, 5, 5, 5, 5, 0, -5, //
    0, 0, 5, 5, 5, 5, 0, -5, //
    -10, 5, 5, 5, 5, 5, 0, -10, //
    -10, 0, 5, 0, 0, 0, 0, -10, //
    -20, -10, -10, -5, -5, -10, -10, -20,
];
const PST_KING_MG: [i32; 64] = [
    -30, -40, -40, -50, -50, -40, -40, -30, //
    -30, -40, -40, -50, -50, -40, -40, -30, //
    -30, -40, -40, -50, -50, -40, -40, -30, //
    -30, -40, -40, -50, -50, -40, -40, -30, //
    -20, -30, -30, -40, -40, -30, -30, -20, //
    -10, -20, -20, -20, -20, -20, -20, -10, //
    20, 20, 0, 0, 0, 0, 20, 20, //
    20, 30, 10, 0, 0, 10, 30, 20,
];

fn pst(role: Role, sq: Square, color: Color) -> i32 {
    // Bảng viết theo thứ tự a8..h1 cho quân Trắng; quân Đen dùng bảng đối xứng dọc.
    let file = (sq.file() as usize) % 8;
    let rank = sq.rank() as usize; // Rank1 = 0
    let idx = if color == Color::White {
        (7 - rank) * 8 + file
    } else {
        rank * 8 + file
    };
    match role {
        Role::Pawn => PST_PAWN[idx],
        Role::Knight => PST_KNIGHT[idx],
        Role::Bishop => PST_BISHOP[idx],
        Role::Rook => PST_ROOK[idx],
        Role::Queen => PST_QUEEN[idx],
        Role::King => PST_KING_MG[idx],
    }
}

/// Đánh giá tĩnh từ góc nhìn bên sắp đi (side-to-move).
pub fn evaluate(pos: &Chess) -> i32 {
    if pos.is_checkmate() {
        return -MATE_SCORE;
    }
    if pos.is_stalemate() || pos.is_insufficient_material() {
        return 0;
    }
    let mut score = 0i32;
    let board = pos.board();
    for sq in board.occupied() {
        if let Some(p) = board.piece_at(sq) {
            let v = piece_value(p.role) + pst(p.role, sq, p.color);
            if p.color == Color::White {
                score += v;
            } else {
                score -= v;
            }
        }
    }
    if pos.turn() == Color::White {
        score
    } else {
        -score
    }
}

struct Searcher {
    deadline: Instant,
    aborted: bool,
    nodes: u64,
}

impl Searcher {
    fn order_moves(pos: &Chess, moves: &mut [Move]) {
        let board = pos.board();
        moves.sort_by_key(|m| {
            std::cmp::Reverse(score_ordering(board, m))
        });
    }

    fn quiescence(&mut self, pos: &Chess, alpha: i32, beta: i32, ply: i32) -> i32 {
        self.nodes += 1;
        if self.nodes & 2047 == 0 && Instant::now() >= self.deadline {
            self.aborted = true;
            return alpha;
        }
        let stand_pat = evaluate(pos);
        if stand_pat >= beta {
            return beta;
        }
        let mut best = stand_pat;
        let mut a = alpha.max(best);
        let mut captures: Vec<Move> = pos
            .legal_moves()
            .into_iter()
            .filter(|m| m.is_capture() || m.is_promotion())
            .collect();
        Self::order_moves(pos, &mut captures);
        for mv in captures {
            let next = match pos.clone().play(&mv) {
                Ok(p) => p,
                Err(_) => continue,
            };
            let score = -self.quiescence(&next, -beta, -a, ply + 1);
            if self.aborted {
                return best;
            }
            if score > best {
                best = score;
            }
            if best > a {
                a = best;
            }
            if a >= beta {
                break;
            }
        }
        best
    }

    fn negamax(&mut self, pos: &Chess, depth: i32, alpha: i32, beta: i32, ply: i32) -> (i32, Vec<Move>) {
        self.nodes += 1;
        if depth == 0 {
            return (self.quiescence(pos, alpha, beta, ply), Vec::new());
        }
        if self.nodes & 2047 == 0 && Instant::now() >= self.deadline {
            self.aborted = true;
        }
        if pos.is_checkmate() {
            return (-(MATE_SCORE - ply), Vec::new());
        }
        if pos.is_stalemate() || pos.is_insufficient_material() || pos.halfmoves() >= 100 {
            return (0, Vec::new());
        }
        let mut moves: Vec<Move> = pos.legal_moves().into_iter().collect();
        if moves.is_empty() {
            return (0, Vec::new());
        }
        Self::order_moves(pos, &mut moves);
        let mut best = i32::MIN / 2;
        let mut best_pv: Vec<Move> = Vec::new();
        let mut a = alpha;
        for mv in moves {
            let next = match pos.clone().play(&mv) {
                Ok(p) => p,
                Err(_) => continue,
            };
            let (child_score, child_pv) = self.negamax(&next, depth - 1, -beta, -a, ply + 1);
            let score = -child_score;
            if self.aborted {
                break;
            }
            if score > best {
                best = score;
                let mut pv = vec![mv.clone()];
                pv.extend(child_pv);
                best_pv = pv;
            }
            if best > a {
                a = best;
            }
            if a >= beta {
                break;
            }
        }
        (best, best_pv)
    }
}

fn score_ordering(board: &shakmaty::Board, m: &Move) -> i32 {
    let mut s = 0;
    if let Some(cap) = m.capture() {
        let attacker = board.piece_at(m.from().unwrap_or(m.to())).map(|p: Piece| piece_value(p.role)).unwrap_or(100);
        s += 10 * piece_value(cap) - attacker / 100;
    }
    if m.promotion().is_some() {
        s += piece_value(Role::Queen);
    }
    s
}

/// Một dòng phân tích thô từ builtin engine (điểm quy về góc nhìn Trắng).
#[derive(Debug, Clone)]
pub struct RawLine {
    pub pv: Vec<Move>,
    pub score_white_pov: i32, // cp, hoặc mate*1000-ish qua MATE_SCORE
    pub depth: i32,
    pub nodes: u64,
}

pub struct BuiltinParams {
    pub depth: i32,
    pub multipv: usize,
    pub movetime_ms: u64,
    /// Mức "sức người": 0.0 = mạnh nhất (Max); >0: tỉ lệ chọn nước kém hơn trong top-k (mô phỏng Elo thấp).
    pub blunder_rate: f64,
    pub seed: u64,
}

fn xorshift(state: &mut u64) -> u64 {
    let mut x = if *state == 0 { 0x9E3779B97F4A7C15 } else { *state };
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

/// Tìm kiếm ở độ sâu cho trước, trả về các dòng MultiPV tốt nhất trước.
pub fn search(pos: &Chess, params: &BuiltinParams) -> Vec<RawLine> {
    let deadline = Instant::now() + std::time::Duration::from_millis(params.movetime_ms.max(10));
    let mut searcher = Searcher {
        deadline,
        aborted: false,
        nodes: 0,
    };
    let mut moves: Vec<Move> = pos.legal_moves().into_iter().collect();
    Searcher::order_moves(pos, &mut moves);
    let mut scored: Vec<(i32, Vec<Move>)> = Vec::new();
    let mut alpha = i32::MIN / 2;
    for mv in &moves {
        let next = match pos.clone().play(mv) {
            Ok(p) => p,
            Err(_) => continue,
        };
        let (score, child_pv) = searcher.negamax(&next, params.depth - 1, i32::MIN / 2, -alpha, 1);
        let score = -score;
        if searcher.aborted {
            break;
        }
        let mut pv = vec![mv.clone()];
        pv.extend(child_pv);
        scored.push((score, pv));
        if score > alpha {
            alpha = score;
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0));

    // Mô phỏng sai lầm cho mức Elo thấp: đôi khi hạ dòng tốt nhất xuống hạng thấp hơn.
    let mut seed = params.seed;
    if params.blunder_rate > 0.0 && scored.len() > 1 {
        let r = (xorshift(&mut seed) % 10_000) as f64 / 10_000.0;
        if r < params.blunder_rate {
            let worst_rank = (scored.len() / 2).max(1);
            let r2 = (xorshift(&mut seed) as usize) % worst_rank.min(scored.len() - 1);
            if r2 > 0 {
                scored.swap(0, r2);
            }
        }
    }

    let turn_white = pos.turn() == Color::White;
    scored
        .into_iter()
        .take(params.multipv.max(1))
        .map(|(score_stm, pv)| RawLine {
            pv,
            score_white_pov: if turn_white { score_stm } else { -score_stm },
            depth: params.depth,
            nodes: searcher.nodes,
        })
        .collect()
}

/// Ánh xạ mức máy (khớp play_tab.py: 1350/1700/2200/Max) sang tham số builtin.
/// Khi có Stockfish, GUI dùng UCI_Elo; hàm này chỉ dùng cho fallback/quân xanh.
pub fn level_params(elo_level: i32, movetime_ms: u64, multipv: usize, seed: u64) -> BuiltinParams {
    let (depth, blunder) = match elo_level {
        1350 => (2, 0.35),
        1700 => (3, 0.12),
        2200 => (3, 0.03),
        _ => (4, 0.0), // Max
    };
    BuiltinParams {
        depth,
        multipv,
        movetime_ms,
        blunder_rate: blunder,
        seed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{parse_fen, uci_of};

    #[test]
    fn finds_mate_in_one() {
        // Fool's mate: 1.f3 e5 2.g4, Đen đi Qh4#
        let pos = parse_fen("rnbqkbnr/pppp1ppp/8/4p3/6P1/5P2/PPPPP2P/RNBQKBNR b KQkq - 0 2").unwrap();
        let lines = search(
            &pos,
            &BuiltinParams { depth: 2, multipv: 1, movetime_ms: 500, blunder_rate: 0.0, seed: 1 },
        );
        assert_eq!(lines.len(), 1);
        assert_eq!(uci_of(&lines[0].pv[0]), "d8h4");
    }

    #[test]
    fn winning_capture_chosen() {
        // Trắng ăn Hậu bằng Tốt: ... xe4? thiết lập: Trắng Tốt c5, Đen Hậu b6 vô bảo vệ → cxb6
        let pos = parse_fen("4k3/8/1q6/2P5/8/8/8/4K3 w - - 0 1").unwrap();
        let lines = search(
            &pos,
            &BuiltinParams { depth: 2, multipv: 1, movetime_ms: 500, blunder_rate: 0.0, seed: 1 },
        );
        assert_eq!(uci_of(&lines[0].pv[0]), "c5b6");
        assert!(
            lines[0].score_white_pov > 0,
            "score={} pv={:?}",
            lines[0].score_white_pov,
            lines[0].pv.iter().map(uci_of).collect::<Vec<_>>()
        ); // ăn Hậu → còn Tốt thắng Vua trần
    }

    #[test]
    fn multipv_sorted() {
        let pos = parse_fen(crate::game::STARTING_FEN).unwrap();
        let lines = search(
            &pos,
            &BuiltinParams { depth: 2, multipv: 3, movetime_ms: 1000, blunder_rate: 0.0, seed: 1 },
        );
        assert_eq!(lines.len(), 3);
        assert!(lines[0].score_white_pov >= lines[1].score_white_pov);
    }
}
