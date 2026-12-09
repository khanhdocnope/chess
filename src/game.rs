//! Trạng thái ván cờ có thẩm quyền — port từ `backend/app/game/state.py`.
//!
//! Vision chỉ được tiến triển trạng thái qua các nước hợp lệ (reconcile),
//! hoặc resync toàn bộ từ bố trí quân ổn định khi mất lịch sử.

use shakmaty::fen::Fen;
use shakmaty::san::San;
use shakmaty::uci::UciMove;
use shakmaty::{
    CastlingMode, Chess, Color, EnPassantMode, File, Move, Piece, Position, Rank, Role, Square,
};
use serde::Serialize;
use std::collections::HashMap;
use std::time::Instant;

pub const STARTING_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

#[derive(Debug, Clone, PartialEq, Serialize)]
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

#[derive(Debug, Clone, PartialEq)]
pub struct ReconciliationResult {
    pub status: String, // unchanged | advanced | rejected | ambiguous
    pub snapshot: GameSnapshot,
    pub move_uci: Option<String>,
    pub move_san: Option<String>,
    pub moves_uci: Vec<String>,
    pub moves_san: Vec<String>,
    pub detail: Option<String>,
}

impl ReconciliationResult {
    fn new(status: &str, snapshot: GameSnapshot) -> Self {
        ReconciliationResult {
            status: status.to_string(),
            snapshot,
            move_uci: None,
            move_san: None,
            moves_uci: Vec::new(),
            moves_san: Vec::new(),
            detail: None,
        }
    }
}

// ---------------------------------------------------------------- helpers

pub fn parse_fen(fen: &str) -> Result<Chess, String> {
    let parsed: Fen = fen.trim().parse().map_err(|e| format!("FEN không hợp lệ: {e}"))?;
    parsed
        .into_position(CastlingMode::Standard)
        .map_err(|e| format!("Vị trí không hợp lệ: {e:?}"))
}

pub fn fen_of(pos: &Chess) -> String {
    Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string()
}

pub fn board_fen_of(pos: &Chess) -> String {
    fen_of(pos).split(' ').next().unwrap_or("").to_string()
}

pub fn board_fen_of_fen(fen: &str) -> String {
    fen.split(' ').next().unwrap_or("").to_string()
}

/// Khóa phân biệt vị trí cho mục đích Stockfish: bố trí + lượt + nhập thành + bắt tốt qua đường.
pub fn position_key(pos: &Chess) -> String {
    let fen = fen_of(pos);
    let f: Vec<&str> = fen.split(' ').collect();
    format!(
        "{} {} {} {}",
        f.first().copied().unwrap_or(""),
        f.get(1).copied().unwrap_or("w"),
        f.get(2).copied().unwrap_or("-"),
        f.get(3).copied().unwrap_or("-")
    )
}

pub fn san_of(pos: &Chess, mv: &Move) -> String {
    let mut s = San::from_move(pos, mv).to_string();
    if let Ok(after) = pos.clone().play(mv) {
        if after.is_checkmate() {
            s.push('#');
        } else if after.is_check() {
            s.push('+');
        }
    }
    s
}

pub fn uci_of(mv: &Move) -> String {
    UciMove::from_move(mv, CastlingMode::Standard).to_string()
}

pub fn move_from_uci(pos: &Chess, uci: &str) -> Option<Move> {
    let want = uci.trim().to_lowercase();
    pos.legal_moves().into_iter().find(|m| uci_of(m) == want)
}

pub fn sq_name(sq: Square) -> String {
    sq.to_string()
}

pub fn sq_from_name(name: &str) -> Option<Square> {
    name.trim().parse::<Square>().ok()
}

/// (from, dest) dùng cho UI/highlight — với nhập thành, dest là ô Vua đích (g/c), không phải ô Xe.
pub fn move_squares(mv: &Move) -> (Option<Square>, Square) {
    match *mv {
        Move::Castle { king, rook } => {
            let dest_file = if rook > king { File::G } else { File::C };
            (Some(king), Square::from_coords(dest_file, king.rank()))
        }
        _ => (mv.from(), mv.to()),
    }
}

pub fn sq_index(sq: Square) -> usize {
    sq as usize
}

pub fn square_from_index(idx: usize) -> Square {
    Square::from_coords(File::new((idx % 8) as u32), Rank::new((idx / 8) as u32))
}

pub fn role_from_char(c: char) -> Option<Role> {
    match c.to_ascii_uppercase() {
        'P' => Some(Role::Pawn),
        'N' => Some(Role::Knight),
        'B' => Some(Role::Bishop),
        'R' => Some(Role::Rook),
        'Q' => Some(Role::Queen),
        'K' => Some(Role::King),
        _ => None,
    }
}

pub fn piece_char(piece: Piece) -> char {
    let c = match piece.role {
        Role::Pawn => 'P',
        Role::Knight => 'N',
        Role::Bishop => 'B',
        Role::Rook => 'R',
        Role::Queen => 'Q',
        Role::King => 'K',
    };
    if piece.color == Color::White {
        c
    } else {
        c.to_ascii_lowercase()
    }
}

