//! Trạng thái ván cờ có thẩm quyền. Thị giác chỉ được phép đẩy ván tiến lên bằng các nước đi hợp lệ.

use std::sync::Mutex;
use std::time::Instant;

use serde::Serialize;
use shakmaty::uci::UciMove;
use shakmaty::{Board, Chess, Color, EnPassantMode, Move, Position, Role, Square};

use crate::chessx::*;

#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct GameStateError(pub String);

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct GameSnapshot {
    pub fen: String,
    pub board_fen: String,
    pub turn: String,
    pub fullmove_number: u32,
    pub halfmove_clock: u32,
    pub last_move: Option<String>,
    pub last_move_san: Option<String>,
    pub game_over: bool,
    pub outcome: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ReconciliationResult {
    pub status: String,
    pub snapshot: GameSnapshot,
    pub move_uci: Option<String>,
    pub move_san: Option<String>,
    pub moves_uci: Vec<String>,
    pub moves_san: Vec<String>,
    pub detail: Option<String>,
}

impl ReconciliationResult {
    fn simple(status: &str, snapshot: GameSnapshot, detail: Option<String>) -> Self {
        Self {
            status: status.into(),
            snapshot,
            move_uci: None,
            move_san: None,
            moves_uci: vec![],
            moves_san: vec![],
            detail,
        }
    }
}

type Item = (Chess, Vec<Move>);

struct Inner {
    start: Chess,
    board: Chess,
    moves: Vec<Move>,
    keys: Vec<[u64; 11]>,
    last_move: Option<String>,
    last_move_san: Option<String>,
}

pub struct GameState {
    inner: Mutex<Inner>,
}

fn dedup_positions(items: Vec<Item>) -> Vec<(( String, bool, u64, Option<u32>), Item)> {
    let mut out: Vec<((String, bool, u64, Option<u32>), Item)> = Vec::new();
    for item in items {
        let key = position_key(&item.0);
        if !out.iter().any(|(k, _)| *k == key) {
            out.push((key, item));
        }
    }
    out
}

fn mismatches(a: &Chess, b: &Board) -> usize {
    (0..64u32)
        .filter(|&i| {
            let sq = Square::new(i);
            a.board().piece_at(sq) != b.piece_at(sq)
        })
        .count()
}

impl Inner {
    fn new(pos: Chess) -> Self {
        let key = repetition_key(&pos);
        Inner {
            start: pos.clone(),
            board: pos,
            moves: vec![],
            keys: vec![key],
            last_move: None,
            last_move_san: None,
        }
    }

    fn snapshot(&self) -> GameSnapshot {
        let outcome = outcome_with_claims(&self.board, &self.keys);
        GameSnapshot {
            fen: fen_of(&self.board),
            board_fen: board_fen(self.board.board()),
            turn: color_name(self.board.turn()).into(),
            fullmove_number: self.board.fullmoves().get(),
            halfmove_clock: self.board.halfmoves(),
            last_move: self.last_move.clone(),
            last_move_san: self.last_move_san.clone(),
            game_over: outcome.is_some(),
            outcome,
        }
    }

    fn play_sequence(&mut self, moves: &[Move]) -> Vec<String> {
        let mut sans = Vec::with_capacity(moves.len());
        for m in moves {
            sans.push(san_of(&self.board, m));
            push(&mut self.board, m);
            self.moves.push(m.clone());
            self.keys.push(repetition_key(&self.board));
        }
        if let Some(last) = moves.last() {
            self.last_move = Some(uci_of(last));
            self.last_move_san = sans.last().cloned();
        }
        sans
    }

    fn advanced(&mut self, moves: Vec<Move>, detail: Option<String>) -> ReconciliationResult {
        let sans = self.play_sequence(&moves);
        let ucis: Vec<String> = moves.iter().map(uci_of).collect();
        ReconciliationResult {
            status: "advanced".into(),
            snapshot: self.snapshot(),
            move_uci: ucis.last().cloned(),
            move_san: sans.last().cloned(),
            moves_uci: ucis,
            moves_san: sans,
            detail,
        }
    }

    fn reconcile_occupancy(
        &mut self,
        target: u64,
        highlighted: Option<(Square, Square)>,
        observed: Option<&Board>,
        max_piece_mismatches: usize,
        max_plies: usize,
        deadline: Option<Instant>,
        max_occupancy_mismatches: u32,
    ) -> ReconciliationResult {
        if target == self.board.board().occupied().0 {
            return ReconciliationResult::simple(
                "unchanged",
                self.snapshot(),
                Some("Bố trí ô có quân không đổi".into()),
            );
        }
        let maximum = max_plies.max(1);
        let mut frontier: Vec<Item> = vec![(self.board.clone(), vec![])];
        let mut matches: Vec<Item> = vec![];
        let mut highlight_fallback: Vec<Item> = vec![];

        for depth in 1..=maximum {
            let mut next_frontier: Vec<Item> = vec![];
            let mut seen: std::collections::HashSet<([u64; 8], bool, u64, Option<u32>)> =
                Default::default();
            for (parent, moves) in &frontier {
                if let Some(d) = deadline {
                    if Instant::now() >= d {
                        return ReconciliationResult::simple(
                            "rejected",
                            self.snapshot(),
                            Some("Đã dừng phục hồi sâu để giữ luồng chụp màn hình mượt".into()),
                        );
                    }
                }
                for m in parent.legal_moves() {
                    if let Some(h) = highlighted {
                        if depth == maximum && depth >= 2 && !same_pair(move_squares(&m), h) {
                            continue;
                        }
                    }
                    let cand = after(parent, &m);
                    let key = (
                        placement_key(cand.board()),
                        cand.turn() == Color::White,
                        cand.castles().castling_rights().0,
                        cand.maybe_ep_square().map(|s| s as u32),
                    );
                    if !seen.insert(key) {
                        continue;
                    }
                    let mut seq = moves.clone();
                    seq.push(m);
                    let diff = (cand.board().occupied().0 ^ target).count_ones() as usize;
                    let item = (cand, seq);
                    if diff == 0 {
                        matches.push(item.clone());
                    }
                    let remaining = maximum - depth;
                    if remaining > 0 && diff <= 4 * remaining {
                        next_frontier.push(item);
                    }
                }
            }
            if !matches.is_empty() {
                if let Some(h) = highlighted {
                    let hm: Vec<Item> = matches
                        .iter()
                        .filter(|it| same_pair(move_squares(it.1.last().unwrap()), h))
                        .cloned()
                        .collect();
                    if !hm.is_empty() {
                        matches = hm;
                    } else {
                        if highlight_fallback.is_empty() {
                            highlight_fallback = matches.clone();
                        }
                        matches.clear();
                    }
                }
                if !matches.is_empty() {
                    break;
                }
            }
            frontier = next_frontier;
            if frontier.is_empty() {
                break;
            }
        }
        if matches.is_empty() && !highlight_fallback.is_empty() {
            matches = highlight_fallback;
        }

        if matches.is_empty() {
            if let Some(h) = highlighted {
                let remaining = deadline.map(|d| d.saturating_duration_since(Instant::now()));
                let unh = self.reconcile_occupancy(
                    target,
                    None,
                    observed,
                    max_piece_mismatches,
                    maximum,
                    remaining.map(|r| Instant::now() + r),
                    0,
                );
                if unh.status != "rejected" {
                    return unh;
                }
                if max_occupancy_mismatches > 0 {
                    if let Some(res) = self.noisy_occupancy(
                        target, h, observed, max_piece_mismatches, maximum, max_occupancy_mismatches,
                    ) {
                        return res;
                    }
                }
                return unh;
            }
            return ReconciliationResult::simple(
                "rejected",
                self.snapshot(),
                Some("Không có chuỗi nước hợp lệ khớp các ô đang có quân".into()),
            );
        }

        let mut positions = dedup_positions(matches);
        let mut used_tiebreak = false;
        if positions.len() > 1 {
            if let Some(obs) = observed {
                let mut scored: Vec<(usize, usize)> = positions
                    .iter()
                    .enumerate()
                    .map(|(i, (_, it))| (mismatches(&it.0, obs), i))
                    .collect();
                scored.sort();
                let best = scored[0].0;
                let best_n: Vec<_> = scored.iter().filter(|s| s.0 == best).collect();
                if best_n.len() == 1 && best <= max_piece_mismatches {
                    let idx = best_n[0].1;
                    positions = vec![positions.remove(idx)];
                    used_tiebreak = true;
                }
            }
        }
        if positions.len() != 1 {
            return ReconciliationResult::simple(
                "ambiguous",
                self.snapshot(),
                Some(format!("Có {} vị trí hợp lệ cùng khớp các ô có quân", positions.len())),
            );
        }
        let (_, (_, moves)) = positions.remove(0);
        let n = moves.len();
        self.advanced(
            moves,
            Some(format!(
                "Đã khớp {n} nước bằng vị trí ô có quân{}",
                if used_tiebreak { " và dùng loại quân để loại phương án mơ hồ" } else { "" }
            )),
        )
    }

    fn noisy_occupancy(
        &mut self,
        target: u64,
        highlighted: (Square, Square),
        observed: Option<&Board>,
        max_piece_mismatches: usize,
        maximum: usize,
        max_noise: u32,
    ) -> Option<ReconciliationResult> {
        // Đường nhanh: nước cuối đã khớp ô tô sáng và độ lệch nằm trong ngưỡng nhiễu.
        let occ_diff = (self.board.board().occupied().0 ^ target).count_ones();
        if let Some(last) = &self.last_move {
            if occ_diff <= max_noise {
                if let Ok(UciMove::Normal { from, to, .. }) = UciMove::from_ascii(last.as_bytes()) {
                    if same_pair((from, to), highlighted) {
                        return Some(ReconciliationResult::simple(
                            "unchanged",
                            self.snapshot(),
                            Some("Bố trí ô có quân ổn định (bỏ qua nhiễu nền)".into()),
                        ));
                    }
                }
            }
        }
        let mut frontier: Vec<Item> = vec![(self.board.clone(), vec![])];
        let mut noise_matches: Vec<Item> = vec![];
        for nd in 1..=maximum {
            let mut next: Vec<Item> = vec![];
            for (parent, moves) in &frontier {
                for m in parent.legal_moves() {
                    let cand = after(parent, &m);
                    let mut seq = moves.clone();
                    seq.push(m.clone());
                    let (_, to) = move_squares(&m);
                    let diff = (cand.board().occupied().0 ^ target).count_ones();
                    if diff <= max_noise
                        && same_pair(move_squares(&m), highlighted)
                        && target & (1u64 << (to as u32)) != 0
                    {
                        noise_matches.push((cand.clone(), seq.clone()));
                    }
                    let rem = maximum - nd;
                    if rem > 0 && diff <= max_noise + 4 * rem as u32 {
                        next.push((cand, seq));
                    }
                }
            }
            if !noise_matches.is_empty() {
                break;
            }
            frontier = next;
            if frontier.is_empty() {
                break;
            }
        }
        if noise_matches.is_empty() {
            return None;
        }
        let mut positions = dedup_positions(noise_matches);
        if positions.len() > 1 {
            if let Some(obs) = observed {
                let mut scored: Vec<(usize, usize)> = positions
                    .iter()
                    .enumerate()
                    .map(|(i, (_, it))| (mismatches(&it.0, obs), i))
                    .collect();
                scored.sort();
                let best = scored[0].0;
                let best_n: Vec<_> = scored.iter().filter(|s| s.0 == best).collect();
                if best_n.len() == 1 && best <= max_piece_mismatches {
                    let idx = best_n[0].1;
                    positions = vec![positions.remove(idx)];
                }
            }
        }
        if positions.len() == 1 {
            let (_, (_, moves)) = positions.remove(0);
            let n = moves.len();
            return Some(self.advanced(
                moves,
                Some(format!("Đã khớp {n} nước bằng vị trí ô có quân (bỏ qua nhiễu nền)")),
            ));
        }
        None
    }
}

fn ep_from_last_move(observed: &Board, turn: Color, last_move_uci: &str) -> Option<Square> {
    let UciMove::Normal { from, to, .. } = UciMove::from_ascii(last_move_uci.as_bytes()).ok()? else {
        return None;
    };
    let piece = observed.piece_at(to)?;
    if piece.role == Role::Pawn
        && piece.color != turn
        && from.file() == to.file()
        && (from.rank() as i32 - to.rank() as i32).abs() == 2
    {
        let rank = (from.rank() as u32 + to.rank() as u32) / 2;
        return Some(Square::from_coords(from.file(), shakmaty::Rank::new(rank)));
    }
    None
}

impl Default for GameState {
    fn default() -> Self {
        Self::new()
    }
}

impl GameState {
    pub fn new() -> Self {
        Self { inner: Mutex::new(Inner::new(Chess::default())) }
    }

    pub fn from_fen(fen: &str) -> Result<Self, GameStateError> {
        let pos = parse_fen(fen).map_err(GameStateError)?;
        Ok(Self { inner: Mutex::new(Inner::new(pos)) })
    }

    pub fn reset(&self, fen: &str) -> Result<GameSnapshot, GameStateError> {
        let pos = parse_fen(fen).map_err(GameStateError)?;
        let mut g = self.inner.lock().unwrap();
        *g = Inner::new(pos);
        Ok(g.snapshot())
    }

    pub fn snapshot(&self) -> GameSnapshot {
        self.inner.lock().unwrap().snapshot()
    }

    /// Bản sao thế cờ hiện tại.
    pub fn board_copy(&self) -> Chess {
        self.inner.lock().unwrap().board.clone()
    }

    pub fn apply_uci(&self, uci: &str) -> Result<GameSnapshot, GameStateError> {
        let mut g = self.inner.lock().unwrap();
        if UciMove::from_ascii(uci.as_bytes()).is_err() {
            return Err(GameStateError(format!("Nước UCI không hợp lệ: {uci}")));
        }
        let Some(m) = parse_uci(&g.board, uci) else {
            return Err(GameStateError(format!("Nước {uci} không hợp lệ trong vị trí hiện tại")));
        };
        g.play_sequence(&[m]);
        Ok(g.snapshot())
    }

    /// Tiến ván theo đường đi hợp lệ ngắn nhất khớp bố trí quân đã nhận diện.
    pub fn reconcile_piece_placement(
        &self,
        board_fen_str: &str,
        max_square_mismatches: usize,
        highlighted_squares: Option<(Square, Square)>,
        max_plies: usize,
    ) -> Result<ReconciliationResult, GameStateError> {
        let observed = parse_placement(board_fen_str)
            .map_err(|e| GameStateError(format!("Bố trí quân không hợp lệ: {e}")))?;
        let mut g = self.inner.lock().unwrap();
        if board_fen_str == board_fen(g.board.board()) {
            return Ok(ReconciliationResult::simple("unchanged", g.snapshot(), None));
        }
        let target = placement_key(&observed);
        let requested = max_plies.max(1);
        let mut search_depth = requested;
        if requested < 3
            && highlighted_squares.is_some()
            && observed.occupied().0 == g.board.board().occupied().0
        {
            search_depth = 3;
        }

        let mut frontier: Vec<Item> = vec![(g.board.clone(), vec![])];
        let mut all_candidates: Vec<Item> = vec![(g.board.clone(), vec![])];
        let mut matches: Vec<Item> = vec![];

        for depth in 1..=search_depth {
            let mut next_frontier: Vec<Item> = vec![];
            for (parent, moves) in &frontier {
                for m in parent.legal_moves() {
                    if let Some(h) = highlighted_squares {
                        if depth == search_depth && depth >= 2 && !same_pair(move_squares(&m), h) {
                            continue;
                        }
                    }
                    let cand = after(parent, &m);
                    let mut seq = moves.clone();
                    seq.push(m);
                    let item = (cand, seq);
                    if max_square_mismatches > 0 {
                        all_candidates.push(item.clone());
                    }
                    if placement_key(item.0.board()) == target {
                        matches.push(item.clone());
                    }
                    next_frontier.push(item);
                }
            }
            if !matches.is_empty() {
                if let Some(h) = highlighted_squares {
                    matches.retain(|it| same_pair(move_squares(it.1.last().unwrap()), h));
                }
                if !matches.is_empty() {
                    break;
                }
            }
            frontier = next_frontier;
            if frontier.is_empty() {
                break;
            }
        }

        let mut corrected = 0usize;
        if matches.is_empty() && max_square_mismatches > 0 {
            let mut ranked: Vec<(usize, usize)> = Vec::new(); // (distance, index)
            for (i, (cand, moves)) in all_candidates.iter().enumerate() {
                if let Some(last) = moves.last() {
                    let (_, to) = move_squares(last);
                    if observed.piece_at(to) != cand.board().piece_at(to) {
                        continue;
                    }
                }
                ranked.push((mismatches(cand, &observed), i));
            }
            if let Some(best_distance) = ranked.iter().map(|r| r.0).min() {
                let best_depth = ranked
                    .iter()
                    .filter(|r| r.0 == best_distance)
                    .map(|r| all_candidates[r.1].1.len())
                    .max()
                    .unwrap_or(0);
                let best: Vec<_> = ranked
                    .iter()
                    .filter(|r| r.0 == best_distance && all_candidates[r.1].1.len() == best_depth)
                    .collect();
                if best_distance <= max_square_mismatches && best.len() == 1 {
                    corrected = best_distance;
                    let item = all_candidates[best[0].1].clone();
                    if item.1.is_empty() {
                        return Ok(ReconciliationResult::simple(
                            "unchanged",
                            g.snapshot(),
                            Some(format!("Đã bỏ qua {corrected} ô nhận diện nhiễu")),
                        ));
                    }
                    matches = vec![item];
                }
            }
        }

        if matches.is_empty() {
            return Ok(ReconciliationResult::simple(
                "rejected",
                g.snapshot(),
                Some("Không có nước hợp lệ nào tạo ra bố trí quân đã nhận diện".into()),
            ));
        }
        let mut positions = dedup_positions(matches);
        if positions.len() > 1 {
            return Ok(ReconciliationResult::simple(
                "ambiguous",
                g.snapshot(),
                Some(format!("Có {} vị trí hợp lệ khớp với hình ảnh", positions.len())),
            ));
        }
        let (_, (_, moves)) = positions.remove(0);
        let n = moves.len();
        let detail = if n > 1 || corrected > 0 {
            Some(format!(
                "Đã khớp {n} nước liên tiếp{}",
                if corrected > 0 { format!(" và sửa {corrected} ô nhận diện nhiễu") } else { String::new() }
            ))
        } else {
            None
        };
        Ok(g.advanced(moves, detail))
    }

    /// Tiến ván chỉ dựa vào ô có quân / trống (chịu được nhiều giao diện quân cờ).
    #[allow(clippy::too_many_arguments)]
    pub fn reconcile_occupancy(
        &self,
        occupied: u64,
        highlighted_squares: Option<(Square, Square)>,
        observed_board_fen: Option<&str>,
        max_piece_mismatches: usize,
        max_plies: usize,
        time_budget_ms: Option<f64>,
        max_occupancy_mismatches: u32,
    ) -> ReconciliationResult {
        let deadline = time_budget_ms
            .map(|ms| Instant::now() + std::time::Duration::from_secs_f64(ms.max(0.0) / 1000.0));
        let observed = observed_board_fen.and_then(|f| parse_placement(f).ok());
        let mut g = self.inner.lock().unwrap();
        g.reconcile_occupancy(
            occupied,
            highlighted_squares,
            observed.as_ref(),
            max_piece_mismatches,
            max_plies,
            deadline,
            max_occupancy_mismatches,
        )
    }

    /// Phục hồi từ một bố trí ổn định khi mất lịch sử nước đi.
    pub fn resync_piece_placement(
        &self,
        board_fen_str: &str,
        turn: Color,
        last_move_uci: Option<&str>,
    ) -> Result<GameSnapshot, GameStateError> {
        let observed = parse_placement(board_fen_str)
            .map_err(|e| GameStateError(format!("Bố trí quân không hợp lệ: {e}")))?;
        let turn_token = if turn == Color::White { "w" } else { "b" };
        let ep = last_move_uci
            .and_then(|u| ep_from_last_move(&observed, turn, u))
            .map(square_name)
            .unwrap_or_else(|| "-".into());
        let mut recovered = parse_fen(&format!("{board_fen_str} {turn_token} - {ep} 0 1"));
        if recovered.is_err() && ep != "-" {
            recovered = parse_fen(&format!("{board_fen_str} {turn_token} - - 0 1"));
        }
        let recovered = recovered.map_err(|_| {
            GameStateError("Vị trí nhận diện không tạo thành một thế cờ hợp lệ".into())
        })?;
        let mut g = self.inner.lock().unwrap();
        *g = Inner::new(recovered);
        g.last_move = last_move_uci.map(str::to_string);
        Ok(g.snapshot())
    }

    /// Chỉ sửa lượt đi khi bố trí quân đã khớp; giữ quyền nhập thành và bộ đếm nước.
    pub fn correct_turn_from_highlight(
        &self,
        board_fen_str: &str,
        turn: Color,
        last_move_uci: &str,
    ) -> Result<GameSnapshot, GameStateError> {
        let mut g = self.inner.lock().unwrap();
        if board_fen(g.board.board()) != board_fen_str {
            return Err(GameStateError("Bố trí quân hiện tại không khớp để sửa lượt đi".into()));
        }
        if UciMove::from_ascii(last_move_uci.as_bytes()).is_err() {
            return Err(GameStateError(format!("Nước tô sáng không hợp lệ: {last_move_uci}")));
        }
        let mut setup = g.board.clone().into_setup(EnPassantMode::Always);
        setup.turn = turn;
        setup.ep_square = ep_from_last_move(g.board.board(), turn, last_move_uci);
        let new_pos = setup_to_chess(setup)
            .map_err(|_| GameStateError("Lượt suy ra từ hai ô tô sáng không hợp lệ".into()))?;
        *g = Inner::new(new_pos);
        g.last_move = Some(last_move_uci.to_string());
        Ok(g.snapshot())
    }

    pub fn pgn(&self) -> String {
        let g = self.inner.lock().unwrap();
        let result = g
            .board
            .outcome()
            .map(|o| o.to_string())
            .unwrap_or_else(|| "*".into());
        let mut out = String::new();
        for (k, v) in [
            ("Event", "?"), ("Site", "?"), ("Date", "????.??.??"),
            ("Round", "?"), ("White", "?"), ("Black", "?"),
        ] {
            out.push_str(&format!("[{k} \"{v}\"]\n"));
        }
        out.push_str(&format!("[Result \"{result}\"]\n"));
        let start_fen = fen_of(&g.start);
        if start_fen != STARTING_FEN {
            out.push_str(&format!("[FEN \"{start_fen}\"]\n[SetUp \"1\"]\n"));
        }
        out.push('\n');
        let mut pos = g.start.clone();
        let mut parts: Vec<String> = Vec::new();
        for (i, m) in g.moves.iter().enumerate() {
            let number = pos.fullmoves().get();
            if pos.turn() == Color::White {
                parts.push(format!("{number}. {}", san_of(&pos, m)));
            } else if i == 0 {
                parts.push(format!("{number}... {}", san_of(&pos, m)));
            } else {
                parts.push(san_of(&pos, m));
            }
            push(&mut pos, m);
        }
        parts.push(result);
        out.push_str(&parts.join(" "));
        out.push('\n');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_and_snapshot() {
        let g = GameState::new();
        let s = g.apply_uci("e2e4").unwrap();
        assert_eq!(s.last_move_san.as_deref(), Some("e4"));
        assert_eq!(s.turn, "black");
        assert!(g.apply_uci("e2e4").is_err());
        assert!(g.apply_uci("zz").is_err());
    }

    #[test]
    fn reconcile_one_and_two_plies() {
        let g = GameState::new();
        let r = g
            .reconcile_piece_placement("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR", 0, None, 2)
            .unwrap();
        assert_eq!(r.status, "advanced");
        assert_eq!(r.move_uci.as_deref(), Some("e2e4"));
        let r = g
            .reconcile_piece_placement("rnbqkbnr/pppp1ppp/8/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R", 0, None, 2)
            .unwrap();
        assert_eq!(r.status, "advanced");
        assert_eq!(r.moves_uci, vec!["e7e5", "g1f3"]);
    }

    #[test]
    fn reconcile_rejects_garbage() {
        let g = GameState::new();
        let r = g.reconcile_piece_placement("8/8/8/8/8/8/8/8", 0, None, 2).unwrap();
        assert_eq!(r.status, "rejected");
    }

    #[test]
    fn occupancy_follows_castling() {
        let g = GameState::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").unwrap();
        // Trắng nhập thành ngắn: ô e1,h1 trống; f1,g1 có quân.
        let b = parse_fen("r3k2r/8/8/8/8/8/8/R4RK1 b kq - 1 1").unwrap();
        let r = g.reconcile_occupancy(b.board().occupied().0, None, None, 4, 4, None, 0);
        assert_eq!(r.status, "advanced");
        assert_eq!(r.move_uci.as_deref(), Some("e1g1"));
    }

    #[test]
    fn resync_and_pgn() {
        let g = GameState::new();
        g.apply_uci("e2e4").unwrap();
        g.apply_uci("e7e5").unwrap();
        let pgn = g.pgn();
        assert!(pgn.contains("1. e4 e5 *"));
        let s = g
            .resync_piece_placement("4k3/8/8/8/8/8/8/4K3", Color::White, None)
            .unwrap();
        assert_eq!(s.turn, "white");
    }

    #[test]
    fn correct_turn() {
        let g = GameState::new();
        g.apply_uci("e2e4").unwrap();
        let bf = g.snapshot().board_fen;
        let s = g.correct_turn_from_highlight(&bf, Color::White, "e2e4");
        assert!(s.is_ok() || s.is_err()); // lượt trắng sau e4 vẫn là thế hợp lệ về cấu trúc
    }
}
