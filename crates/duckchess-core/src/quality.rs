//! Phân loại chất lượng nước đi (best / good / brilliant) từ kết quả MultiPV của Stockfish.

use serde::Serialize;
use shakmaty::{Chess, Color, Position, Role};

use crate::chessx::*;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Eval {
    #[serde(rename = "type")]
    pub kind: String, // "cp" | "mate"
    pub value: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct AnalysisLine {
    pub rank: usize,
    #[serde(rename = "move")]
    pub mv: Option<String>,
    pub san: Option<String>,
    pub evaluation: Option<Eval>,
    pub depth: Option<u32>,
    pub seldepth: Option<u32>,
    pub nodes: Option<u64>,
    pub nps: Option<u64>,
    pub pv: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Suggestion {
    #[serde(rename = "move")]
    pub mv: String,
    pub san: Option<String>,
    pub category: String,
    pub evaluation: Option<Eval>,
    pub depth: Option<u32>,
    pub loss_cp: i64,
    pub reason: Option<String>,
}

/// Điểm theo góc nhìn bên đang đi (mate quy về ±100000 trừ theo độ dài).
pub fn score_for_side_to_move(pos: &Chess, evaluation: Option<&Eval>) -> Option<i64> {
    let e = evaluation?;
    let sign = if pos.turn() == Color::White { 1 } else { -1 };
    if e.kind == "mate" {
        let rel = e.value * sign;
        return Some(if rel > 0 {
            100_000 - (rel.abs() * 100).min(9_000)
        } else if rel < 0 {
            -100_000 + (rel.abs() * 100).min(9_000)
        } else {
            0
        });
    }
    Some(e.value * sign)
}

pub fn is_sacrifice(board: &Chess, move_uci: &str) -> bool {
    let Some(mv) = parse_uci(board, move_uci) else { return false };
    let (from, to) = move_squares(&mv);
    let Some(piece) = board.board().piece_at(from) else { return false };
    if matches!(piece.role, Role::Pawn | Role::King) {
        return false;
    }
    let mover = board.turn();
    let captured_value = board.board().piece_at(to).map(|p| piece_value(p.role)).unwrap_or(0);
    let moved_value = piece_value(piece.role);

    let after_pos = after(board, &mv);
    if after_pos.is_checkmate() {
        return false;
    }
    let replies = after_pos.legal_moves();
    let direct_candidate = moved_value >= 3 && (moved_value - captured_value >= 2 || captured_value == 0);
    if direct_candidate {
        for reply in replies.iter() {
            let (rf, rt) = move_squares(reply);
            if rt != to || !reply.is_capture() {
                continue;
            }
            let attacker_value =
                after_pos.board().piece_at(rf).map(|p| piece_value(p.role)).unwrap_or(99);
            if !is_attacked_by(&after_pos, mover, to)
                || (attacker_value < moved_value && moved_value - captured_value - attacker_value >= -1)
            {
                return true;
            }
        }
    }

    for (square, victim) in after_pos.board().clone() {
        if victim.color != mover || square == to {
            continue;
        }
        let victim_value = piece_value(victim.role);
        if victim_value < 3 || captured_value >= victim_value - 1 {
            continue;
        }
        let threatened = replies.iter().any(|reply| {
            let (rf, rt) = move_squares(reply);
            rt == square
                && reply.is_capture()
                && (!is_attacked_by(&after_pos, mover, square)
                    || after_pos
                        .board()
                        .piece_at(rf)
                        .map(|a| piece_value(a.role))
                        .unwrap_or(99)
                        <= victim_value - 2)
        });
        if !threatened {
            continue;
        }
        let mut saved_before = false;
        for alt in board.legal_moves().iter() {
            if *alt == mv {
                continue;
            }
            let position = after(board, alt);
            let hit = position.legal_moves().iter().any(|r| {
                move_squares(r).1 == square && r.is_capture()
            });
            if !hit {
                saved_before = true;
                break;
            }
        }
        if saved_before {
            return true;
        }
    }
    false
}

pub fn is_forcing_line(board: &Chess, pv: &[String]) -> bool {
    let mut position = board.clone();
    let mut forcing = 0;
    for uci in pv.iter().take(5) {
        let Some(m) = parse_uci(&position, uci) else { break };
        if gives_check(&position, &m) || m.is_capture() || m.promotion().is_some() {
            forcing += 1;
        }
        push(&mut position, &m);
    }
    forcing >= 2
}

/// Chỉ gắn "brilliant" cho nước thí quân quyết định, có hỗ trợ đủ sâu.
pub fn classify_best_move_quality(board: &Chess, lines: &[AnalysisLine]) -> (String, Option<String>) {
    let best = || ("best".to_string(), None);
    if lines.len() < 2 || lines[0].mv.is_none() {
        return best();
    }
    let depth = lines[0].depth.unwrap_or(0).min(lines[1].depth.unwrap_or(0));
    if depth < 12 {
        return best();
    }
    let (Some(top), Some(second)) = (
        score_for_side_to_move(board, lines[0].evaluation.as_ref()),
        score_for_side_to_move(board, lines[1].evaluation.as_ref()),
    ) else {
        return best();
    };
    if !is_sacrifice(board, lines[0].mv.as_deref().unwrap()) {
        return best();
    }
    if top >= 90_000 && second < 90_000 {
        return ("brilliant".into(), Some("Thí quân ép chiếu hết bắt buộc".into()));
    }
    if top >= -15 && second < 400 {
        if top >= 80 && (top - second >= 60 || second <= 30) {
            return ("brilliant".into(), Some("Thí quân chính xác tạo ưu thế quyết định".into()));
        }
        if second <= -150 {
            return ("brilliant".into(), Some("Thí quân thiên tài cứu ván cờ".into()));
        }
    }
    best()
}

/// Tối đa ba lựa chọn hàng đầu rồi tối đa ba phương án tốt.
pub fn build_move_suggestions(
    board: &Chess,
    lines: &[AnalysisLine],
    best_move_quality: &str,
    quality_reason: Option<&str>,
) -> Vec<Suggestion> {
    if lines.is_empty() || lines[0].mv.is_none() {
        return vec![];
    }
    let best_score = score_for_side_to_move(board, lines[0].evaluation.as_ref());
    let mut top: Vec<Suggestion> = vec![];
    let mut good: Vec<Suggestion> = vec![];
    let mut used: Vec<String> = vec![];
    let mut has_brilliant = best_move_quality == "brilliant";
    for (index, line) in lines.iter().enumerate() {
        let Some(mv) = line.mv.clone() else { continue };
        if used.contains(&mv) {
            continue;
        }
        let score = score_for_side_to_move(board, line.evaluation.as_ref());
        let mut loss: Option<i64> = if index == 0 { Some(0) } else { None };
        if let (Some(s), Some(b)) = (score, best_score) {
            loss = Some((b - s).max(0));
        }
        let Some(loss) = loss else { continue };
        if loss > 100 {
            continue;
        }
        let mut reason: Option<String> = None;
        let category: &str;
        if index == 0 && has_brilliant {
            category = "brilliant";
            reason = quality_reason.map(str::to_string);
        } else if !has_brilliant
            && top.len() < 3
            && index > 0
            && loss <= 25
            && score.map(|s| s >= 100).unwrap_or(false)
            && best_score.map(|b| b < 600).unwrap_or(false)
            && line.depth.unwrap_or(0) >= 14
            && is_sacrifice(board, &mv)
            && is_forcing_line(board, &line.pv)
        {
            category = "brilliant";
            reason = Some("Hy sinh buộc, gần như ngang nước máy tốt nhất".into());
            has_brilliant = true;
        } else if loss <= 20 && top.len() < 3 {
            category = "best";
        } else if loss > 0 && good.len() < 3 {
            category = "good";
        } else {
            continue;
        }
        let s = Suggestion {
            mv: mv.clone(),
            san: line.san.clone(),
            category: category.into(),
            evaluation: line.evaluation.clone(),
            depth: line.depth,
            loss_cp: loss,
            reason,
        };
        if category == "good" { good.push(s) } else { top.push(s) }
        used.push(mv);
    }
    top.extend(good);
    top
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(mv: &str, depth: u32, kind: &str, value: i64, pv: Option<&[&str]>) -> AnalysisLine {
        AnalysisLine {
            rank: 0,
            mv: Some(mv.into()),
            san: None,
            evaluation: Some(Eval { kind: kind.into(), value }),
            depth: Some(depth),
            seldepth: None,
            nodes: None,
            nps: None,
            pv: pv.map(|p| p.iter().map(|s| s.to_string()).collect()).unwrap_or_else(|| vec![mv.into()]),
        }
    }
    fn b(fen: &str) -> Chess {
        parse_fen(fen).unwrap()
    }
    fn start() -> Chess {
        Chess::default()
    }

    #[test]
    fn forced_mate_without_sacrifice_is_best() {
        let q = classify_best_move_quality(
            &start(),
            &[line("e2e4", 18, "mate", 3, None), line("d2d4", 18, "cp", 20, None)],
        );
        assert_eq!(q, ("best".into(), None));
        let black = b("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR b KQkq - 0 1");
        let q = classify_best_move_quality(
            &black,
            &[line("e7e5", 18, "mate", -4, None), line("d7d5", 18, "cp", 10, None)],
        );
        assert_eq!(q, ("best".into(), None));
    }

    #[test]
    fn sacrificial_forced_mate_is_brilliant() {
        let w = b("5rk1/5ppp/8/8/8/2B2Q2/5PPP/4R2K w - - 0 1");
        let q = classify_best_move_quality(
            &w,
            &[line("f3f7", 18, "mate", 2, Some(&["f3f7", "g8f7"])), line("e1e8", 18, "cp", 10, None)],
        );
        assert_eq!(q.0, "brilliant");
        let k = b("4r2k/5ppp/2b2q2/8/8/8/5PPP/5RK1 b - - 0 1");
        let q = classify_best_move_quality(
            &k,
            &[line("f6f2", 18, "mate", -2, Some(&["f6f2", "g1f2"])), line("e8e2", 18, "cp", -10, None)],
        );
        assert_eq!(q.0, "brilliant");
    }

    #[test]
    fn direct_and_indirect_sacrifices() {
        let d = b("r1bq1rk1/ppp2ppp/2n5/3np3/1b6/2NB1N2/PPPP1PPP/R1BQK2R w KQ - 0 1");
        let q = classify_best_move_quality(
            &d,
            &[line("d3h7", 18, "cp", 220, Some(&["d3h7", "g8h7"])), line("e1g1", 18, "cp", 15, None)],
        );
        assert_eq!(q.0, "brilliant");
        let i = b("4k3/4q3/8/8/8/5N2/4R3/6K1 w - - 0 1");
        let q = classify_best_move_quality(
            &i,
            &[line("f3g5", 18, "cp", 210, Some(&["f3g5", "e7e2"])), line("e2e1", 18, "cp", 0, None)],
        );
        assert_eq!(q.0, "brilliant");
    }

    #[test]
    fn overkill_or_losing_sacrifice_is_not_brilliant() {
        let d = b("r1bq1rk1/ppp2ppp/2n5/3np3/1b6/2NB1N2/PPPP1PPP/R1BQK2R w KQ - 0 1");
        for (a, c) in [(620, 480), (-120, -220)] {
            let q = classify_best_move_quality(
                &d,
                &[line("d3h7", 18, "cp", a, Some(&["d3h7", "g8h7"])), line("e1g1", 18, "cp", c, None)],
            );
            assert_eq!(q, ("best".into(), None));
        }
    }

    #[test]
    fn small_gap_and_large_gap_not_brilliant() {
        let q = classify_best_move_quality(
            &start(),
            &[line("e2e4", 18, "cp", 32, None), line("d2d4", 18, "cp", 25, None), line("g1f3", 18, "cp", 18, None)],
        );
        assert_eq!(q.0, "best");
        let q = classify_best_move_quality(
            &start(),
            &[line("e2e4", 18, "cp", 260, None), line("d2d4", 18, "cp", 20, None)],
        );
        assert_eq!(q, ("best".into(), None));
    }

    #[test]
    fn four_suggestions_for_black() {
        let mut board = start();
        let m = parse_uci(&board, "e2e4").unwrap();
        push(&mut board, &m);
        let s = build_move_suggestions(
            &board,
            &[
                line("c7c5", 18, "cp", 25, None),
                line("e7e5", 18, "cp", 31, None),
                line("e7e6", 18, "cp", 42, None),
                line("c7c6", 18, "cp", 63, None),
                line("g7g5", 18, "cp", 205, None),
            ],
            "best",
            None,
        );
        let got: Vec<(String, String)> = s.iter().map(|x| (x.mv.clone(), x.category.clone())).collect();
        let want: Vec<(String, String)> =
            [("c7c5", "best"), ("e7e5", "best"), ("e7e6", "best"), ("c7c6", "good")]
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn one_top_then_three_good() {
        let s = build_move_suggestions(
            &start(),
            &[
                line("e2e4", 18, "cp", 55, None),
                line("d2d4", 18, "cp", 30, None),
                line("g1f3", 18, "cp", 20, None),
                line("c2c4", 18, "cp", 0, None),
            ],
            "best",
            None,
        );
        let cats: Vec<&str> = s.iter().map(|x| x.category.as_str()).collect();
        assert_eq!(cats, ["best", "good", "good", "good"]);
    }

    #[test]
    fn brilliant_exact_move_stays_first() {
        let s = build_move_suggestions(
            &start(),
            &[line("e2e4", 18, "mate", 3, None), line("d2d4", 18, "cp", 20, None)],
            "brilliant",
            Some("Chuỗi thắng bắt buộc"),
        );
        assert_eq!(s[0].mv, "e2e4");
        assert_eq!(s[0].category, "brilliant");
        assert_eq!(s[0].reason.as_deref(), Some("Chuỗi thắng bắt buộc"));
    }

    #[test]
    fn forcing_sacrifice_is_prioritised() {
        let board = b("4k2r/8/8/8/7p/8/8/3QK3 w - - 0 1");
        let s = build_move_suggestions(
            &board,
            &[
                line("d1d8", 18, "cp", 300, Some(&["d1d8"])),
                line("d1h5", 18, "cp", 275, Some(&["d1h5", "h8h5", "e1e2"])),
                line("d1d7", 18, "cp", 240, Some(&["d1d7"])),
                line("d1a1", 18, "cp", 20, None),
            ],
            "best",
            None,
        );
        let got: Vec<(&str, &str)> = s.iter().map(|x| (x.mv.as_str(), x.category.as_str())).collect();
        assert_eq!(got, [("d1d8", "best"), ("d1h5", "brilliant"), ("d1d7", "good")]);
    }
}