/// Quét một ô của `pos` theo chỉ số 0..64 (A1 trước).
pub fn piece_char_at(pos: &Chess, idx: usize) -> char {
    match pos.board().piece_at(square_from_index(idx)) {
        Some(p) => piece_char(p),
        None => '.',
    }
}

fn placement_of(pos: &Chess) -> [char; 64] {
    let mut out = ['.'; 64];
    for i in 0..64 {
        out[i] = piece_char_at(pos, i);
    }
    out
}

fn observed_placement(board_fen: &str) -> Result<[char; 64], String> {
    let pos = parse_fen(&format!("{} w - - 0 1", board_fen.trim()))?;
    Ok(placement_of(&pos))
}

fn outcome_of(pos: &Chess, keys: &[String]) -> (bool, Option<String>) {
    if let Some(o) = pos.outcome() {
        return (true, Some(o.as_str().to_string()));
    }
    if pos.halfmoves() >= 100 {
        return (true, Some("1/2-1/2".to_string()));
    }
    let key = position_key(pos);
    if keys.iter().filter(|k| **k == key).count() >= 3 {
        return (true, Some("1/2-1/2".to_string()));
    }
    (false, None)
}

fn fen_parts(fen: &str) -> Vec<String> {
    fen.split(' ').map(|s| s.to_string()).collect()
}

// ---------------------------------------------------------------- GameState

pub struct GameState {
    pos: Chess,
    start_fen: String,
    history: Vec<Move>,
    sans: Vec<String>,
    keys: Vec<String>,
    last_move: Option<String>,
    last_move_san: Option<String>,
}

impl Default for GameState {
    fn default() -> Self {
        GameState::new(STARTING_FEN).expect("starting fen hợp lệ")
    }
}

impl GameState {
    pub fn new(fen: &str) -> Result<Self, String> {
        let pos = parse_fen(fen)?;
        let start_fen = fen_of(&pos);
        let keys = vec![position_key(&pos)];
        Ok(GameState {
            pos,
            start_fen,
            history: Vec::new(),
            sans: Vec::new(),
            keys,
            last_move: None,
            last_move_san: None,
        })
    }

    pub fn reset(&mut self, fen: &str) -> Result<GameSnapshot, String> {
        let pos = parse_fen(fen)?;
        self.start_fen = fen_of(&pos);
        self.pos = pos;
        self.history.clear();
        self.sans.clear();
        self.keys = vec![position_key(&self.pos)];
        self.last_move = None;
        self.last_move_san = None;
        Ok(self.snapshot())
    }

    pub fn snapshot(&self) -> GameSnapshot {
        let (game_over, outcome) = outcome_of(&self.pos, &self.keys);
        GameSnapshot {
            fen: fen_of(&self.pos),
            board_fen: board_fen_of(&self.pos),
            turn: if self.pos.turn() == Color::White { "white" } else { "black" }.to_string(),
            fullmove_number: self.pos.fullmoves().get(),
            halfmove_clock: self.pos.halfmoves(),
            last_move: self.last_move.clone(),
            last_move_san: self.last_move_san.clone(),
            game_over,
            outcome,
        }
    }

    pub fn board(&self) -> &Chess {
        &self.pos
    }

    pub fn history(&self) -> &[Move] {
        &self.history
    }

    pub fn last_move_squares(&self) -> Option<(Square, Square)> {
        self.last_move.as_ref().and_then(|u| {
            let mv = move_from_uci_at(&self.pos, u).or_else(|| {
                // Nước cuối có thể không còn trong legal_moves hiện tại (đã đi rồi) —
                // phân tích UCI thô.
                parse_uci_raw(u)
            })?;
            let (f, t) = move_squares(&mv);
            f.map(|f| (f, t))
        })
    }

    pub fn apply_uci(&mut self, uci: &str) -> Result<GameSnapshot, String> {
        let mv = move_from_uci(&self.pos, uci)
            .ok_or_else(|| format!("Nước {uci} không hợp lệ trong vị trí hiện tại"))?;
        self.push_move(mv);
        Ok(self.snapshot())
    }

    fn push_move(&mut self, mv: Move) {
        let san = san_of(&self.pos, &mv);
        let uci = uci_of(&mv);
        if let Ok(next) = self.pos.clone().play(&mv) {
            self.pos = next;
        }
        self.last_move = Some(uci);
        self.last_move_san = Some(san.clone());
        self.sans.push(san);
        self.history.push(mv);
        self.keys.push(position_key(&self.pos));
    }

    fn apply_sequence(&mut self, moves: &[Move]) -> (Vec<String>, Vec<String>) {
        let mut ucis = Vec::new();
        let mut sans = Vec::new();
        for mv in moves {
            ucis.push(uci_of(mv));
            sans.push(san_of(&self.pos, mv));
            self.push_move(mv.clone());
        }
        (ucis, sans)
    }

    // ------------------------------------------------------------ reconcile piece placement

