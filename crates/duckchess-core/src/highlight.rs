//! Đọc hai ô tô sáng của nước đi cuối, suy ra nước đi/bên vừa đi, và nhận biết thế khai cuộc chuẩn.

use shakmaty::{Color, Piece, Role, Square};

use crate::chessx::*;
use crate::imgops::*;
use crate::vision::{square_to_visual_index, visual_index_to_square, Frame, Orientation};

fn bg_color(sq: &Img) -> [f32; 3] {
    let n = sq.w;
    let corner = 4.max((n as f64 * 0.18).round() as usize);
    let inset = 2.max((n as f64 * 0.05).round() as usize);
    let patches = [
        (inset, corner, inset, corner),
        (inset, corner, n - corner, n - inset),
        (n - corner, n - inset, inset, corner),
        (n - corner, n - inset, n - corner, n - inset),
    ];
    let mut cols = [[0f32; 3]; 4];
    for (pi, (y0, y1, x0, x1)) in patches.iter().enumerate() {
        for c in 0..3 {
            let v: Vec<f32> = (*y0..*y1).flat_map(|y| (*x0..*x1).map(move |x| (y, x))).map(|(y, x)| sq.at(x, y)[c] as f32).collect();
            cols[pi][c] = median(&v);
        }
    }
    let mut out = [0f32; 3];
    for c in 0..3 { out[c] = median(&cols.iter().map(|k| k[c]).collect::<Vec<_>>()); }
    out
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn cosine(a: [f32; 3], da: f32, b: [f32; 3], db: f32) -> f32 { dot(a, b) / (da * db + 1e-8) }

/// Hai chỉ số ô (theo thứ tự hiển thị 0..63) được tô sáng, nếu rõ ràng.
pub fn infer_highlighted_visual_pair(squares: &[Img]) -> Option<(usize, usize)> {
    let colors: Vec<[f32; 3]> = squares.iter().map(bg_color).collect();
    let mut deltas = vec![[0f32; 3]; 64];
    let mut dist = vec![0f32; 64];
    for parity in 0..2 {
        let idx: Vec<usize> = (0..64).filter(|i| ((i / 8) + (i % 8)) % 2 == parity).collect();
        let mut base = [0f32; 3];
        for c in 0..3 { base[c] = median(&idx.iter().map(|&i| colors[i][c]).collect::<Vec<_>>()); }
        for &i in &idx {
            for c in 0..3 { deltas[i][c] = colors[i][c] - base[c]; }
            dist[i] = dot(deltas[i], deltas[i]).sqrt();
        }
    }
    let mut ranked: Vec<usize> = (0..64).collect();
    ranked.sort_by(|&a, &b| dist[a].partial_cmp(&dist[b]).unwrap_or(std::cmp::Ordering::Equal));
    ranked.reverse();
    let (first, second, third, fourth) = (ranked[0], ranked[1], ranked[2], ranked[3]);

    // RGB: kênh 0 = đỏ, 1 = lục, 2 = lam.
    let is_red = |i: usize| -> bool {
        let shift = deltas[i][0] - deltas[i][2].max(deltas[i][1]);
        let abs = colors[i][0] - colors[i][2].max(colors[i][1]);
        shift >= 30.0 && abs >= 38.0
    };
    let has_red = ranked[..4].iter().any(|&i| dist[i] >= 18.0 && is_red(i));
    if has_red {
        let non_red: Vec<usize> = ranked[..8].iter().copied().filter(|&i| !is_red(i)).collect();
        if non_red.len() < 2 { return None; }
        let (a, b) = (non_red[0], non_red[1]);
        let c = if non_red.len() >= 3 { non_red[2] } else { non_red[1] };
        if dist[b] < 18.0 { return None; }
        let cos_ab = cosine(deltas[a], dist[a], deltas[b], dist[b]);
        let mag = dist[a].min(dist[b]) / dist[a].max(dist[b]).max(1e-8);
        if dist[b] >= 25.0 && dist[b] >= dist[c].max(1.0) * 2.2 { return Some((a, b)); }
        if dist[b] >= dist[c].max(1.0) * 1.45 && cos_ab >= 0.84 && mag >= 0.52 { return Some((a, b)); }
        return None;
    }
    // Tầng 1: hai ô tô rõ ràng.
    if dist[second] >= 25.0 && dist[second] >= dist[third].max(1.0) * 2.5 { return Some((first, second)); }
    // Tầng 2: bàn có hoạ tiết (mây...).
    if dist[second] >= 18.0 && dist[second] >= dist[third].max(1.0) * 1.50 {
        let cos01 = cosine(deltas[first], dist[first], deltas[second], dist[second]);
        let mag01 = dist[first].min(dist[second]) / dist[first].max(dist[second]).max(1e-8);
        let cos_third = if dist[third] > 8.0 {
            cosine(deltas[first], dist[first], deltas[third], dist[third]).max(cosine(deltas[second], dist[second], deltas[third], dist[third]))
        } else { 0.0 };
        if cos01 >= 0.85 && mag01 >= 0.55 && (dist[second] >= dist[third].max(1.0) * 1.85 || cos_third < 0.70) { return Some((first, second)); }
    }
    // Tầng 3: khối ba ô (có thêm ô chiếu tướng).
    if dist[third] >= 18.0 && dist[third] >= dist[fourth].max(1.0) * 1.45 {
        let trio = [first, second, third];
        let mut pairs = vec![];
        for (a, b, c) in [(trio[0], trio[1], trio[2]), (trio[0], trio[2], trio[1]), (trio[1], trio[2], trio[0])] {
            let cos_ab = cosine(deltas[a], dist[a], deltas[b], dist[b]);
            let cos_ac = cosine(deltas[a], dist[a], deltas[c], dist[c]);
            let cos_bc = cosine(deltas[b], dist[b], deltas[c], dist[c]);
            let mag = dist[a].min(dist[b]) / dist[a].max(dist[b]).max(1e-8);
            if cos_ab >= 0.84 && mag >= 0.52 && cos_ac.max(cos_bc) < 0.65 { pairs.push((a, b)); }
        }
        if pairs.len() == 1 { return Some(pairs[0]); }
    }
    None
}

pub fn infer_highlighted_squares(frame: &Frame, o: Orientation) -> Option<(Square, Square)> {
    let (a, b) = infer_highlighted_visual_pair(&frame.squares)?;
    Some((visual_index_to_square(a, o), visual_index_to_square(b, o)))
}

/// Nước đi cuối + bên vừa đi, chỉ dựa vào ô có quân và màu quân (không đoán loại quân).
pub fn infer_highlighted_transition(frame: &Frame, o: Orientation, occupied: u64, white: u64, black: u64) -> Option<(String, Color)> {
    let (h0, h1) = infer_highlighted_squares(frame, o)?;
    let bit = |s: Square| 1u64 << (s as u32);
    let src: Vec<Square> = [h0, h1].into_iter().filter(|&s| occupied & bit(s) == 0).collect();
    let dst: Vec<Square> = [h0, h1].into_iter().filter(|&s| occupied & bit(s) != 0).collect();
    if src.len() != 1 || dst.len() != 1 { return None; }
    let color = if white & bit(dst[0]) != 0 { Color::White } else if black & bit(dst[0]) != 0 { Color::Black } else { return None };
    Some((format!("{}{}", src[0], dst[0]), color))
}

pub fn move_geometry_matches(piece: Piece, source: Square, dest: Square) -> bool {
    let (sf, sr) = (source as i32 % 8, source as i32 / 8);
    let (df, dr) = (dest as i32 % 8, dest as i32 / 8);
    let fd = (df - sf).abs();
    let rd = dr - sr;
    let ard = rd.abs();
    match piece.role {
        Role::Pawn => {
            let dir = if piece.color == Color::White { 1 } else { -1 };
            (rd == dir || rd == 2 * dir) && fd <= 1
        }
        Role::Knight => { let mut v = [fd, ard]; v.sort(); v == [1, 2] }
        Role::Bishop => fd == ard && fd > 0,
        Role::Rook => (fd == 0) != (ard == 0),
        Role::Queen => (fd == ard && fd > 0) || ((fd == 0) != (ard == 0)),
        Role::King => fd.max(ard) == 1 || (fd == 2 && ard == 0),
    }
}

/// Nước đi cuối suy ra từ hai ô tô sáng và bố trí quân đã đọc.
pub fn infer_highlighted_move(frame: &Frame, o: Orientation, board_fen_str: &str) -> Option<(String, Color)> {
    let board = parse_placement(board_fen_str).ok()?;
    let (h0, h1) = infer_highlighted_squares(frame, o)?;
    let occ: Vec<Square> = [h0, h1].into_iter().filter(|&s| board.piece_at(s).is_some()).collect();
    let empty: Vec<Square> = [h0, h1].into_iter().filter(|&s| board.piece_at(s).is_none()).collect();
    if occ.len() != 1 || empty.len() != 1 { return None; }
    let (source, dest) = (empty[0], occ[0]);
    let piece = board.piece_at(dest)?;
    if !move_geometry_matches(piece, source, dest) { return None; }
    Some((format!("{source}{dest}"), piece.color))
}

pub fn is_standard_start_energies(energies: &[f32]) -> bool {
    let expected: Vec<usize> = (0..16).chain(48..64).collect();
    let mut order: Vec<usize> = (0..64).collect();
    order.sort_by(|&a, &b| energies[a].partial_cmp(&energies[b]).unwrap_or(std::cmp::Ordering::Equal));
    let strongest: std::collections::HashSet<usize> = order[32..].iter().copied().collect();
    let overlap = expected.iter().filter(|i| strongest.contains(i)).count();
    let outer: Vec<f32> = expected.iter().map(|&i| energies[i]).collect();
    let outer_mean = outer.iter().sum::<f32>() / outer.len() as f32;
    let outer_min = outer.iter().cloned().fold(f32::INFINITY, f32::min);
    let middle_max = energies[16..48].iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    overlap == 32 && outer_mean >= 0.02 && outer_min > 0.01 && middle_max <= outer_min * 0.7
}

/// Thế khai cuộc chuẩn 32 quân (chỉ dựa vào năng lượng cạnh của từng ô, không cần biết giao diện).
pub fn check_standard_start(frame: &Frame) -> bool {
    let s2 = 36 * 36;
    let energies: Vec<f32> = frame.sigs.iter().map(|s| s[s2..].iter().sum::<f32>() / s2 as f32).collect();
    is_standard_start_energies(&energies)
}

pub fn looks_like_standard_start(image: &Img) -> bool {
    Frame::new(image).map(|f| check_standard_start(&f)).unwrap_or(false)
}

#[allow(dead_code)]
fn _unused(_: Square) -> usize { square_to_visual_index(Square::A1, Orientation::White) }
