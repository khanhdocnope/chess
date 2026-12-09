//! Sách khai cuộc 44+ khai cuộc Trắng/Đen — dữ liệu extract từ `desktop/openings.py` (openings.json),
//! logic `_build_book` / `preferred_opening_moves` / `apply_opening_preference` port nguyên bản.

use crate::engine::Suggestion;
use crate::game::{fen_of, move_from_uci, parse_fen, STARTING_FEN};
use shakmaty::{Color, Position};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Deserialize, Clone)]
pub struct OpeningEntry {
    pub label: String,
    pub key: String,
}

#[derive(Debug, Deserialize)]
struct OpeningsData {
    white: Vec<OpeningEntry>,
    black: Vec<OpeningEntry>,
    warning_keys: Vec<String>,
    white_lines: HashMap<String, Vec<Vec<String>>>,
    black_lines: HashMap<String, Vec<Vec<String>>>,
}

static DATA: OnceLock<OpeningsData> = OnceLock::new();
// key = "{board_fen} {turn}", value = tối đa 2 UCI
static WHITE_BOOK: OnceLock<HashMap<String, HashMap<String, Vec<String>>>> = OnceLock::new();
static BLACK_BOOK: OnceLock<HashMap<String, HashMap<String, Vec<String>>>> = OnceLock::new();

fn data() -> &'static OpeningsData {
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/openings.json")).expect("openings.json hợp lệ")
    })
}

pub fn warning_keys() -> &'static [String] {
    &data().warning_keys
}

pub fn white_openings() -> &'static [OpeningEntry] {
    &data().white
}

pub fn black_openings() -> &'static [OpeningEntry] {
    &data().black
}

fn pos_key_from_fen(fen: &str) -> String {
    let parts: Vec<&str> = fen.split(' ').collect();
    format!(
        "{} {}",
        parts.first().copied().unwrap_or(""),
        parts.get(1).copied().unwrap_or("w")
    )
}

fn build_book(lines: &HashMap<String, Vec<Vec<String>>>) -> HashMap<String, HashMap<String, Vec<String>>> {
    let mut book: HashMap<String, HashMap<String, Vec<String>>> = HashMap::new();
    for (opening_key, move_lines) in lines {
        let mut positions: HashMap<String, Vec<String>> = HashMap::new();
        for line in move_lines {
            let mut pos = parse_fen(STARTING_FEN).unwrap();
            for uci in line {
                let key = pos_key_from_fen(&fen_of(&pos));
                let mv = match move_from_uci(&pos, uci) {
                    Some(m) => m,
                    None => break,
                };
                let bucket = positions.entry(key).or_default();
                if !bucket.contains(uci) && bucket.len() < 2 {
                    bucket.push(uci.clone());
                }
                pos = pos.clone().play(&mv).unwrap();
            }
        }
        book.insert(opening_key.clone(), positions);
    }
    book
}

fn white_book() -> &'static HashMap<String, HashMap<String, Vec<String>>> {
    WHITE_BOOK.get_or_init(|| build_book(&data().white_lines))
}

fn black_book() -> &'static HashMap<String, HashMap<String, Vec<String>>> {
    BLACK_BOOK.get_or_init(|| build_book(&data().black_lines))
}

/// Nước sách ưu tiên (tối đa 2) cho thế cờ, giống `preferred_opening_moves`.
pub fn preferred_opening_moves(fen: &str, opening_key: &str) -> Vec<String> {
    if opening_key.is_empty() {
        return Vec::new();
    }
    let pos = match parse_fen(fen) {
        Ok(p) => p,
        Err(_) => return Vec::new(),
    };
    if pos.fullmoves().get() > 10 {
        return Vec::new();
    }
    let key = pos_key_from_fen(fen);
    let book = if pos.turn() == Color::White { white_book() } else { black_book() };
    let candidates = book.get(opening_key).and_then(|b| b.get(&key)).cloned().unwrap_or_default();
    let mut result = Vec::new();
    for uci in candidates {
        if move_from_uci(&pos, &uci).is_some() && !result.contains(&uci) {
            result.push(uci);
        }
        if result.len() == 2 {
            break;
        }
    }
    result
}

pub fn preferred_opening_move(fen: &str, opening_key: &str) -> Option<String> {
    preferred_opening_moves(fen, opening_key).into_iter().next()
}

