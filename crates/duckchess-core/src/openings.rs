//! Sách khai cuộc Trắng/Đen (dữ liệu trích từ bản Python vào `data/openings.json`).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::Deserialize;
use shakmaty::{Chess, Color, Position};

use crate::chessx::*;
use crate::quality::Suggestion;

const RAW: &str = include_str!("../data/openings.json");

#[derive(Deserialize)]
struct RawOpenings {
    warning: Vec<String>,
    white: Vec<(String, String)>,
    black: Vec<(String, String)>,
    white_lines: HashMap<String, Vec<Vec<String>>>,
    black_lines: HashMap<String, Vec<Vec<String>>>,
}

type Book = HashMap<String, HashMap<String, Vec<String>>>;

pub struct Openings {
    pub warning_keys: HashSet<String>,
    pub white: Vec<(String, String)>,
    pub black: Vec<(String, String)>,
    white_book: Book,
    black_book: Book,
}

fn pos_key(board: &Chess) -> String {
    format!("{} {}", board_fen(board.board()), if board.turn() == Color::White { "w" } else { "b" })
}

fn build_book(lines: &HashMap<String, Vec<Vec<String>>>) -> Book {
    let mut book = Book::new();
    for (opening_key, move_lines) in lines {
        let mut positions: HashMap<String, Vec<String>> = HashMap::new();
        for line in move_lines {
            let mut board = Chess::default();
            for uci in line {
                let key = pos_key(&board);
                let Some(mv) = parse_uci(&board, uci) else { break };
                let bucket = positions.entry(key).or_default();
                if !bucket.contains(uci) && bucket.len() < 2 {
                    bucket.push(uci.clone());
                }
                push(&mut board, &mv);
            }
        }
        book.insert(opening_key.clone(), positions);
    }
    book
}

pub fn openings() -> &'static Openings {
    static CELL: OnceLock<Openings> = OnceLock::new();
    CELL.get_or_init(|| {
        let raw: RawOpenings = serde_json::from_str(RAW).expect("openings.json hợp lệ");
        Openings {
            warning_keys: raw.warning.into_iter().collect(),
            white_book: build_book(&raw.white_lines),
            black_book: build_book(&raw.black_lines),
            white: raw.white,
            black: raw.black,
        }
    })
}

/// Tối đa hai nước sách khai cuộc ưu tiên cho thế cờ `fen` (rỗng nếu không có / quá nước 10).
pub fn preferred_opening_moves(fen: &str, opening_key: &str) -> Vec<String> {
    if opening_key.is_empty() {
        return vec![];
    }
    let Ok(board) = parse_fen(fen) else { return vec![] };
    if board.fullmoves().get() > 10 {
        return vec![];
    }
    let o = openings();
    let book = if board.turn() == Color::White { &o.white_book } else { &o.black_book };
    let mut result: Vec<String> = vec![];
    if let Some(cands) = book.get(opening_key).and_then(|b| b.get(&pos_key(&board))) {
        for uci in cands {
            if parse_uci(&board, uci).is_some() && !result.contains(uci) {
                result.push(uci.clone());
            }
            if result.len() == 2 {
                break;
            }
        }
    }
    result
}

pub fn preferred_opening_move(fen: &str, opening_key: &str) -> Option<String> {
    preferred_opening_moves(fen, opening_key).into_iter().next()
}

/// Thay danh sách gợi ý bằng nước trong sách khai cuộc (nếu có).
pub fn apply_opening_preference(fen: &str, suggestions: Vec<Suggestion>, opening_key: &str) -> Vec<Suggestion> {
    let book_moves = preferred_opening_moves(fen, opening_key);
    if book_moves.is_empty() {
        return suggestions;
    }
    book_moves
        .iter()
        .take(2)
        .enumerate()
        .map(|(i, uci)| {
            let mut entry = suggestions.iter().find(|s| &s.mv == uci).cloned().unwrap_or(Suggestion {
                mv: uci.clone(),
                san: None,
                category: String::new(),
                evaluation: None,
                depth: None,
                loss_cp: 0,
                reason: None,
            });
            entry.category = if i == 0 { "best" } else { "good" }.into();
            entry.reason = Some("Trong sách khai cuộc".into());
            entry
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_match_python() {
        let o = openings();
        assert_eq!(o.white.len(), 25);
        assert_eq!(o.black.len(), 22);
        assert!(o.warning_keys.contains("bongcloud"));
    }

    #[test]
    fn every_book_line_is_legal() {
        // Tương đương tests/test_opening_book_legality.py
        let raw: RawOpenings = serde_json::from_str(RAW).unwrap();
        for lines in [&raw.white_lines, &raw.black_lines] {
            for (key, ls) in lines {
                for line in ls {
                    let mut b = Chess::default();
                    for uci in line {
                        let m = parse_uci(&b, uci).unwrap_or_else(|| panic!("{key}: nước {uci} không hợp lệ"));
                        push(&mut b, &m);
                    }
                }
            }
        }
    }

    #[test]
    fn italian_first_move() {
        assert_eq!(preferred_opening_move(STARTING_FEN, "italian").as_deref(), Some("e2e4"));
    }
}

#[cfg(test)]
mod troll_tests {
    use super::*;

    fn after_moves(moves: &[&str]) -> String {
        let mut b = Chess::default();
        for u in moves {
            let m = parse_uci(&b, u).unwrap();
            push(&mut b, &m);
        }
        fen_of(&b)
    }

    #[test]
    fn troll_openings_follow_requested_lines() {
        let first = |fen: &str, key: &str| apply_opening_preference(fen, vec![], key)[0].mv.clone();
        assert_eq!(first(STARTING_FEN, "bongcloud"), "e2e4");
        assert_eq!(first(&after_moves(&["e2e4", "e7e5"]), "bongcloud"), "e1e2");
        assert_eq!(first(STARTING_FEN, "dog_gambit"), "c2c3");
        assert_eq!(first(&after_moves(&["c2c3", "d7d5"]), "dog_gambit"), "b1a3");
    }
}
