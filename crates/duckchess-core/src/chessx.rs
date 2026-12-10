//! Tiện ích luật cờ bọc quanh `shakmaty`, mô phỏng các thao tác `python-chess` mà dự án gốc dùng.

use shakmaty::attacks;
use shakmaty::fen::Fen;
use shakmaty::uci::UciMove;
use shakmaty::{FromSetup,
    Bitboard, Board, CastlingMode, Chess, Color, EnPassantMode, Move, Piece, Position, Role,
    Setup, Square,
};

pub const STARTING_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

/// FEN hợp lệ → thế cờ `Chess` (nghiêm ngặt, giống `chess.Board(fen)` + `is_valid`).
pub fn parse_fen(fen: &str) -> Result<Chess, String> {
    let setup = Fen::from_ascii(fen.trim().as_bytes())
        .map_err(|e| e.to_string())?
        .0;
    setup_to_chess(setup)
}

pub fn setup_to_chess(setup: Setup) -> Result<Chess, String> {
    Chess::from_setup(setup, CastlingMode::Standard)
        .or_else(|e| e.ignore_invalid_castling_rights())
        .or_else(|e| e.ignore_invalid_ep_square())
        .or_else(|e| e.ignore_too_much_material())
        .map_err(|e| e.to_string())
}

/// Chỉ phần bố trí quân (tương đương `chess.Board(f"{board_fen} w - - 0 1")`), có thể không hợp lệ.
pub fn parse_placement(board_fen: &str) -> Result<Board, String> {
    Fen::from_ascii(format!("{board_fen} w - - 0 1").as_bytes())
        .map(|f| f.0.board)
        .map_err(|e| e.to_string())
}

pub fn board_fen(board: &Board) -> String {
    board.board_fen(Bitboard::EMPTY).to_string()
}

pub fn fen_of(pos: &Chess) -> String {
    Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string()
}

pub fn uci_of(m: &Move) -> String {
    UciMove::from_move(m, CastlingMode::Standard).to_string()
}

pub fn parse_uci(pos: &Chess, uci: &str) -> Option<Move> {
    let u = UciMove::from_ascii(uci.as_bytes()).ok()?;
    u.to_move(pos).ok()
}

pub fn san_of(pos: &Chess, m: &Move) -> String {
    shakmaty::san::SanPlus::from_move(pos.clone(), m).to_string()
}

pub fn push(pos: &mut Chess, m: &Move) {
    pos.play_unchecked(m);
}

pub fn after(pos: &Chess, m: &Move) -> Chess {
    let mut p = pos.clone();
    p.play_unchecked(m);
    p
}

pub fn square_name(sq: Square) -> String {
    sq.to_string()
}

pub fn color_name(c: Color) -> &'static str {
    if c == Color::White { "white" } else { "black" }
}

pub fn piece_symbol(p: Piece) -> char {
    p.char()
}

pub fn piece_value(role: Role) -> i32 {
    match role {
        Role::Pawn => 1,
        Role::Knight | Role::Bishop => 3,
        Role::Rook => 5,
        Role::Queen => 9,
        Role::King => 20,
    }
}

/// Khóa so sánh vị trí giống `(board_fen, turn, castling_rights, ep_square)` của bản Python.
pub fn position_key(pos: &Chess) -> (String, bool, u64, Option<u32>) {
    (
        board_fen(pos.board()),
        pos.turn() == Color::White,
        pos.castles().castling_rights().0,
        pos.maybe_ep_square().map(|s| s as u32),
    )
}

/// Khóa bố trí quân thuần (8 bitboard).
pub fn placement_key(board: &Board) -> [u64; 8] {
    [
        board.pawns().0,
        board.knights().0,
        board.bishops().0,
        board.rooks().0,
        board.queens().0,
        board.kings().0,
        board.white().0,
        board.black().0,
    ]
}

/// Quân `sq` của bên `color` có đang bị ghim vào vua không.
pub fn is_pinned(pos: &Chess, color: Color, sq: Square) -> bool {
    let board = pos.board();
    let Some(king) = board.king_of(color) else { return false };
    if king == sq || board.color_at(sq) != Some(color) {
        return false;
    }
    let ray = attacks::ray(king, sq);
    if ray.is_empty() || !ray.contains(sq) {
        return false;
    }
    let occ = board.occupied();
    let without = occ.without(sq);
    let snipers = (attacks::rook_attacks(king, Bitboard::EMPTY) & board.rooks_and_queens()
        | attacks::bishop_attacks(king, Bitboard::EMPTY) & board.bishops_and_queens())
        & board.by_color(!color);
    for s in snipers {
        let between = attacks::between(king, s);
        if between.contains(sq) && (between & without).is_empty() {
            return true;
        }
    }
    false
}

/// Ô `sq` có bị bên `by` tấn công không.
pub fn is_attacked_by(pos: &Chess, by: Color, sq: Square) -> bool {
    pos.board().attacks_to(sq, by, pos.board().occupied()).any()
}

pub fn is_capture(_pos: &Chess, m: &Move) -> bool {
    m.is_capture()
}

pub fn gives_check(pos: &Chess, m: &Move) -> bool {
    after(pos, m).is_check()
}

pub fn outcome_str(winner: Option<Color>, draw: bool) -> Option<String> {
    if draw {
        return Some("1/2-1/2".into());
    }
    winner.map(|c| if c == Color::White { "1-0".into() } else { "0-1".into() })
}

/// Kết quả ván: chiếu hết, hòa cờ, thiếu quân, luật 50 nước (claim), lặp thế 3 lần (claim).
pub fn outcome_with_claims(pos: &Chess, history_keys: &[[u64; 11]]) -> Option<String> {
    if let Some(o) = pos.outcome() {
        return Some(o.to_string());
    }
    if pos.halfmoves() >= 100 {
        return Some("1/2-1/2".into());
    }
    if let Some(cur) = history_keys.last() {
        if history_keys.iter().filter(|k| *k == cur).count() >= 3 {
            return Some("1/2-1/2".into());
        }
    }
    None
}

pub fn repetition_key(pos: &Chess) -> [u64; 11] {
    let b = pos.board();
    [
        b.pawns().0, b.knights().0, b.bishops().0, b.rooks().0, b.queens().0, b.kings().0,
        b.white().0, b.black().0,
        (pos.turn() == Color::White) as u64,
        pos.castles().castling_rights().0,
        pos.ep_square(EnPassantMode::Legal).map(|s| s as u64 + 1).unwrap_or(0),
    ]
}

/// `(from, to)` theo kiểu UCI (nhập thành: vua đi từ e1 tới g1), giống `from_square`/`to_square` của python-chess.
pub fn move_squares(m: &Move) -> (Square, Square) {
    match UciMove::from_move(m, CastlingMode::Standard) {
        UciMove::Normal { from, to, .. } => (from, to),
        UciMove::Put { to, .. } => (to, to),
        UciMove::Null => (Square::A1, Square::A1),
    }
}

pub fn same_pair(a: (Square, Square), b: (Square, Square)) -> bool {
    (a.0 == b.0 && a.1 == b.1) || (a.0 == b.1 && a.1 == b.0)
}

pub fn promotion_of(m: &Move) -> Option<Role> {
    m.promotion()
}