/// Đưa nước sách lên đầu danh sách gợi ý (port `apply_opening_preference`).
pub fn apply_opening_preference(fen: &str, suggestions: Vec<Suggestion>, opening_key: &str) -> Vec<Suggestion> {
    let book_moves = preferred_opening_moves(fen, opening_key);
    if book_moves.is_empty() {
        return suggestions;
    }
    let by_move: HashMap<String, Suggestion> = suggestions
        .iter()
        .map(|s| (s.move_uci.clone(), s.clone()))
        .collect();
    let mut out = Vec::new();
    for (index, uci) in book_moves.iter().take(2).enumerate() {
        let mut entry = by_move
            .get(uci)
            .cloned()
            .unwrap_or_else(|| Suggestion {
                move_uci: uci.clone(),
                san: parse_fen(fen).ok().and_then(|p| {
                    move_from_uci(&p, uci).map(|m| crate::game::san_of(&p, &m))
                }),
                category: "best".to_string(),
                evaluation: None,
                depth: None,
                loss_cp: 0,
                reason: None,
            });
        entry.move_uci = uci.clone();
        entry.category = if index == 0 { "best" } else { "good" }.to_string();
        entry.reason = Some("Trong sách khai cuộc".to_string());
        out.push(entry);
    }
    out
}

/// Tên khai cuộc suy từ lịch sử nước UCI (khớp chuỗi dài nhất trong sách của cả hai bên).
pub fn detect_opening(moves_uci: &[String]) -> Option<String> {
    if moves_uci.is_empty() {
        return None;
    }
    let mut best: Option<(usize, String)> = None;
    for (entries, lines) in [
        (&data().white, &data().white_lines),
        (&data().black, &data().black_lines),
    ] {
        for entry in entries {
            if entry.key.is_empty() {
                continue;
            }
            let Some(opening_lines) = lines.get(&entry.key) else { continue };
            for line in opening_lines {
                let n = line.iter().zip(moves_uci.iter()).take_while(|(a, b)| a == b).count();
                if n >= 2 && best.as_ref().map(|(bn, _)| n > *bn).unwrap_or(true) {
                    best = Some((n, entry.label.clone()));
                }
            }
        }
    }
    best.map(|(_, label)| label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_match_original_counts() {
        // Bản gốc: 25 mục Trắng (gồm "Không"), 22 mục Đen.
        assert_eq!(white_openings().len(), 25);
        assert_eq!(black_openings().len(), 22);
        assert_eq!(warning_keys().len(), 3);
    }

    #[test]
    fn italian_book_first_move() {
        // Sau 1.e4 e5 2.Nf3 Nc6 3.Bc4 ... sách Italian gợi ý Bc5 đáp lại là nước Đen — kiểm tra Trắng:
        // Thế cờ khởi đầu với key italian → e2e4 trong bucket (tối đa 2 ứng viên gồm e2e4).
        let moves = preferred_opening_moves(STARTING_FEN, "italian");
        assert!(moves.contains(&"e2e4".to_string()), "moves={moves:?}");
        // "sicilian" là sách Đen nên ở lượt Trắng không có gợi ý (đúng như bản Python chọn sách theo lượt).
        assert!(preferred_opening_moves(STARTING_FEN, "sicilian").is_empty());
        // Sau 1.e4, đến lượt Đen: sicilian book gợi ý c7c5
        let after_e4 = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
        let moves = preferred_opening_moves(after_e4, "sicilian");
        assert!(moves.contains(&"c7c5".to_string()), "moves={moves:?}");
    }

    #[test]
    fn all_book_lines_legal() {
        // Mọi dòng sách đều hợp lệ (đã kiểm ở bước extract, kiểm lại bằng shakmaty).
        for (key, lines) in data().white_lines.iter().chain(data().black_lines.iter()) {
            for line in lines {
                let mut pos = parse_fen(STARTING_FEN).unwrap();
                for uci in line {
                    let mv = move_from_uci(&pos, uci).unwrap_or_else(|| panic!("{key}: {uci} không hợp lệ"));
                    pos = pos.clone().play(&mv).unwrap();
                }
            }
        }
    }

    #[test]
    fn detect_opening_sicilian() {
        let moves: Vec<String> = ["e2e4", "c7c5"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let name = detect_opening(&moves).unwrap();
        assert!(name.contains("Sicilian"), "name={name}");
    }
}
