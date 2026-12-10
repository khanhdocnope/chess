//! Nhận diện bàn cờ bằng mẫu (template) hiệu chỉnh từ một thế cờ đã biết. Bản Rust thuần của `vision/recognizer.py`
//! (phần: hiệu chỉnh, nhận diện quân, ô có quân, màu quân, hướng bàn, ngân hàng giao diện).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shakmaty::{Bitboard, Chess, Color, Position, Role, Square};

use crate::chessx::*;
use crate::imgops::*;

pub const PIECE_LABELS: [char; 12] = ['P', 'N', 'B', 'R', 'Q', 'K', 'p', 'n', 'b', 'r', 'q', 'k'];
pub const EMPTY_LABEL: char = '.';
pub const SIGNATURE_SIZE: usize = 36;
pub const BOARD_SIZE: usize = 576;
pub const SHIFT_PAD: usize = 3;
const INNER: usize = SIGNATURE_SIZE - 2 * SHIFT_PAD;
const SIG_LEN: usize = 2 * SIGNATURE_SIZE * SIGNATURE_SIZE;
const MAX_THEME_BANK_SIZE: usize = 12;

#[derive(Debug, Clone, thiserror::Error)]
pub enum VisionError {
    #[error("{0}")]
    Calibration(String),
    #[error("{0}")]
    Recognition(String),
}
fn rec_err<T>(m: &str) -> Result<T, VisionError> {
    Err(VisionError::Recognition(m.into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    White,
    Black,
}
impl Orientation {
    pub fn as_str(self) -> &'static str {
        match self { Orientation::White => "white", Orientation::Black => "black" }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s { "white" => Some(Self::White), "black" => Some(Self::Black), _ => None }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct BoardRecognition {
    pub board_fen: String,
    pub confidence: f64,
    pub orientation: String,
    pub labels: Vec<char>,
    pub square_confidences: Vec<f64>,
}

#[derive(Clone, Debug)]
pub struct OccupancyRecognition {
    pub occupied: u64,
    pub confidence: f64,
    pub orientation: Orientation,
    pub square_confidences: Vec<f64>,
}

#[derive(Clone, Debug)]
pub struct PieceColorRecognition {
    pub white: u64,
    pub black: u64,
    pub confidence: f64,
    pub orientation: Orientation,
    pub labels: Vec<char>, // 'w' | 'b' | '.'
    pub square_confidences: Vec<f64>,
}
impl PieceColorRecognition {
    pub fn occupied(&self) -> u64 { self.white | self.black }
}

pub type Sig = Vec<f32>; // [2][36][36]

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ThemeProfile {
    pub prototypes: Vec<(char, Vec<Sig>)>,
    pub metadata: serde_json::Map<String, serde_json::Value>,
}

pub fn visual_index_to_square(index: usize, o: Orientation) -> Square {
    let (row, col) = (index / 8, index % 8);
    let (file, rank) = match o { Orientation::White => (col, 7 - row), Orientation::Black => (7 - col, row) };
    Square::new((rank * 8 + file) as u32)
}
pub fn square_to_visual_index(sq: Square, o: Orientation) -> usize {
    let (file, rank) = (sq as usize % 8, sq as usize / 8);
    match o { Orientation::White => (7 - rank) * 8 + file, Orientation::Black => rank * 8 + (7 - file) }
}
fn bb(sq: Square) -> u64 { 1u64 << (sq as u32) }

// ---------- tiền xử lý ----------

pub fn trim_dark_border_pub(img: &Img) -> Img {
    trim_dark_border(img)
}

fn trim_dark_border(img: &Img) -> Img {
    let gray = img.gray_u8();
    let (w, h) = (img.w, img.h);
    let col: Vec<bool> = (0..w).map(|x| (0..h).map(|y| gray[y * w + x] as f64).sum::<f64>() / h as f64 > 60.0).collect();
    let row: Vec<bool> = (0..h).map(|y| (0..w).map(|x| gray[y * w + x] as f64).sum::<f64>() / w as f64 > 60.0).collect();
    let bounds = |m: &[bool]| -> Option<(usize, usize)> {
        let first = m.iter().position(|&b| b)?;
        let last = m.iter().rposition(|&b| b)?;
        Some((first, last + 1))
    };
    let (Some((l, r)), Some((t, b))) = (bounds(&col), bounds(&row)) else { return img.clone() };
    if ((r - l) as f64) < w as f64 * 0.8 || ((b - t) as f64) < h as f64 * 0.8 { return img.clone(); }
    if l == 0 && r == w && t == 0 && b == h { return img.clone(); }
    img.crop(l, t, r - l, b - t)
}

pub fn prepare_board(img: &Img) -> Result<Img, VisionError> {
    if img.w.min(img.h) < 160 {
        return rec_err("Ảnh bàn cờ quá nhỏ; mỗi chiều phải từ 160 px");
    }
    let ratio = img.w as f64 / img.h as f64;
    if !(0.82..=1.18).contains(&ratio) {
        return rec_err("Vùng chọn phải gần hình vuông và chỉ chứa bàn cờ");
    }
    Ok(resize_img(&trim_dark_border(img), BOARD_SIZE, BOARD_SIZE))
}

pub fn split_squares(board: &Img) -> Vec<Img> {
    let step = BOARD_SIZE / 8;
    (0..64).map(|i| board.crop((i % 8) * step, (i / 8) * step, step, step)).collect()
}

/// 64 chữ ký (2×36×36): tương phản cục bộ có dấu + cường độ cạnh.
pub fn extract_signatures(canonical: &Img) -> Vec<Sig> {
    let step = BOARD_SIZE / 8;
    let margin = 2.max(step / 28);
    let gray: Vec<f32> = canonical.gray_u8().iter().map(|&g| g as f32 / 255.0).collect();
    let mut out = Vec::with_capacity(64);
    for row in 0..8 {
        for col in 0..8 {
            let (y0, y1) = (row * step + margin, (row + 1) * step - margin);
            let (x0, x1) = (col * step + margin, (col + 1) * step - margin);
            let (cw, ch) = (x1 - x0, y1 - y0);
            let mut g = Vec::with_capacity(cw * ch);
            for y in y0..y1 {
                g.extend_from_slice(&gray[y * BOARD_SIZE + x0..y * BOARD_SIZE + x1]);
            }
            let blurred = gaussian_blur(&g, cw, ch, 3.0);
            let lc: Vec<f32> = g.iter().zip(&blurred).map(|(a, b)| a - b).collect();
            let signed: Vec<f32> = lc.iter().map(|v| (v * 4.0 + 0.5).clamp(0.0, 1.0)).collect();
            let strength: Vec<f32> = lc.iter().map(|v| (v.abs() * 4.0).clamp(0.0, 1.0)).collect();
            let mut sig = resize_area(&signed, cw, ch, 1, SIGNATURE_SIZE, SIGNATURE_SIZE);
            sig.extend(resize_area(&strength, cw, ch, 1, SIGNATURE_SIZE, SIGNATURE_SIZE));
            out.push(sig);
        }
    }
    out
}

fn window(sig: &Sig, dy: isize, dx: isize, out: &mut [f32]) {
    let mut i = 0;
    for c in 0..2 {
        for y in 0..INNER {
            let sy = (SHIFT_PAD as isize + dy) as usize + y;
            for x in 0..INNER {
                let sx = (SHIFT_PAD as isize + dx) as usize + x;
                out[i] = sig[c * SIGNATURE_SIZE * SIGNATURE_SIZE + sy * SIGNATURE_SIZE + sx];
                i += 1;
            }
        }
    }
}

fn inner_of(sig: &Sig) -> Vec<f32> {
    let mut v = vec![0f32; 2 * INNER * INNER];
    window(sig, 0, 0, &mut v);
    v
}

fn mse(a: &[f32], b: &[f32]) -> f32 {
    let s: f32 = a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum();
    s / a.len() as f32
}

// ---------- đặc trưng màu ----------

fn square_background_color(sq: &[[f32; 3]], size: usize) -> [f32; 3] {
    let corner = 4.max((size as f64 * 0.18).round() as usize);
    let inset = 2.max((size as f64 * 0.05).round() as usize);
    let patches = [
        (inset, corner, inset, corner),
        (inset, corner, size - corner, size - inset),
        (size - corner, size - inset, inset, corner),
        (size - corner, size - inset, size - corner, size - inset),
    ];
    let mut cols = [[0f32; 3]; 4];
    for (pi, (y0, y1, x0, x1)) in patches.iter().enumerate() {
        for c in 0..3 {
            let v: Vec<f32> = (*y0..*y1).flat_map(|y| (*x0..*x1).map(move |x| (y, x))).map(|(y, x)| sq[y * size + x][c]).collect();
            cols[pi][c] = median(&v);
        }
    }
    let mut out = [0f32; 3];
    for c in 0..3 {
        out[c] = median(&cols.iter().map(|k| k[c]).collect::<Vec<_>>());
    }
    out
}

fn norm3(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

pub fn extract_board_color_features(canonical: &Img, sigs: &[Sig]) -> (Vec<f32>, Vec<[f32; 3]>) {
    let lab: Vec<[f32; 3]> = canonical.px.iter().map(|&p| rgb_to_lab_cv8(p)).collect();
    let step = BOARD_SIZE / 8;
    let margin = 6.max(step / 6);
    let s2 = SIGNATURE_SIZE * SIGNATURE_SIZE;
    let mut occ = vec![0f32; 64];
    let mut fills = vec![[0f32; 3]; 64];
    for idx in 0..64 {
        let (row, col) = (idx / 8, idx % 8);
        let mut sq = Vec::with_capacity(step * step);
        for y in 0..step {
            for x in 0..step {
                sq.push(lab[(row * step + y) * BOARD_SIZE + col * step + x]);
            }
        }
        let bg = square_background_color(&sq, step);
        let diff: Vec<f32> = sq.iter().map(|p| norm3(*p, bg)).collect();
        let inner: Vec<f32> = (margin..step - margin).flat_map(|y| (margin..step - margin).map(move |x| (y, x))).map(|(y, x)| diff[y * step + x]).collect();
        let edge_energy = sigs[idx][s2..].iter().sum::<f32>() / s2 as f32;
        occ[idx] = percentile(&inner, 80.0) * 0.02 + edge_energy * 2.5;

        // sq[2:-2, 2:-2] → 36×36
        let n = step - 4;
        let mut flat = Vec::with_capacity(n * n * 3);
        for y in 2..step - 2 {
            for x in 2..step - 2 {
                flat.extend_from_slice(&sq[y * step + x]);
            }
        }
        let r = resize_area(&flat, n, n, 3, SIGNATURE_SIZE, SIGNATURE_SIZE);
        let sq36: Vec<[f32; 3]> = r.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        let bg_diff: Vec<f32> = sq36.iter().map(|p| norm3(*p, bg)).collect();
        let mut edge: Vec<f32> = sigs[idx][s2..].to_vec();
        let ss = SIGNATURE_SIZE;
        for y in 0..ss {
            for x in 0..ss {
                if y < 4 || y >= ss - 4 || x < 4 || x >= ss - 4 {
                    edge[y * ss + x] = 0.0;
                }
            }
        }
        let core: Vec<f32> = (4..ss - 4).flat_map(|y| (4..ss - 4).map(move |x| (y, x))).map(|(y, x)| edge[y * ss + x]).collect();
        let thr = 0.14f32.max(percentile(&core, 82.0) * 0.55);
        let mut inside = vec![false; s2];
        for y in 0..ss {
            let row: Vec<bool> = (0..ss).map(|x| edge[y * ss + x] >= thr).collect();
            let cnt = row.iter().filter(|&&b| b).count();
            let first = row.iter().position(|&b| b).unwrap_or(0);
            let last = ss - 1 - row.iter().rev().position(|&b| b).unwrap_or(0);
            if cnt >= 2 && last as isize - first as isize >= 5 {
                for x in 0..ss {
                    if x as isize > first as isize + 1 && (x as isize) < last as isize - 1 {
                        inside[y * ss + x] = true;
                    }
                }
            }
        }
        let count = inside.iter().filter(|&&b| b).count();
        let pts: Vec<[f32; 3]> = if count >= 12 {
            let cand: Vec<([f32; 3], f32)> = (0..s2).filter(|&i| inside[i]).map(|i| (sq36[i], bg_diff[i])).collect();
            let cd: Vec<f32> = cand.iter().map(|c| c.1).collect();
            if median(&cd) > 25.0 && cd.iter().filter(|&&d| d > 10.0).count() >= 10 {
                cand.into_iter().filter(|c| c.1 > 10.0).map(|c| c.0).collect()
            } else {
                cand.into_iter().map(|c| c.0).collect()
            }
        } else {
            (10..26).flat_map(|y| (10..26).map(move |x| (y, x))).map(|(y, x)| sq36[y * ss + x]).collect()
        };
        let mut order: Vec<usize> = (0..pts.len()).collect();
        order.sort_by(|&a, &b| pts[a][0].partial_cmp(&pts[b][0]).unwrap_or(std::cmp::Ordering::Equal));
        let lo = (order.len() as f64 * 0.45) as usize;
        let hi = (lo + 1).max((order.len() as f64 * 0.78) as usize).min(order.len());
        let sel = &order[lo.min(hi.saturating_sub(1))..hi];
        let mut m = [0f32; 3];
        for &i in sel {
            for c in 0..3 { m[c] += pts[i][c]; }
        }
        for c in 0..3 { m[c] /= sel.len().max(1) as f32; }
        fills[idx] = m;
    }
    (occ, fills)
}

/// Gom các ô có quân thành hai phe sáng/tối trong không gian Lab. Trả (nhãn 'w'|'b', độ tin cậy) theo chỉ số thị giác.
pub fn classify_two_army_colors(fills: &[[f32; 3]], occupied: &[usize]) -> BTreeMap<usize, (char, f64)> {
    let mut out = BTreeMap::new();
    if occupied.len() < 2 { return out; }
    let pts: Vec<[f32; 3]> = occupied.iter().map(|&i| fills[i]).collect();
    let argmin = pts.iter().enumerate().min_by(|a, b| a.1[0].partial_cmp(&b.1[0]).unwrap()).unwrap().0;
    let argmax = pts.iter().enumerate().max_by(|a, b| a.1[0].partial_cmp(&b.1[0]).unwrap()).unwrap().0;
    let (mut cd, mut cl) = (pts[argmin], pts[argmax]);
    for _ in 0..8 {
        let dark: Vec<bool> = pts.iter().map(|p| norm3(*p, cd) <= norm3(*p, cl)).collect();
        let mean = |sel: bool| -> Option<[f32; 3]> {
            let v: Vec<_> = pts.iter().zip(&dark).filter(|(_, &d)| d == sel).map(|(p, _)| *p).collect();
            if v.is_empty() { return None; }
            let mut m = [0f32; 3];
            for p in &v { for c in 0..3 { m[c] += p[c]; } }
            Some([m[0] / v.len() as f32, m[1] / v.len() as f32, m[2] / v.len() as f32])
        };
        if let Some(m) = mean(true) { cd = m; }
        if let Some(m) = mean(false) { cl = m; }
    }
    if cd[0] > cl[0] { std::mem::swap(&mut cd, &mut cl); }
    let l_sep = cl[0] - cd[0];
    if l_sep < 38.0 { return out; }
    let sep_factor = ((l_sep - 32.0) / 40.0).clamp(0.0, 1.0) as f64;
    for &i in occupied {
        let (dw, db) = (norm3(fills[i], cl) as f64, norm3(fills[i], cd) as f64);
        let label = if dw <= db { 'w' } else { 'b' };
        let margin = (db - dw).abs() / (dw.max(db) + 1e-6);
        out.insert(i, (label, ((0.35 + 0.65 * margin) * sep_factor).clamp(0.0, 1.0)));
    }
    out
}

pub fn foreground_piece_color(sq: &Img) -> (char, f64) {
    let gray: Vec<f32> = sq.gray_u8().iter().map(|&g| g as f32).collect();
    let n = sq.w;
    let margin = 4.max(n / 5);
    let mut border = vec![];
    for y in 0..n {
        for x in 0..n {
            if y < margin || y >= n - margin || x < margin || x >= n - margin {
                border.push(gray[y * n + x]);
            }
        }
    }
    let bg = median(&border);
    let center: Vec<f32> = (margin..n - margin).flat_map(|y| (margin..n - margin).map(move |x| (y, x))).map(|(y, x)| gray[y * n + x] - bg).collect();
    let peak = percentile(&center, 97.0);
    let label = if peak > 8.0 { 'w' } else { 'b' };
    (label, (((peak - 8.0).abs() / 8.0) as f64).clamp(0.0, 1.0))
}

/// Cache theo từng khung hình.
pub struct Frame {
    pub canonical: Img,
    pub squares: Vec<Img>,
    pub sigs: Vec<Sig>,
}
impl Frame {
    pub fn new(image: &Img) -> Result<Self, VisionError> {
        let canonical = prepare_board(image)?;
        let squares = split_squares(&canonical);
        let sigs = extract_signatures(&canonical);
        Ok(Frame { canonical, squares, sigs })
    }
}

pub struct TemplateRecognizer {
    path: PathBuf,
    prototypes: Vec<(char, Vec<Sig>)>,
    visual_samples: Option<Vec<Sig>>,
    orientation: Orientation,
    metadata: serde_json::Map<String, serde_json::Value>,
    theme_bank: Vec<ThemeProfile>,
}

#[derive(Serialize, Deserialize)]
struct SavedFile {
    orientation: Orientation,
    metadata: serde_json::Map<String, serde_json::Value>,
    prototypes: Vec<(char, Vec<Sig>)>,
    visual_samples: Option<Vec<Sig>>,
    theme_bank: Vec<ThemeProfile>,
}

impl TemplateRecognizer {
    pub fn new(path: &Path) -> Result<Self, VisionError> {
        let mut r = Self {
            path: path.to_path_buf(),
            prototypes: vec![],
            visual_samples: None,
            orientation: Orientation::White,
            metadata: Default::default(),
            theme_bank: vec![],
        };
        if path.exists() {
            r.load()?;
        }
        Ok(r)
    }
    pub fn calibrated(&self) -> bool { !self.prototypes.is_empty() }
    pub fn orientation(&self) -> Orientation { self.orientation }
    pub fn metadata(&self) -> serde_json::Map<String, serde_json::Value> { self.metadata.clone() }
    pub fn theme_count(&self) -> usize { self.theme_bank.len() }
    fn has_label(&self, l: char) -> bool { self.prototypes.iter().any(|(k, _)| *k == l) }

    /// Khoảng cách nhỏ nhất theo từng (ô, mẫu) có dò dịch ±3 px hai giai đoạn. Trả (nhãn lớp, lớp của từng mẫu, ma trận 64×N).
    fn prototype_distances(&self, sigs: &[Sig]) -> (Vec<char>, Vec<usize>, Vec<Vec<f32>>) {
        let labels: Vec<char> = self.prototypes.iter().map(|(l, _)| *l).collect();
        let mut class_of = vec![];
        let mut inner = vec![];
        for (ci, (_, samples)) in self.prototypes.iter().enumerate() {
            for s in samples {
                class_of.push(ci);
                inner.push(inner_of(s));
            }
        }
        let n = inner.len();
        let coarse: Vec<(isize, isize)> = [-2isize, 0, 2].iter().flat_map(|&dy| [-2isize, 0, 2].iter().map(move |&dx| (dy, dx))).filter(|&(dy, dx)| !(dy == 0 && dx == 0)).collect();
        let fine: [(isize, isize); 8] = [(-1, -1), (-1, 0), (-1, 1), (0, -1), (0, 1), (1, -1), (1, 0), (1, 1)];
        let mut buf = vec![0f32; 2 * INNER * INNER];
        let mut result = Vec::with_capacity(64);
        for sig in sigs.iter().take(64) {
            window(sig, 0, 0, &mut buf);
            let mut min_d: Vec<f32> = inner.iter().map(|p| mse(&buf, p)).collect();
            let best0 = min_d.iter().cloned().fold(f32::INFINITY, f32::min);
            if best0 > 0.008 {
                // giai đoạn thô
                let mut best_shift = (0isize, 0isize);
                let mut best_val = best0;
                for &(dy, dx) in &coarse {
                    window(sig, dy, dx, &mut buf);
                    let mut shift_min = f32::INFINITY;
                    for (j, p) in inner.iter().enumerate() {
                        let d = mse(&buf, p);
                        if d < min_d[j] { min_d[j] = d; }
                        shift_min = shift_min.min(d);
                    }
                    if shift_min < best_val {
                        best_val = shift_min;
                        best_shift = (dy, dx);
                    }
                }
                // giai đoạn tinh quanh dịch thô tốt nhất
                for &(oy, ox) in &fine {
                    let sy = (best_shift.0 + oy).clamp(-(SHIFT_PAD as isize), SHIFT_PAD as isize);
                    let sx = (best_shift.1 + ox).clamp(-(SHIFT_PAD as isize), SHIFT_PAD as isize);
                    window(sig, sy, sx, &mut buf);
                    for (j, p) in inner.iter().enumerate() {
                        let d = mse(&buf, p);
                        if d < min_d[j] { min_d[j] = d; }
                    }
                }
            }
            debug_assert_eq!(min_d.len(), n);
            result.push(min_d);
        }
        (labels, class_of, result)
    }

    fn class_min(&self, class_of: &[usize], row: &[f32], ci: usize) -> f32 {
        row.iter().zip(class_of).filter(|(_, &c)| c == ci).map(|(d, _)| *d).fold(f32::INFINITY, f32::min)
    }

    pub fn recognize_frame(&self, f: &Frame) -> Result<BoardRecognition, VisionError> {
        if !self.calibrated() { return rec_err("Chưa hiệu chỉnh bộ nhận diện"); }
        let (labels, class_of, dists) = self.prototype_distances(&f.sigs);
        let nc = labels.len();
        let mut out_labels = Vec::with_capacity(64);
        let mut confs = Vec::with_capacity(64);
        for row in &dists {
            let cd: Vec<f32> = (0..nc).map(|ci| self.class_min(&class_of, row, ci)).collect();
            let mut order: Vec<usize> = (0..nc).collect();
            order.sort_by(|&a, &b| cd[a].partial_cmp(&cd[b]).unwrap_or(std::cmp::Ordering::Equal));
            let best = cd[order[0]];
            let second = if nc > 1 { cd[order[1]] } else { best + 1.0 };
            let margin = ((second - best) / (second + 1e-8)).max(0.0);
            let absolute = 1.0 / (1.0 + best * 12.0);
            confs.push((0.7 * margin + 0.3 * absolute).clamp(0.0, 1.0) as f64);
            out_labels.push(labels[order[0]]);
        }
        let mean = confs.iter().sum::<f64>() / 64.0;
        Ok(BoardRecognition {
            board_fen: self.labels_to_board_fen(&out_labels),
            confidence: mean,
            orientation: self.orientation.as_str().into(),
            labels: out_labels,
            square_confidences: confs,
        })
    }
    pub fn recognize(&self, image: &Img) -> Result<BoardRecognition, VisionError> {
        self.recognize_frame(&Frame::new(image)?)
    }

    pub fn recognize_occupancy_frame(&self, f: &Frame) -> Result<OccupancyRecognition, VisionError> {
        if !self.calibrated() || !self.has_label(EMPTY_LABEL) { return rec_err("Chưa có đủ mẫu ô trống để theo dõi bàn cờ"); }
        if !self.prototypes.iter().any(|(l, _)| *l != EMPTY_LABEL) { return rec_err("Chưa có mẫu quân cờ để theo dõi bàn cờ"); }
        let (labels, class_of, dists) = self.prototype_distances(&f.sigs);
        let empty_ci = labels.iter().position(|&l| l == EMPTY_LABEL).unwrap();
        let mut occupied = 0u64;
        let mut confs = vec![];
        for (vi, row) in dists.iter().enumerate() {
            let e = self.class_min(&class_of, row, empty_ci);
            let o = row.iter().zip(&class_of).filter(|(_, &c)| c != empty_ci).map(|(d, _)| *d).fold(f32::INFINITY, f32::min);
            confs.push(((e - o).abs() / e.max(o).max(1e-8)).clamp(0.0, 1.0) as f64);
            if o < e { occupied |= bb(visual_index_to_square(vi, self.orientation)); }
        }
        Ok(OccupancyRecognition { occupied, confidence: confs.iter().sum::<f64>() / 64.0, orientation: self.orientation, square_confidences: confs })
    }
    pub fn recognize_occupancy(&self, image: &Img) -> Result<OccupancyRecognition, VisionError> {
        self.recognize_occupancy_frame(&Frame::new(image)?)
    }

    pub fn recognize_piece_colors_frame(&self, f: &Frame) -> Result<PieceColorRecognition, VisionError> {
        if !self.calibrated() || !self.has_label(EMPTY_LABEL) { return rec_err("Chưa có đủ mẫu để nhận diện màu quân"); }
        let has_w = self.prototypes.iter().any(|(l, _)| l.is_ascii_uppercase());
        let has_b = self.prototypes.iter().any(|(l, _)| l.is_ascii_lowercase());
        if !has_w || !has_b { return rec_err("Hiệu chỉnh phải có mẫu quân của cả hai bên"); }
        let occ = self.recognize_occupancy_frame(f)?;
        let (labels, class_of, dists) = self.prototype_distances(&f.sigs);
        let (_, fills) = extract_board_color_features(&f.canonical, &f.sigs);
        let occ_visual: Vec<usize> = (0..64).filter(|&v| occ.occupied & bb(visual_index_to_square(v, self.orientation)) != 0).collect();
        let army = classify_two_army_colors(&fills, &occ_visual);
        let (mut white, mut black) = (0u64, 0u64);
        let mut out_labels = vec![];
        let mut confs = vec![];
        for vi in 0..64 {
            let sq = visual_index_to_square(vi, self.orientation);
            if occ.occupied & bb(sq) == 0 {
                out_labels.push('.');
                confs.push(occ.square_confidences[vi]);
                continue;
            }
            let (raw_label, raw_conf) = army.get(&vi).copied().unwrap_or_else(|| foreground_piece_color(&f.squares[vi]));
            let side_min = |upper: bool| -> f32 {
                dists[vi].iter().zip(&class_of).filter(|(_, &c)| labels[c] != EMPTY_LABEL && labels[c].is_ascii_uppercase() == upper).map(|(d, _)| *d).fold(f32::INFINITY, f32::min)
            };
            let (wd, bd) = (side_min(true), side_min(false));
            let (best, second, mut lab) = if wd <= bd { (wd, bd, 'w') } else { (bd, wd, 'b') };
            let margin = ((second - best) / (second + 1e-8)).max(0.0);
            let proto_conf = (0.7 * margin + 0.3 * (1.0 / (1.0 + best * 12.0))).clamp(0.0, 1.0) as f64;
            let conf = if raw_conf >= 0.50 { lab = raw_label; raw_conf } else { proto_conf };
            out_labels.push(lab);
            confs.push(conf);
            if lab == 'w' { white |= bb(sq) } else { black |= bb(sq) }
        }
        Ok(PieceColorRecognition { white, black, confidence: confs.iter().sum::<f64>() / 64.0, orientation: self.orientation, labels: out_labels, square_confidences: confs })
    }
    pub fn recognize_piece_colors(&self, image: &Img) -> Result<PieceColorRecognition, VisionError> {
        self.recognize_piece_colors_frame(&Frame::new(image)?)
    }

    pub fn infer_orientation_from_position(image: &Img, board: &Chess) -> Option<Orientation> {
        let pieces: Vec<(Square, shakmaty::Piece)> = board.board().clone().into_iter().collect();
        if pieces.len() < 6 { return None; }
        let f = Frame::new(image).ok()?;
        let (_, fills) = extract_board_color_features(&f.canonical, &f.sigs);
        let mut scores: Vec<(Orientation, usize, usize)> = vec![];
        for o in [Orientation::White, Orientation::Black] {
            let occ_vis: Vec<usize> = pieces.iter().map(|(sq, _)| square_to_visual_index(*sq, o)).collect();
            let army = classify_two_army_colors(&fills, &occ_vis);
            let (mut matches, mut confident) = (0, 0);
            for (sq, piece) in &pieces {
                let vi = square_to_visual_index(*sq, o);
                let (label, conf) = army.get(&vi).copied().unwrap_or_else(|| foreground_piece_color(&f.squares[vi]));
                if conf < 0.50 { continue; }
                confident += 1;
                if label == if piece.color == Color::White { 'w' } else { 'b' } { matches += 1; }
            }
            scores.push((o, matches, confident));
        }
        scores.sort_by(|a, b| (b.1, b.2).cmp(&(a.1, a.2)));
        let (best_o, best_m, best_c) = scores[0];
        let second_m = scores[1].1;
        let min_conf = 6.max(pieces.len() / 2);
        let min_margin = 4.max(pieces.len() / 5);
        if best_c < min_conf || (best_m as f64 / best_c as f64) < 0.80 || best_m - second_m < min_margin { return None; }
        Some(best_o)
    }

    pub fn calibrate(&mut self, image: &Img, fen: &str, orientation: Orientation) -> Result<serde_json::Value, VisionError> {
        let board = parse_fen(fen).map_err(|e| VisionError::Calibration(format!("FEN hiệu chỉnh không hợp lệ: {e}")))?;
        let frame = Frame::new(image).map_err(|e| VisionError::Calibration(e.to_string()))?;
        let requested = orientation;
        let orientation = Self::infer_orientation_from_position(image, &board).unwrap_or(orientation);
        let mut samples: Vec<(char, Vec<Sig>)> = PIECE_LABELS.iter().chain(std::iter::once(&EMPTY_LABEL)).map(|&l| (l, vec![])).collect();
        let mut visual: Vec<Sig> = vec![];
        for vi in 0..64 {
            let sq = visual_index_to_square(vi, orientation);
            let label = board.board().piece_at(sq).map(|p| p.char()).unwrap_or(EMPTY_LABEL);
            samples.iter_mut().find(|(l, _)| *l == label).unwrap().1.push(frame.sigs[vi].clone());
            visual.push(frame.sigs[vi].clone());
        }
        let missing: Vec<String> = PIECE_LABELS.iter().filter(|l| samples.iter().find(|(k, _)| k == *l).unwrap().1.is_empty()).map(|c| c.to_string()).collect();
        if samples.iter().find(|(l, _)| *l == EMPTY_LABEL).unwrap().1.is_empty() {
            return Err(VisionError::Calibration("Vị trí hiệu chỉnh phải có ít nhất một ô trống".into()));
        }
        let prototypes: Vec<(char, Vec<Sig>)> = samples.into_iter().filter(|(_, v)| !v.is_empty()).collect();
        let classes: Vec<String> = { let mut c: Vec<String> = prototypes.iter().map(|(l, _)| l.to_string()).collect(); c.sort(); c };
        let mut metadata = serde_json::Map::new();
        metadata.insert("fen".into(), fen.into());
        metadata.insert("orientation".into(), orientation.as_str().into());
        metadata.insert("requested_orientation".into(), requested.as_str().into());
        metadata.insert("orientation_corrected".into(), (orientation != requested).into());
        metadata.insert("image_width".into(), image.w.into());
        metadata.insert("image_height".into(), image.h.into());
        metadata.insert("classes".into(), classes.into());
        metadata.insert("missing_classes".into(), missing.clone().into());

        let prev = (std::mem::replace(&mut self.prototypes, prototypes.clone()), self.visual_samples.replace(visual), self.orientation, std::mem::replace(&mut self.metadata, metadata.clone()));
        self.orientation = orientation;
        let restore = |s: &mut Self, p: (Vec<(char, Vec<Sig>)>, Option<Vec<Sig>>, Orientation, serde_json::Map<String, serde_json::Value>)| {
            s.prototypes = p.0; s.visual_samples = p.1; s.orientation = p.2; s.metadata = p.3;
        };
        let check = match self.recognize_frame(&frame) {
            Ok(c) => c,
            Err(e) => { restore(self, prev); return Err(VisionError::Calibration(e.to_string())); }
        };
        if check.board_fen != board_fen(board.board()) {
            restore(self, prev);
            return Err(VisionError::Calibration("Hiệu chỉnh tự kiểm tra thất bại: FEN không khớp hình bàn cờ hoặc vùng chọn chưa bao trọn bàn cờ. Hãy nhập FEN của đúng vị trí đang hiển thị rồi chọn đủ bốn cạnh.".into()));
        }
        let occ = match self.recognize_occupancy_frame(&frame) {
            Ok(o) => o,
            Err(_) => { restore(self, prev); return Err(VisionError::Calibration("Không thể kiểm tra độc lập vị trí quân. Hãy chọn đủ bàn cờ và thử lại.".into())); }
        };
        let mismatch = occ.occupied ^ board.board().occupied().0;
        if mismatch != 0 {
            restore(self, prev);
            return Err(VisionError::Calibration(format!("FEN không khớp hình bàn cờ: lệch {} ô có quân. Hãy nhập FEN của đúng vị trí đang hiển thị rồi hiệu chỉnh lại.", mismatch.count_ones())));
        }
        if missing.is_empty() && self.has_label(EMPTY_LABEL) {
            self.upsert_theme_bank(prototypes, &metadata);
        }
        let _ = self.save();
        let mut meta = self.metadata.clone();
        meta.insert("confidence".into(), check.confidence.into());
        meta.insert("board_fen".into(), check.board_fen.into());
        Ok(serde_json::Value::Object(meta))
    }

    fn upsert_theme_bank(&mut self, prototypes: Vec<(char, Vec<Sig>)>, metadata: &serde_json::Map<String, serde_json::Value>) {
        let probe = ['P', 'p', 'K', 'k', EMPTY_LABEL];
        let mean_vec = |p: &[(char, Vec<Sig>)]| -> Option<Vec<f32>> {
            let mut v = vec![];
            for l in probe {
                let (_, s) = p.iter().find(|(k, _)| *k == l)?;
                let mut m = vec![0f32; SIG_LEN];
                for sig in s { for (a, b) in m.iter_mut().zip(sig) { *a += b; } }
                m.iter_mut().for_each(|a| *a /= s.len() as f32);
                v.extend(m);
            }
            Some(v)
        };
        let Some(new_vec) = mean_vec(&prototypes) else { return };
        let mut kept: Vec<ThemeProfile> = vec![];
        for e in std::mem::take(&mut self.theme_bank) {
            if let Some(ev) = mean_vec(&e.prototypes) {
                if mse(&ev, &new_vec) < 0.006 { continue; }
            }
            kept.push(e);
        }
        let meta: serde_json::Map<_, _> = metadata.iter().filter(|(k, _)| ["image_width", "image_height", "classes"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        kept.push(ThemeProfile { prototypes, metadata: meta });
        let start = kept.len().saturating_sub(MAX_THEME_BANK_SIZE);
        self.theme_bank = kept.split_off(start);
    }

    /// Chuyển sang giao diện đã học trước đó nếu khớp tốt hơn.
    pub fn select_best_theme(&mut self, image: &Img) -> bool {
        if self.theme_bank.is_empty() { return false; }
        let Ok(frame) = Frame::new(image) else { return false };
        let saved = self.prototypes.clone();
        let evaluate = |s: &Self| -> (bool, f64, f64) {
            if !s.has_label(EMPTY_LABEL) { return (false, 0.0, 0.0); }
            let (Ok(rec), Ok(occ)) = (s.recognize_frame(&frame), s.recognize_occupancy_frame(&frame)) else { return (false, 0.0, 0.0) };
            let Ok(b) = parse_placement(&rec.board_fen) else { return (false, 0.0, 0.0) };
            let back = 0xFF00_0000_0000_00FFu64;
            let valid = b.kings().intersect(b.white()).count() == 1 && b.kings().intersect(b.black()).count() == 1
                && b.pawns().intersect(b.white()).count() <= 8 && b.pawns().intersect(b.black()).count() <= 8
                && b.pawns().0 & back == 0 && b.occupied().count() <= 32
                && occ.confidence >= 0.72 && b.occupied().0 == occ.occupied;
            (valid, 0.7 * rec.confidence + 0.3 * occ.confidence, rec.confidence)
        };
        let (cur_valid, cur_score, cur_conf) = evaluate(self);
        if cur_valid && cur_conf >= 0.86 { return false; }
        let mut best: Option<usize> = None;
        let mut best_score = if cur_valid { cur_score } else { 0.0 };
        let mut best_conf = if cur_valid { cur_conf } else { 0.0 };
        for i in (0..self.theme_bank.len()).rev() {
            self.prototypes = self.theme_bank[i].prototypes.clone();
            let (v, sc, cf) = evaluate(self);
            if !v || cf < 0.80 { continue; }
            if sc > best_score + if cur_valid { 0.04 } else { 0.0 } { best = Some(i); best_score = sc; best_conf = cf; }
        }
        match best {
            Some(i) if best_conf >= 0.80 => {
                self.prototypes = self.theme_bank[i].prototypes.clone();
                self.metadata.insert("orientation".into(), self.orientation.as_str().into());
                let _ = self.save();
                true
            }
            _ => { self.prototypes = saved; false }
        }
    }

    pub fn set_orientation(&mut self, o: Orientation) -> serde_json::Map<String, serde_json::Value> {
        if o != self.orientation {
            self.orientation = o;
            self.metadata.insert("orientation".into(), o.as_str().into());
            if self.calibrated() { let _ = self.save(); }
        }
        self.metadata()
    }

    /// Thêm lại vua bị che bởi ô tô sáng chiếu tướng, dựa vào bitboard ô có quân + màu quân (độc lập với glow).
    pub fn repair_checked_king_board_fen(&self, image: &Img, board_fen_str: &str, occupied: u64, white: u64, black: u64) -> String {
        if !self.calibrated() { return board_fen_str.into(); }
        let Ok(mut board) = parse_placement(board_fen_str) else { return board_fen_str.into() };
        let kings = |c: Color| board.kings().intersect(board.by_color(c)).count();
        if kings(Color::White) == 1 && kings(Color::Black) == 1 { return board_fen_str.into(); }
        let Ok(frame) = Frame::new(image) else { return board_fen_str.into() };
        let (labels, class_of, dists) = self.prototype_distances(&frame.sigs);
        for (side, label, army) in [(Color::White, 'K', white), (Color::Black, 'k', black)] {
            if board.kings().intersect(board.by_color(side)).count() != 0 { continue; }
            let Some(ci) = labels.iter().position(|&l| l == label) else { continue };
            let mut cands: Vec<(f32, u32)> = vec![];
            for vi in 0..64 {
                let sq = visual_index_to_square(vi, self.orientation);
                if occupied & bb(sq) == 0 { continue; }
                let existing = board.piece_at(sq);
                if matches!(existing, Some(p) if p.role == Role::King) { continue; }
                if !(army & bb(sq) != 0 || matches!(existing, Some(p) if p.color == side) || existing.is_none()) { continue; }
                cands.push((self.class_min(&class_of, &dists[vi], ci), sq as u32));
            }
            if let Some((_, sq)) = cands.into_iter().min_by(|a, b| a.partial_cmp(b).unwrap()) {
                board.set_piece_at(Square::new(sq), shakmaty::Piece { color: side, role: Role::King });
            }
        }
        let _ = Bitboard::EMPTY;
        crate::chessx::board_fen(&board)
    }

    fn labels_to_board_fen(&self, visual: &[char]) -> String {
        let mut squares: [Option<char>; 64] = [None; 64];
        for (i, &l) in visual.iter().enumerate() {
            if l != EMPTY_LABEL { squares[visual_index_to_square(i, self.orientation) as usize] = Some(l); }
        }
        let mut ranks = vec![];
        for rank in (0..8).rev() {
            let (mut empty, mut enc) = (0, String::new());
            for file in 0..8 {
                match squares[rank * 8 + file] {
                    None => empty += 1,
                    Some(c) => { if empty > 0 { enc.push_str(&empty.to_string()); empty = 0; } enc.push(c); }
                }
            }
            if empty > 0 { enc.push_str(&empty.to_string()); }
            ranks.push(enc);
        }
        ranks.join("/")
    }

    pub fn save(&self) -> std::io::Result<()> {
        if self.prototypes.is_empty() { return Ok(()); }
        if let Some(p) = self.path.parent() { std::fs::create_dir_all(p)?; }
        let data = SavedFile {
            orientation: self.orientation,
            metadata: self.metadata.clone(),
            prototypes: self.prototypes.clone(),
            visual_samples: self.visual_samples.clone(),
            theme_bank: self.theme_bank.iter().rev().take(MAX_THEME_BANK_SIZE).rev().cloned().collect(),
        };
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(&data).map_err(std::io::Error::other)?)?;
        std::fs::rename(&tmp, &self.path)
    }

    pub fn load(&mut self) -> Result<(), VisionError> {
        let err = |e: String| VisionError::Calibration(format!("Không đọc được file hiệu chỉnh {}: {e}", self.path.display()));
        let bytes = std::fs::read(&self.path).map_err(|e| err(e.to_string()))?;
        let d: SavedFile = serde_json::from_slice(&bytes).map_err(|e| err(e.to_string()))?;
        self.orientation = d.orientation;
        self.metadata = d.metadata;
        self.prototypes = d.prototypes;
        self.visual_samples = d.visual_samples;
        self.theme_bank = d.theme_bank;
        if !self.prototypes.is_empty() && self.theme_bank.is_empty() {
            let (p, m) = (self.prototypes.clone(), self.metadata.clone());
            self.upsert_theme_bank(p, &m);
        }
        Ok(())
    }
}