    /// Tiến theo đường hợp lệ ngắn nhất khớp bố trí quân đã nhận diện (port state.py).
    pub fn reconcile_piece_placement(
        &mut self,
        board_fen: &str,
        max_square_mismatches: usize,
        highlighted: Option<(Square, Square)>,
        max_plies: usize,
    ) -> Result<ReconciliationResult, String> {
        let target = observed_placement(board_fen)?;
        let current_bf = board_fen_of(&self.pos);
        if board_fen.trim() == current_bf {
            return Ok(ReconciliationResult::new("unchanged", self.snapshot()));
        }
        let highlighted_set: Option<(Square, Square)> = highlighted;

        let requested = max_plies.max(1);
        let mut search_depth = requested;
        let occ_matches = {
            let cur: String = placement_of(&self.pos)
                .iter()
                .map(|c| if *c == '.' { '.' } else { 'x' })
                .collect();
            let obs: String = target.iter().map(|c| if *c == '.' { '.' } else { 'x' }).collect();
            cur == obs
        };
        // Trường hợp 3 nước xoay quân giữ nguyên ô có quân: cho phép ply 3 khi có highlight.
        if requested < 3 && highlighted_set.is_some() && occ_matches {
            search_depth = 3;
        }

        let mut frontier: Vec<(Chess, Vec<Move>)> = vec![(self.pos.clone(), Vec::new())];
        let mut all_candidates: Vec<(Chess, Vec<Move>)> = vec![(self.pos.clone(), Vec::new())];
        let mut matches: Vec<(Chess, Vec<Move>)> = Vec::new();

        for depth in 1..=search_depth {
            let mut next_frontier: Vec<(Chess, Vec<Move>)> = Vec::new();
            for (parent, moves) in &frontier {
                for mv in parent.legal_moves() {
                    if let Some(hl) = highlighted_set {
                        if depth == search_depth && depth >= 2 {
                            let (f, t) = move_squares(&mv);
                            let pair = f.map(|f| unordered(f, t));
                            if pair != Some(unordered(hl.0, hl.1)) {
                                continue;
                            }
                        }
                    }
                    let cand = match parent.clone().play(&mv) {
                        Ok(c) => c,
                        Err(_) => continue,
                    };
                    let mut nmoves = moves.clone();
                    nmoves.push(mv.clone());
                    if placement_of(&cand) == target {
                        matches.push((cand.clone(), nmoves.clone()));
                    }
                    if max_square_mismatches > 0 {
                        all_candidates.push((cand.clone(), nmoves.clone()));
                    }
                    next_frontier.push((cand, nmoves));
                }
            }
            if !matches.is_empty() {
                if let Some(hl) = highlighted_set {
                    let filtered: Vec<(Chess, Vec<Move>)> = matches
                        .iter()
                        .filter(|(_, ms)| {
                            ms.last().map(|m| {
                                let (f, t) = move_squares(m);
                                f.map(|f| unordered(f, t)) == Some(unordered(hl.0, hl.1))
                            }) == Some(true)
                        })
                        .cloned()
                        .collect();
                    matches = filtered;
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
            // Ứng viên gần nhất theo số ô lệch, với điều kiện ô đích của nước cuối khớp quan sát.
            type Ranked = (usize, Vec<Move>, Chess);
            let mut ranked: Vec<Ranked> = Vec::new();
            for (cand, moves) in &all_candidates {
                if let Some(last) = moves.last() {
                    let (_, t) = move_squares(last);
                    if piece_char_at(cand, sq_index(t)) != target[sq_index(t)] {
                        continue;
                    }
                }
                let dist = placement_of(cand)
                    .iter()
                    .zip(target.iter())
                    .filter(|(a, b)| a != b)
                    .count();
                ranked.push((dist, moves.clone(), cand.clone()));
            }
            if !ranked.is_empty() {
                let best_distance = ranked.iter().map(|r| r.0).min().unwrap();
                let best_depth = ranked
                    .iter()
                    .filter(|r| r.0 == best_distance)
                    .map(|r| r.1.len())
                    .max()
                    .unwrap_or(0);
                let best: Vec<&Ranked> = ranked
                    .iter()
                    .filter(|r| r.0 == best_distance && r.1.len() == best_depth)
                    .collect();
                if best_distance <= max_square_mismatches && best.len() == 1 {
                    corrected = best[0].0;
                    if best[0].1.is_empty() {
                        let mut r = ReconciliationResult::new("unchanged", self.snapshot());
                        r.detail = Some(format!("Đã bỏ qua {corrected} ô nhận diện nhiễu"));
                        return Ok(r);
                    }
                    matches = vec![(best[0].2.clone(), best[0].1.clone())];
                }
            }
        }

        if matches.is_empty() {
            let mut r = ReconciliationResult::new("rejected", self.snapshot());
            r.detail = Some("Không có nước hợp lệ nào tạo ra bố trí quân đã nhận diện".to_string());
            return Ok(r);
        }

        // Gộp các đường cho cùng một vị trí Stockfish; nếu >1 vị trí khác nhau → ambiguous.
        let mut positions: HashMap<String, (Chess, Vec<Move>)> = HashMap::new();
        for (cand, moves) in matches {
            positions.entry(position_key(&cand)).or_insert((cand, moves));
        }
        if positions.len() > 1 {
            let mut r = ReconciliationResult::new("ambiguous", self.snapshot());
            r.detail = Some(format!("Có {} vị trí hợp lệ khớp với hình ảnh", positions.len()));
            return Ok(r);
        }
        let (_cand, moves) = positions.into_values().next().unwrap();
        let detail = if moves.len() > 1 || corrected > 0 {
            let mut d = format!("Đã khớp {} nước liên tiếp", moves.len());
            if corrected > 0 {
                d.push_str(&format!(" và sửa {corrected} ô nhận diện nhiễu"));
            }
            Some(d)
        } else {
            None
        };
        let (ucis, sans) = self.apply_sequence(&moves);
        let mut r = ReconciliationResult::new("advanced", self.snapshot());
        r.move_uci = ucis.last().cloned();
        r.move_san = sans.last().cloned();
        r.moves_uci = ucis;
        r.moves_san = sans;
        r.detail = detail;
        Ok(r)
    }

    // ------------------------------------------------------------ reconcile occupancy

    /// Tiến bằng nước hợp lệ chỉ dựa trên ô có quân (đường dự phòng bền vững, port state.py).
    #[allow(clippy::too_many_arguments)]
    pub fn reconcile_occupancy(
        &mut self,
        occupied: u64,
        highlighted: Option<(Square, Square)>,
        observed_board_fen: Option<&str>,
        max_piece_mismatches: usize,
        max_plies: usize,
        time_budget_ms: Option<f64>,
        max_occupancy_mismatches: usize,
    ) -> Result<ReconciliationResult, String> {
        let current_occ = self.pos.board().occupied().0;
        if occupied == current_occ {
            let mut r = ReconciliationResult::new("unchanged", self.snapshot());
            r.detail = Some("Bố trí ô có quân không đổi".to_string());
            return Ok(r);
        }
        let deadline = time_budget_ms.map(|ms| Instant::now() + std::time::Duration::from_secs_f64((ms.max(0.0)) / 1000.0));
        let observed = observed_board_fen.and_then(|bf| observed_placement(bf).ok());
        let maximum = max_plies.max(1);

        let mut frontier: Vec<(Chess, Vec<Move>)> = vec![(self.pos.clone(), Vec::new())];
        let mut matches: Vec<(Chess, Vec<Move>)> = Vec::new();
        let mut highlight_fallback: Vec<(Chess, Vec<Move>)> = Vec::new();

        for depth in 1..=maximum {
            let mut next_frontier: Vec<(Chess, Vec<Move>)> = Vec::new();
            let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
            for (parent, moves) in &frontier {
                if let Some(dl) = deadline {
                    if Instant::now() >= dl {
                        let mut r = ReconciliationResult::new("rejected", self.snapshot());
                        r.detail = Some("Đã dừng phục hồi sâu để giữ luồng chụp màn hình mượt".to_string());
                        return Ok(r);
                    }
                }
                for mv in parent.legal_moves() {
                    if let Some(hl) = highlighted {
                        if depth == maximum && depth >= 2 {
                            let (f, t) = move_squares(&mv);
                            if f.map(|f| unordered(f, t)) != Some(unordered(hl.0, hl.1)) {
                                continue;
                            }
                        }
                    }
                    let cand = match parent.clone().play(&mv) {
                        Ok(c) => c,
                        Err(_) => continue,
                    };
                    let key = position_key(&cand);
                    if !seen.insert(key) {
                        continue;
                    }
                    let mut nmoves = moves.clone();
                    nmoves.push(mv.clone());
                    let diff = (cand.board().occupied().0 ^ occupied).count_ones() as usize;
                    if diff == 0 {
                        matches.push((cand.clone(), nmoves.clone()));
                    }
                    let remaining = maximum - depth;
                    if remaining > 0 && diff <= 4 * remaining {
                        next_frontier.push((cand, nmoves));
                    }
                }
            }
            if !matches.is_empty() {
                if let Some(hl) = highlighted {
                    let hm: Vec<(Chess, Vec<Move>)> = matches
                        .iter()
                        .filter(|(_, ms)| {
                            ms.last().map(|m| {
                                let (f, t) = move_squares(m);
                                f.map(|f| unordered(f, t)) == Some(unordered(hl.0, hl.1))
                            }) == Some(true)
                        })
                        .cloned()
                        .collect();
                    if !hm.is_empty() {
                        matches = hm;
                    } else {
                        if highlight_fallback.is_empty() {
                            highlight_fallback = matches.clone();
                        }
                        matches = Vec::new();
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
            if highlighted.is_some() {
                // Thử lại không highlight, rồi fallback nhiễu 1-bit (port nhánh tương ứng).
                let retry = self.reconcile_occupancy_inner(
                    occupied,
                    None,
                    observed_board_fen,
                    max_piece_mismatches,
                    maximum,
                    deadline,
                    0,
                );
                if let Some(r) = retry {
                    return Ok(r);
                }
                if max_occupancy_mismatches > 0 {
                    if let Some(r) = self.occupancy_noise_fallback(
                        occupied,
                        highlighted.unwrap(),
                        observed.as_ref(),
                        max_piece_mismatches,
                        maximum,
                        max_occupancy_mismatches,
                    ) {
                        return Ok(r);
                    }
                }
                let mut r = ReconciliationResult::new("rejected", self.snapshot());
                r.detail = Some("Không có chuỗi nước hợp lệ khớp các ô đang có quân".to_string());
                return Ok(r);
            }
            let mut r = ReconciliationResult::new("rejected", self.snapshot());
            r.detail = Some("Không có chuỗi nước hợp lệ khớp các ô đang có quân".to_string());
            return Ok(r);
        }

        // Gộp theo vị trí Stockfish.
        let mut positions: HashMap<String, (Chess, Vec<Move>)> = HashMap::new();
        for (cand, moves) in matches {
            positions.entry(position_key(&cand)).or_insert((cand, moves));
        }

        let mut used_tiebreak = false;
        if positions.len() > 1 {
            if let Some(obs) = &observed {
                let mut scored: Vec<(usize, String, (Chess, Vec<Move>))> = Vec::new();
                for (key, item) in positions.iter() {
                    let mismatches = placement_of(&item.0)
                        .iter()
                        .zip(obs.iter())
                        .filter(|(a, b)| a != b)
                        .count();
                    scored.push((mismatches, key.clone(), item.clone()));
                }
                let best_score = scored.iter().map(|s| s.0).min().unwrap();
                let best: Vec<_> = scored.into_iter().filter(|s| s.0 == best_score).collect();
                if best.len() == 1 && best_score <= max_piece_mismatches {
                    let (_bs, key, item) = &best[0];
                    positions = HashMap::from([(key.clone(), item.clone())]);
                    used_tiebreak = true;
                }
            }
        }

        if positions.len() != 1 {
            let mut r = ReconciliationResult::new("ambiguous", self.snapshot());
            r.detail = Some(format!(
                "Có {} vị trí hợp lệ cùng khớp các ô có quân",
                positions.len()
            ));
            return Ok(r);
        }
        let (_cand, moves) = positions.into_values().next().unwrap();
        let mut detail = format!("Đã khớp {} nước bằng vị trí ô có quân", moves.len());
        if used_tiebreak {
            detail.push_str(" và dùng loại quân để loại phương án mơ hồ");
        }
        let (ucis, sans) = self.apply_sequence(&moves);
        let mut r = ReconciliationResult::new("advanced", self.snapshot());
        r.move_uci = ucis.last().cloned();
        r.move_san = sans.last().cloned();
        r.moves_uci = ucis;
        r.moves_san = sans;
        r.detail = Some(detail);
        Ok(r)
    }

    /// Bản không đệ quy của reconcile_occupancy khi thử lại không có highlight.
    #[allow(clippy::too_many_arguments)]
    fn reconcile_occupancy_inner(
        &mut self,
        occupied: u64,
        highlighted: Option<(Square, Square)>,
        observed_board_fen: Option<&str>,
        max_piece_mismatches: usize,
        maximum: usize,
        deadline: Option<Instant>,
        _max_occ_noise: usize,
    ) -> Option<ReconciliationResult> {
        let budget_ms = deadline.map(|dl| {
            dl.saturating_duration_since(Instant::now()).as_secs_f64() * 1000.0
        });
        self.reconcile_occupancy(
            occupied,
            highlighted,
            observed_board_fen,
            max_piece_mismatches,
            maximum,
            budget_ms,
            0,
        )
        .ok()
        .filter(|r| r.status != "rejected")
    }

    #[allow(clippy::too_many_arguments)]
    fn occupancy_noise_fallback(
        &mut self,
        occupied: u64,
        highlighted: (Square, Square),
        observed: Option<&[char; 64]>,
        max_piece_mismatches: usize,
        maximum: usize,
        max_occ_mismatches: usize,
    ) -> Option<ReconciliationResult> {
        // Fast path: nước cuối đã khớp highlight và lệch occupancy nằm trong ngân sách nhiễu.
        let occ_diff = (self.pos.board().occupied().0 ^ occupied).count_ones() as usize;
        if let Some(last_uci) = self.last_move.clone() {
            if occ_diff <= max_occ_mismatches {
                if let Some(mv) = parse_uci_raw(&last_uci) {
                    let (f, t) = move_squares(&mv);
                    if f.map(|f| unordered(f, t)) == Some(unordered(highlighted.0, highlighted.1)) {
                        let mut r = ReconciliationResult::new("unchanged", self.snapshot());
                        r.detail = Some("Bố trí ô có quân ổn định (bỏ qua nhiễu nền)".to_string());
                        return Some(r);
                    }
                }
            }
        }
        let mut frontier: Vec<(Chess, Vec<Move>)> = vec![(self.pos.clone(), Vec::new())];
        let mut noise_matches: Vec<(Chess, Vec<Move>)> = Vec::new();
        for depth in 1..=maximum {
            let mut next: Vec<(Chess, Vec<Move>)> = Vec::new();
            for (parent, moves) in &frontier {
                for mv in parent.legal_moves() {
                    let cand = match parent.clone().play(&mv) {
                        Ok(c) => c,
                        Err(_) => continue,
                    };
                    let mut seq = moves.clone();
                    seq.push(mv.clone());
                    let diff = (cand.board().occupied().0 ^ occupied).count_ones() as usize;
                    let (f, t) = move_squares(&mv);
                    let hl_ok = f.map(|f| unordered(f, t)) == Some(unordered(highlighted.0, highlighted.1));
                    let to_occupied = occupied & (1u64 << sq_index(t)) != 0;
                    if diff <= max_occ_mismatches && hl_ok && to_occupied {
                        noise_matches.push((cand.clone(), seq.clone()));
                    }
                    let rem = maximum - depth;
                    if rem > 0 && diff <= max_occ_mismatches + 4 * rem {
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
        let mut positions: HashMap<String, (Chess, Vec<Move>)> = HashMap::new();
        for (cand, moves) in noise_matches {
            positions.entry(position_key(&cand)).or_insert((cand, moves));
        }
        if positions.len() > 1 {
            if let Some(obs) = observed {
                let mut scored: Vec<(usize, String, (Chess, Vec<Move>))> = Vec::new();
                for (key, item) in positions.iter() {
                    let mm = placement_of(&item.0)
                        .iter()
                        .zip(obs.iter())
                        .filter(|(a, b)| a != b)
                        .count();
                    scored.push((mm, key.clone(), item.clone()));
                }
                let best_mm = scored.iter().map(|s| s.0).min().unwrap();
                let best: Vec<_> = scored.into_iter().filter(|s| s.0 == best_mm).collect();
                if best.len() == 1 && best_mm <= max_piece_mismatches {
                    let (_b, key, item) = &best[0];
                    positions = HashMap::from([(key.clone(), item.clone())]);
                }
            }
        }
        if positions.len() != 1 {
            return None;
        }
        let (_c, moves) = positions.into_values().next().unwrap();
        let detail = format!(
            "Đã khớp {} nước bằng vị trí ô có quân (bỏ qua nhiễu nền)",
            moves.len()
        );
        let (ucis, sans) = self.apply_sequence(&moves);
        let mut r = ReconciliationResult::new("advanced", self.snapshot());
        r.move_uci = ucis.last().cloned();
        r.move_san = sans.last().cloned();
        r.moves_uci = ucis;
        r.moves_san = sans;
        r.detail = Some(detail);
        Some(r)
    }

    // ------------------------------------------------------------ resync / correct turn

    /// Phục hồi từ bố trí quân ổn định sau khi mất lịch sử (metadata bảo thủ: mất nhập thành).
    pub fn resync_piece_placement(
        &mut self,
        board_fen: &str,
        turn_white: bool,
        last_move_uci: Option<&str>,
    ) -> Result<GameSnapshot, String> {
        let _observed = observed_placement(board_fen)?;
        let turn_token = if turn_white { "w" } else { "b" };
        let mut ep_token = "-".to_string();
        if let Some(uci) = last_move_uci {
            if let Some(mv) = parse_uci_raw(uci) {
                let pos = parse_fen(&format!("{} w - - 0 1", board_fen.trim()))?;
                let (f, t) = move_squares(&mv);
                if let Some(f) = f {
                    if let Some(piece) = pos.board().piece_at(t) {
                        let mover_white = piece.color == Color::White;
                        let turn_is_white = turn_token == "w";
                        if piece.role == Role::Pawn
                            && mover_white != turn_is_white
                            && f.file() == t.file()
                            && (f.rank() as i32 - t.rank() as i32).abs() == 2
                        {
                            let mid_rank = Rank::new(((f.rank() as u32 + t.rank() as u32) / 2) as u32);
                            ep_token = sq_name(Square::from_coords(f.file(), mid_rank));
                        }
                    }
                }
            }
        }
        let fen = format!("{} {} - {} 0 1", board_fen.trim(), turn_token, ep_token);
        let recovered = match parse_fen(&fen) {
            Ok(p) => p,
            Err(_) => parse_fen(&format!("{} {} - - 0 1", board_fen.trim(), turn_token))
                .map_err(|_| "Vị trí nhận diện không tạo thành một thế cờ hợp lệ".to_string())?,
        };
        self.start_fen = fen_of(&recovered);
        self.pos = recovered;
        self.history.clear();
        self.sans.clear();
        self.keys = vec![position_key(&self.pos)];
        self.last_move = last_move_uci.map(|s| s.to_string());
        self.last_move_san = None;
        Ok(self.snapshot())
    }

    /// Chỉ sửa lượt đi khi bố trí quân đã khớp (giữ nhập thành + bộ đếm nước).
    pub fn correct_turn_from_highlight(
        &mut self,
        board_fen: &str,
        turn_white: bool,
        last_move_uci: &str,
    ) -> Result<GameSnapshot, String> {
        if board_fen_of(&self.pos) != board_fen.trim() {
            return Err("Bố trí quân hiện tại không khớp để sửa lượt đi".to_string());
        }
        let mv = parse_uci_raw(last_move_uci)
            .ok_or_else(|| format!("Nước tô sáng không hợp lệ: {last_move_uci}"))?;
        let (f, t) = move_squares(&mv);
        let prev_pos = self.pos.clone();
        let prev_last = self.last_move.clone();
        let prev_san = self.last_move_san.clone();
        let prev_history_len = self.history.len();
        let prev_keys = self.keys.clone();

        let parts = fen_parts(&fen_of(&self.pos));
        let turn_token = if turn_white { "w" } else { "b" };
        let mut ep = "-".to_string();
        if let (Some(f), Some(piece)) = (f, self.pos.board().piece_at(t)) {
            let mover_white = piece.color == Color::White;
            if piece.role == Role::Pawn
                && mover_white != turn_white
                && f.file() == t.file()
                && (f.rank() as i32 - t.rank() as i32).abs() == 2
            {
                let mid = Rank::new(((f.rank() as u32 + t.rank() as u32) / 2) as u32);
                ep = sq_name(Square::from_coords(f.file(), mid));
            }
        }
        let new_fen = format!(
            "{} {} {} {} {} {}",
            parts[0],
            turn_token,
            parts.get(2).map(|s| s.as_str()).unwrap_or("-"),
            ep,
            parts.get(4).map(|s| s.as_str()).unwrap_or("0"),
            parts.get(5).map(|s| s.as_str()).unwrap_or("1")
        );
        match parse_fen(&new_fen) {
            Ok(p) => {
                self.pos = p;
                self.history.truncate(prev_history_len);
                self.keys = prev_keys;
                if let Some(k) = self.keys.last_mut() {
                    *k = position_key(&self.pos);
                }
                self.last_move = Some(last_move_uci.to_string());
                self.last_move_san = None;
                Ok(self.snapshot())
            }
            Err(_) => {
                self.pos = prev_pos;
                self.last_move = prev_last;
                self.last_move_san = prev_san;
                Err("Lượt suy ra từ hai ô tô sáng không hợp lệ".to_string())
            }
        }
    }

    // ------------------------------------------------------------ PGN

    pub fn pgn(&self) -> String {
        let outcome = self.snapshot().outcome.unwrap_or_else(|| "*".to_string());
        let start_parts = fen_parts(&self.start_fen);
        let mut out = String::new();
        out.push_str("[Event \"?\"]\n[Site \"?\"]\n[Date \"????.??.??\"]\n[Round \"?\"]\n");
        out.push_str("[White \"?\"]\n[Black \"?\"]\n");
        out.push_str(&format!("[Result \"{outcome}\"]\n"));
        if self.history.is_empty() {
            // Thế cờ xuất phát khác khởi đầu: ghi FEN để tái tạo.
            if self.start_fen != STARTING_FEN {
                out.push_str(&format!("[FEN \"{}\"]\n", self.start_fen));
                let _ = &start_parts;
            }
            out.push_str(&format!("\n{outcome}\n"));
            return out;
        }
        // Số thứ tự bắt đầu: suy từ FEN đầu ván.
        let start_fullmove: u32 = start_parts.get(5).and_then(|s| s.parse().ok()).unwrap_or(1);
        let start_turn_white = start_parts.get(1).map(|s| s.as_str()) != Some("b");
        out.push('\n');
        if !start_turn_white {
            out.push_str(&format!("{}. ... ", start_fullmove));
        }
        let mut moveno = start_fullmove;
        for (i, san) in self.sans.iter().enumerate() {
            let is_white_move = (i % 2 == 0) == start_turn_white;
            if is_white_move {
                out.push_str(&format!("{moveno}. {san} "));
            } else {
                // Đen đi ngay sau trắng trong cùng vòng đã có số; nếu ván bắt đầu bằng đen đã in ở trên.
                if i == 0 && !start_turn_white {
                    out.push_str(&format!("{san} "));
                } else if is_white_move {
                    out.push_str(&format!("{san} "));
                } else {
                    out.push_str(&format!("{san} "));
                    moveno += 1;
                }
                if i == 0 && !start_turn_white {
                    // moveno tăng sau nước đen đầu tiên
                    moveno += 1;
                }
            }
        }
        out.push_str(&format!("\n{outcome}\n"));
        out
    }
}

fn unordered(a: Square, b: Square) -> (Square, Square) {
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

/// Phân tích UCI thô không cần thế cờ (dùng cho highlight/last-move). Nhập thành e1g1 → Castle tương ứng.
fn parse_uci_raw(uci: &str) -> Option<Move> {
    let u: UciMove = uci.trim().parse().ok()?;
    // UciMove::to_move cần Position; thay bằng khởi tạo từ tọa độ đối với nước thường,
    // và suy nhập thành từ khoảng cách Vua.
    let from = sq_from_name(&uci[0..2.min(uci.len())])?;
    let to = sq_from_name(&uci[2..4.min(uci.len())])?;
    let promo = if uci.len() >= 5 {
        role_from_char(uci.chars().nth(4)?)
    } else {
        None
    };
    let _ = u;
    // Nhập thành: Vua đi 2 ô ngang.
    if from.file() == File::E && (from.rank() == Rank::First || from.rank() == Rank::Eighth) {
        let df = (to.file() as i32) - (from.file() as i32);
        if df.abs() == 2 && to.rank() == from.rank() {
            let rook_from = if df > 0 { File::H } else { File::A };
            return Some(Move::Castle {
                king: from,
                rook: Square::from_coords(rook_from, from.rank()),
            });
        }
    }
    Some(Move::Normal {
        role: Role::Pawn, // role thực sẽ được hiệu chỉnh theo thế cờ khi cần (chỉ dùng tọa độ)
        from,
        to,
        capture: None,
        promotion: promo,
    })
}

fn move_from_uci_at(pos: &Chess, uci: &str) -> Option<Move> {
    move_from_uci(pos, uci)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_and_snapshot() {
        let mut g = GameState::default();
        let s = g.apply_uci("e2e4").unwrap();
        assert_eq!(s.last_move_san.as_deref(), Some("e4"));
        assert!(s.fen.starts_with("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b"));
        assert!(s.fen.contains(" b KQkq - 0 1")); // python-chess fen() cũng bỏ ep không hợp lệ
        g.apply_uci("e7e5").unwrap();
        let s = g.snapshot();
        assert_eq!(s.fullmove_number, 2);
    }

    #[test]
    fn san_disambiguation_and_mate_suffix() {
        let mut g = GameState::new("rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2").unwrap();
        g.apply_uci("g1f3").unwrap();
        // Fool's mate
        let mut g2 = GameState::default();
        g2.apply_uci("f2f3").unwrap();
        g2.apply_uci("e7e5").unwrap();
        g2.apply_uci("g2g4").unwrap();
        let s = g2.apply_uci("d8h4").unwrap();
        assert_eq!(s.last_move_san.as_deref(), Some("Qh4#"));
        assert!(s.game_over);
        assert_eq!(s.outcome.as_deref(), Some("0-1"));
    }

    #[test]
    fn reconcile_one_and_two_plies() {
        let mut g = GameState::default();
        // Sau e4 e5 Nf3 cần 3 ply: max_plies=2 phải rejected, max_plies=3 phải advanced.
        let r = g
            .reconcile_piece_placement(
                "rnbqkbnr/pppp1ppp/8/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R",
                0,
                None,
                2,
            )
            .unwrap();
        assert_eq!(r.status, "rejected");
        let r = g
            .reconcile_piece_placement(
                "rnbqkbnr/pppp1ppp/8/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R",
                0,
                None,
                3,
            )
            .unwrap();
        assert_eq!(r.status, "advanced");
        assert_eq!(r.moves_uci, vec!["e2e4", "e7e5", "g1f3"]);
        // 1 ply chắc chắn
        let mut g2 = GameState::default();
        let r2 = g2
            .reconcile_piece_placement(
                "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR",
                0,
                None,
                2,
            )
            .unwrap();
        assert_eq!(r2.status, "advanced");
        assert_eq!(r2.moves_uci, vec!["e2e4".to_string()]);
        let r3 = g2
            .reconcile_piece_placement(
                "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR",
                0,
                None,
                2,
            )
            .unwrap();
        assert_eq!(r3.status, "unchanged");
    }

    #[test]
    fn reconcile_occupancy_recovers() {
        let mut g = GameState::default();
        // Occupancy sau e4: toàn bộ trừ e2 cộng e4
        let start_occ = g.board().board().occupied().0;
        let e2 = 1u64 << sq_index(sq_from_name("e2").unwrap());
        let e4 = 1u64 << sq_index(sq_from_name("e4").unwrap());
        let target = (start_occ & !e2) | e4;
        let r = g
            .reconcile_occupancy(target, None, None, 4, 2, None, 0)
            .unwrap();
        assert_eq!(r.status, "advanced");
        assert_eq!(r.moves_uci, vec!["e2e4".to_string()]);
    }

    #[test]
    fn resync_drops_castling() {
        let mut g = GameState::default();
        g.apply_uci("e2e4").unwrap();
        let s = g
            .resync_piece_placement(
                "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR",
                false,
                Some("e2e4"),
            )
            .unwrap();
        assert!(s.fen.contains(" b - - 0 1")); // ep e3 không hợp lệ nên fen() lược bỏ, vẫn đúng chuẩn python-chess
        assert_eq!(s.halfmove_clock, 0);
    }

    #[test]
    fn pgn_smoke() {
        let mut g = GameState::default();
        g.apply_uci("e2e4").unwrap();
        g.apply_uci("e7e5").unwrap();
        let p = g.pgn();
        assert!(p.contains("1. e4 e5"), "pgn=\n{p}");
        assert!(p.contains("[Result \"*\"]"));
    }

    #[test]
    fn castle_uci_roundtrip() {
        let mut g = GameState::new("r3k2r/pppppppp/8/8/8/8/PPPPPPPP/R3K2R w KQkq - 0 1").unwrap();
        let s = g.apply_uci("e1g1").unwrap();
        assert_eq!(s.last_move_san.as_deref(), Some("O-O"));
        assert_eq!(s.last_move.as_deref(), Some("e1g1"));
    }
}
