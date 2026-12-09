//! Nhận diện bàn cờ từ ảnh chụp/màn hình — thuần Rust bằng crate `image` (thay OpenCV).
//!
//! Gồm: định vị vùng bàn cờ (integral-image scoring), nhận diện ô có quân (Otsu trên điểm
//! khác-màu-nền), nhận diện loại quân bằng template matching (glyph từ seguisym.ttf +
//! template học được từ calibration), phát hiện 2 ô tô sáng nước cuối, lọc khung hình ổn định.

use image::{DynamicImage, GenericImageView, RgbImage};
use serde::{Deserialize, Serialize};
use shakmaty::Square;
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoardRegion {
    pub x: u32,
    pub y: u32,
    pub size: u32,
}

#[derive(Debug, Clone)]
pub struct Recognition {
    pub board_fen: String, // chỉ phần bố trí quân
    pub occupied: u64,     // bit theo ô cờ A1=bit0
    pub labels: [char; 64],
    pub confidence: f64,
    pub highlighted: Option<(Square, Square)>,
}

impl Recognition {
    pub fn occupied_from_labels(&self) -> u64 {
        let mut occ = 0u64;
        for (i, c) in self.labels.iter().enumerate() {
            if *c != '.' {
                occ |= 1u64 << i;
            }
        }
        occ
    }
}

// ---------------------------------------------------------------- glyph templates

#[derive(Deserialize)]
struct GlyphFile {
    templates: HashMap<String, Vec<f32>>,
}

static GLYPHS: OnceLock<HashMap<char, Vec<f32>>> = OnceLock::new();

fn glyph_templates() -> &'static HashMap<char, Vec<f32>> {
    GLYPHS.get_or_init(|| {
        let parsed: GlyphFile =
            serde_json::from_str(include_str!("../assets/glyph_templates.json")).expect("glyph templates hợp lệ");
        let mut map = HashMap::new();
        for (key, vec) in parsed.templates {
            let (color, role) = key.split_once('_').unwrap();
            let rc = role.chars().next().unwrap();
            let ch = if color == "white" { rc } else { rc.to_ascii_lowercase() };
            map.insert(ch, normalize(&vec));
        }
        map
    })
}

// ---------------------------------------------------------------- chữ ký local-contrast
// Port `_signature` / `_extract_signatures` (recognizer.py:484-512, 2184-2207):
// ảnh xám 576×576, mỗi ô lấy phần lõi 68×68, trừ ảnh Gaussian-blur (sigma 3)
// để triệt tiêu màu nền bàn cờ, còn lại 2 kênh 36×36: signed edges + edge strength.

const CANONICAL: usize = 576;
const CELL: usize = CANONICAL / 8;
const SIGNATURE_SIZE: usize = 36;
const SIGNATURE_PAD: usize = 3;
const SIGNATURE_INNER: usize = SIGNATURE_SIZE - 2 * SIGNATURE_PAD;
const SIGNATURE_DIM: usize = 2 * SIGNATURE_INNER * SIGNATURE_INNER;

fn gaussian_blur(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let radius = ((sigma * 3.0).round() as isize).max(1) as usize;
    let mut kernel = vec![0f32; radius * 2 + 1];
    let mut total = 0f32;
    for i in -(radius as isize)..=(radius as isize) {
        let v = (-(i * i) as f32 / (2.0 * sigma * sigma)).exp();
        kernel[(i + radius as isize) as usize] = v;
        total += v;
    }
    for k in &mut kernel {
        *k /= total;
    }
    let mut tmp = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0f32;
            for (ki, k) in kernel.iter().enumerate() {
                let sx = (x as isize + ki as isize - radius as isize).clamp(0, w as isize - 1) as usize;
                acc += src[y * w + sx] * k;
            }
            tmp[y * w + x] = acc;
        }
    }
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0f32;
            for (ki, k) in kernel.iter().enumerate() {
                let sy = (y as isize + ki as isize - radius as isize).clamp(0, h as isize - 1) as usize;
                acc += tmp[sy * w + x] * k;
            }
            out[y * w + x] = acc;
        }
    }
    out
}

/// Trung bình vùng (resize INTER_AREA xấp xỉ) từ ảnh nguồn sang lưới out_w×out_h.
fn resize_area(
    src: &[f32],
    src_w: usize,
    x0: usize,
    y0: usize,
    sw: usize,
    sh: usize,
    out_w: usize,
    out_h: usize,
) -> Vec<f32> {
    let mut out = vec![0f32; out_w * out_h];
    for oy in 0..out_h {
        let sy0 = y0 + oy * sh / out_h;
        let sy1 = (y0 + (oy + 1) * sh / out_h).max(sy0 + 1);
        for ox in 0..out_w {
            let sx0 = x0 + ox * sw / out_w;
            let sx1 = (x0 + (ox + 1) * sw / out_w).max(sx0 + 1);
            let mut acc = 0f32;
            let mut cnt = 0usize;
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    acc += src[sy * src_w + sx];
                    cnt += 1;
                }
            }
            out[oy * out_w + ox] = acc / cnt.max(1) as f32;
        }
    }
    out
}

fn cell_signature(gray: &[f32], blurred: &[f32], vr: usize, vc: usize) -> Vec<f32> {
    let margin = 2usize;
    let x0 = vc * CELL + margin;
    let y0 = vr * CELL + margin;
    let side = CELL - margin * 2;
    let mut signed = vec![0f32; side * side];
    let mut strength = vec![0f32; side * side];
    for y in 0..side {
        for x in 0..side {
            let at = (y0 + y) * CANONICAL + x0 + x;
            let local = gray[at] - blurred[at];
            signed[y * side + x] = (local * 4.0 + 0.5).clamp(0.0, 1.0);
            strength[y * side + x] = (local.abs() * 4.0).clamp(0.0, 1.0);
        }
    }
    let s = resize_area(&signed, side, 0, 0, side, side, SIGNATURE_SIZE, SIGNATURE_SIZE);
    let e = resize_area(&strength, side, 0, 0, side, side, SIGNATURE_SIZE, SIGNATURE_SIZE);
    let mut out = vec![0f32; 2 * SIGNATURE_SIZE * SIGNATURE_SIZE];
    out[..SIGNATURE_SIZE * SIGNATURE_SIZE].copy_from_slice(&s);
    out[SIGNATURE_SIZE * SIGNATURE_SIZE..].copy_from_slice(&e);
    out
}

/// MSE trên phần lõi 30×30 của 2 kênh, cho phép dịch mẫu (dy, dx) trong ±3 px.
fn signature_distance(sig: &[f32], proto: &[f32], dy: isize, dx: isize) -> f32 {
    let plane = SIGNATURE_SIZE * SIGNATURE_SIZE;
    let mut sum = 0f32;
    for ch in 0..2 {
        let base_sig = ch * plane;
        let base_proto = ch * plane;
        for y in 0..SIGNATURE_INNER {
            let sy = (SIGNATURE_PAD as isize + y as isize + dy) as usize;
            let py = (SIGNATURE_PAD + y) * SIGNATURE_SIZE + SIGNATURE_PAD;
            let sy_row = base_sig + sy * SIGNATURE_SIZE;
            let py_row = base_proto + py;
            for x in 0..SIGNATURE_INNER {
                let sx = (SIGNATURE_PAD as isize + x as isize + dx) as usize;
                let d = sig[sy_row + sx] - proto[py_row + x];
                sum += d * d;
            }
        }
    }
    sum / SIGNATURE_DIM as f32
}

const COARSE_SHIFTS: [(isize, isize); 8] = [
    (-2, -2),
    (-2, 0),
    (-2, 2),
    (0, -2),
    (0, 2),
    (2, -2),
    (2, 0),
    (2, 2),
];

const FINE_SHIFTS: [(isize, isize); 8] = [
    (-1, -1),
    (-1, 0),
    (-1, 1),
    (0, -1),
    (0, 1),
    (1, -1),
    (1, 0),
    (1, 1),
];

/// Phân lớp một ô: trả (nhãn, khoảng cách tốt nhất, khoảng cách nhì).
fn classify_signature(
    sig: &[f32],
    prototypes: &HashMap<char, Vec<Vec<f32>>>,
) -> Option<(char, f32, f32)> {
    if prototypes.is_empty() {
        return None;
    }
    let mut classes: Vec<char> = prototypes.keys().copied().collect();
    classes.sort_unstable();
    let mut best = vec![f32::MAX; classes.len()];
    for (ci, ch) in classes.iter().enumerate() {
        for proto in &prototypes[ch] {
            let d = signature_distance(sig, proto, 0, 0);
            if d < best[ci] {
                best[ci] = d;
            }
        }
    }
    let min_zero = best.iter().cloned().fold(f32::MAX, f32::min);
    if min_zero > 0.008 {
        let mut best_coarse = (0isize, 0isize);
        let mut best_coarse_d = f32::MAX;
        for (ci, ch) in classes.iter().enumerate() {
            for proto in &prototypes[ch] {
                for (dy, dx) in COARSE_SHIFTS {
                    let d = signature_distance(sig, proto, dy, dx);
                    if d < best[ci] {
                        best[ci] = d;
                    }
                    if d < best_coarse_d {
                        best_coarse_d = d;
                        best_coarse = (dy, dx);
                    }
                }
            }
        }
        let (cy, cx) = best_coarse;
        for (ci, ch) in classes.iter().enumerate() {
            for proto in &prototypes[ch] {
                for (dy, dx) in FINE_SHIFTS {
                    let d = signature_distance(sig, proto, cy + dy, cx + dx);
                    if d < best[ci] {
                        best[ci] = d;
                    }
                }
            }
        }
    }
    let mut order: Vec<usize> = (0..classes.len()).collect();
    order.sort_by(|a, b| best[*a].partial_cmp(&best[*b]).unwrap_or(std::cmp::Ordering::Equal));
    let first = order[0];
    let second = if order.len() > 1 { best[order[1]] } else { best[first] + 1.0 };
    Some((classes[first], best[first], second))
}

pub fn normalize(v: &[f32]) -> Vec<f32> {
    let n = v.len().max(1) as f32;
    let mean = v.iter().sum::<f32>() / n;
    let mut out: Vec<f32> = v.iter().map(|x| x - mean).collect();
    let norm = out.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 1e-9 {
        for x in &mut out {
            *x /= norm;
        }
    }
    out
}

fn correlation(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

// ---------------------------------------------------------------- template bank

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibrationData {
    pub orientation_white: bool,
    pub calibrated: bool,
    /// Nhãn ('.' = ô trống) → danh sách prototype chữ ký 2×36×36.
    pub templates: HashMap<String, Vec<Vec<f32>>>,
}

#[derive(Debug, Clone)]
pub struct Recognizer {
    pub orientation_white: bool,
    pub calibrated: bool,
    prototypes: HashMap<char, Vec<Vec<f32>>>,
}

impl Default for Recognizer {
    fn default() -> Self {
        Recognizer {
            orientation_white: true,
            calibrated: false,
            prototypes: HashMap::new(),
        }
    }
}

impl Recognizer {
    pub fn load(path: &std::path::Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<CalibrationData>(&text) {
                Ok(data) => {
                    let mut prototypes: HashMap<char, Vec<Vec<f32>>> = HashMap::new();
                    for (key, samples) in data.templates {
                        if let Some(ch) = key.chars().next() {
                            let valid: Vec<Vec<f32>> = samples
                                .into_iter()
                                .filter(|s| s.len() == 2 * SIGNATURE_SIZE * SIGNATURE_SIZE)
                                .collect();
                            if !valid.is_empty() {
                                prototypes.insert(ch, valid);
                            }
                        }
                    }
                    Recognizer {
                        orientation_white: data.orientation_white,
                        calibrated: data.calibrated && !prototypes.is_empty(),
                        prototypes,
                    }
                }
                Err(_) => Recognizer::default(),
            },
            Err(_) => Recognizer::default(),
        }
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let data = CalibrationData {
            orientation_white: self.orientation_white,
            calibrated: self.calibrated,
            templates: self
                .prototypes
                .iter()
                .map(|(c, v)| (c.to_string(), v.clone()))
                .collect(),
        };
        std::fs::write(path, serde_json::to_string(&data).unwrap_or_default())
    }

    pub fn class_count(&self) -> usize {
        self.prototypes.len()
    }

    pub fn sample_count(&self) -> usize {
        self.prototypes.values().map(|v| v.len()).sum()
    }

    fn has_empty_class(&self) -> bool {
        self.prototypes.contains_key(&'.')
    }

    /// Học prototype từ ảnh bàn cờ đã biết FEN (port `TemplateRecognizer.calibrate`).
    pub fn calibrate(&mut self, board_crop: &RgbImage, fen: &str, orientation_white: bool) {
        self.orientation_white = orientation_white;
        let analysis = analyze_cells(board_crop);
        let labels = labels_from_fen(fen);
        let gray01: Vec<f32> = analysis.gray.iter().map(|v| v / 255.0).collect();
        let blurred = gaussian_blur(&gray01, CANONICAL, CANONICAL, 3.0);
        let mut prototypes: HashMap<char, Vec<Vec<f32>>> = HashMap::new();
        for idx in 0..64 {
            let ch = labels[idx];
            let (vr, vc) = visual_coords(idx, orientation_white);
            let sig = cell_signature(&gray01, &blurred, vr, vc);
            prototypes.entry(ch).or_default().push(sig);
        }
        self.prototypes = prototypes;
        self.calibrated = true;
    }

    /// Nhận diện từ crop đã đúng vùng bàn cờ.
    pub fn recognize(&self, board_crop: &RgbImage) -> Recognition {
        recognize_with(self, board_crop, self.orientation_white)
    }

    /// Nhận diện toàn ảnh: tự định vị bàn cờ rồi crop; trả kèm vùng đã tìm nếu có.
    pub fn recognize_full(&self, image: &DynamicImage) -> Option<(Recognition, BoardRegion)> {
        let region = locate_board(image)?;
        let crop = crop_region(image, &region);
        Some((self.recognize(&crop), region))
    }

    pub fn looks_like_standard_start(&self, board_crop: &RgbImage) -> bool {
        let rec = self.recognize(board_crop);
        let start_occ = {
            let mut occ = 0u64;
            for i in 0..64 {
                let rank = i / 8;
                if rank == 0 || rank == 1 || rank == 6 || rank == 7 {
                    occ |= 1u64 << i;
                }
            }
            occ
        };
        rec.occupied == start_occ
    }
}

fn labels_from_fen(fen: &str) -> [char; 64] {
    let mut out = ['.'; 64];
    let placement = fen.split(' ').next().unwrap_or("");
    let mut rank = 7i32; // hàng 8 trước
    let mut file = 0usize;
    for ch in placement.chars() {
        match ch {
            '/' => {
                rank -= 1;
                file = 0;
            }
            '1'..='8' => {
                file += ch as usize - '0' as usize;
            }
            _ => {
                if (0..8).contains(&rank) && file < 8 {
                    out[(rank as usize) * 8 + file] = ch;
                }
                file += 1;
            }
        }
    }
    out
}

fn visual_coords(square_idx: usize, orientation_white: bool) -> (usize, usize) {
    let file = square_idx % 8;
    let rank = square_idx / 8; // 0 = rank1
    if orientation_white {
        (7 - rank, file)
    } else {
        (rank, 7 - file)
    }
}

fn square_idx_from_visual(vr: usize, vc: usize, orientation_white: bool) -> usize {
    if orientation_white {
        (7 - vr) * 8 + vc
    } else {
        vr * 8 + (7 - vc)
    }
}

// ---------------------------------------------------------------- cell analysis

struct CellAnalysis {
    gray: Vec<f32>, // CANONICAL × CANONICAL, thang 0..255
    scores: [f64; 64],
    border_means: [(f64, f64, f64); 64],
    occ_threshold: f64,
}

fn to_gray(img: &RgbImage) -> Vec<f32> {
    let resized = image::imageops::resize(
        img,
        CANONICAL as u32,
        CANONICAL as u32,
        image::imageops::FilterType::Triangle,
    );
    let mut gray = vec![0f32; CANONICAL * CANONICAL];
    for y in 0..CANONICAL {
        for x in 0..CANONICAL {
            let p = resized.get_pixel(x as u32, y as u32);
            gray[y * CANONICAL + x] =
                0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
        }
    }
    gray
}

fn analyze_cells(img: &RgbImage) -> CellAnalysis {
    let resized = image::imageops::resize(
        img,
        CANONICAL as u32,
        CANONICAL as u32,
        image::imageops::FilterType::Triangle,
    );
    let gray = to_gray(img);
    let mut scores = [0f64; 64];
    let mut border_means = [(0.0, 0.0, 0.0); 64];
    for vr in 0..8 {
        for vc in 0..8 {
            let idx = vr * 8 + vc;
            let x0 = vc * CELL;
            let y0 = vr * CELL;
            // Màu nền ô: trung bình vành ngoài 6px của ô (tránh tâm ô có quân).
            let (mut sr, mut sg, mut sb, mut cnt) = (0f64, 0f64, 0f64, 0f64);
            for y in y0..y0 + CELL {
                for x in x0..x0 + CELL {
                    let edge = y - y0 < 6 || y - y0 >= CELL - 6 || x - x0 < 6 || x - x0 >= CELL - 6;
                    if edge {
                        let p = resized.get_pixel(x as u32, y as u32);
                        sr += p[0] as f64;
                        sg += p[1] as f64;
                        sb += p[2] as f64;
                        cnt += 1.0;
                    }
                }
            }
            let bg = (sr / cnt, sg / cnt, sb / cnt);
            border_means[idx] = bg;
            // Điểm có quân: tỉ lệ pixel vùng tâm khác màu nền rõ rệt.
            let (mut far, mut total) = (0f64, 0f64);
            for y in y0 + 16..y0 + CELL - 16 {
                for x in x0 + 16..x0 + CELL - 16 {
                    let p = resized.get_pixel(x as u32, y as u32);
                    let d = (((p[0] as f64 - bg.0).powi(2)
                        + (p[1] as f64 - bg.1).powi(2)
                        + (p[2] as f64 - bg.2).powi(2))
                        / 3.0)
                        .sqrt();
                    if d > 26.0 {
                        far += 1.0;
                    }
                    total += 1.0;
                }
            }
            scores[idx] = far / total;
        }
    }
    let occ_threshold = otsu_threshold(&scores);
    CellAnalysis {
        gray,
        scores,
        border_means,
        occ_threshold,
    }
}

fn otsu_threshold(scores: &[f64; 64]) -> f64 {
    // Biểu đồ 64 mức trên [0,1]
    let mut hist = [0f64; 64];
    for s in scores {
        let b = (s.clamp(0.0, 1.0) * 63.0) as usize;
        hist[b] += 1.0;
    }
    let total = 64.0;
    let mut sum = 0.0;
    for (i, h) in hist.iter().enumerate() {
        sum += i as f64 * h;
    }
    let (mut sum_b, mut w_b, mut best, mut best_t) = (0f64, 0f64, -1.0, 0.32);
    for t in 0..63 {
        w_b += hist[t];
        if w_b == 0.0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f == 0.0 {
            break;
        }
        sum_b += t as f64 * hist[t];
        let m_b = sum_b / w_b;
        let m_f = (sum - sum_b) / w_f;
        let between = w_b * w_f * (m_b - m_f) * (m_b - m_f);
        if between > best {
            best = between;
            best_t = (t as f64 + 0.5) / 63.0;
        }
    }
    // Kẹp ngưỡng vào khoảng hợp lý để tránh chọn cực đoan khi ảnh toàn trống/đầy.
    best_t.clamp(0.10, 0.55)
}

fn cell_feature(gray: &[f32], vr: usize, vc: usize) -> Vec<f32> {
    // Ô 72×72 (bỏ viền 6px) → hạ mẫu 16×16 → chuẩn hoá (dùng cho glyph mặc định).
    let x0 = vc * CELL + 6;
    let y0 = vr * CELL + 6;
    let side = CELL - 12;
    let feat = resize_area(gray, CANONICAL, x0, y0, side, side, 16, 16);
    normalize(&feat)
}

fn recognize_with(recognizer: &Recognizer, img: &RgbImage, orientation_white: bool) -> Recognition {
    let analysis = analyze_cells(img);
    let (labels, confidence) = if recognizer.calibrated && !recognizer.prototypes.is_empty() {
        recognize_calibrated(recognizer, &analysis, orientation_white)
    } else {
        recognize_glyphs(&analysis, orientation_white)
    };
    let mut occupied = 0u64;
    for (i, ch) in labels.iter().enumerate() {
        if *ch != '.' {
            occupied |= 1u64 << i;
        }
    }
    let highlighted = detect_highlight(&analysis, orientation_white);
    Recognition {
        board_fen: labels_to_board_fen(&labels),
        occupied,
        labels,
        confidence,
        highlighted,
    }
}

/// Nhận diện bằng prototype chữ ký đã học (đường chính khi đã hiệu chỉnh).
fn recognize_calibrated(
    recognizer: &Recognizer,
    analysis: &CellAnalysis,
    orientation_white: bool,
) -> ([char; 64], f64) {
    let gray01: Vec<f32> = analysis.gray.iter().map(|v| v / 255.0).collect();
    let blurred = gaussian_blur(&gray01, CANONICAL, CANONICAL, 3.0);
    let has_empty = recognizer.has_empty_class();
    let mut labels = ['.'; 64];
    let mut conf_sum = 0f64;
    for vr in 0..8 {
        for vc in 0..8 {
            let vidx = vr * 8 + vc;
            let sidx = square_idx_from_visual(vr, vc, orientation_white);
            if !has_empty && analysis.scores[vidx] <= analysis.occ_threshold {
                continue;
            }
            let sig = cell_signature(&gray01, &blurred, vr, vc);
            if let Some((ch, best, second)) = classify_signature(&sig, &recognizer.prototypes) {
                labels[sidx] = ch;
                let margin = ((second - best) / (second + 1e-8)).max(0.0) as f64;
                let absolute = 1.0 / (1.0 + best as f64 * 12.0);
                conf_sum += (0.7 * margin + 0.3 * absolute).clamp(0.0, 1.0);
            }
        }
    }
    (labels, (conf_sum / 64.0).clamp(0.0, 0.99))
}

/// Nhận diện dự phòng bằng glyph font khi chưa hiệu chỉnh.
fn recognize_glyphs(analysis: &CellAnalysis, orientation_white: bool) -> ([char; 64], f64) {
    let mut labels = ['.'; 64];
    let mut margin_sum = 0f64;
    let mut margin_cnt = 0usize;
    for vr in 0..8 {
        for vc in 0..8 {
            let vidx = vr * 8 + vc;
            let sidx = square_idx_from_visual(vr, vc, orientation_white);
            if analysis.scores[vidx] <= analysis.occ_threshold {
                continue;
            }
            let feat = cell_feature(&analysis.gray, vr, vc);
            let mut best: Option<(char, f32)> = None;
            let mut second_best = f32::MIN;
            for ch in "KQRBNPkqrbnp".chars() {
                let Some(tmpl) = glyph_templates().get(&ch) else { continue };
                let corr = correlation(&feat, tmpl);
                match best {
                    None => best = Some((ch, corr)),
                    Some((_, bc)) if corr > bc => {
                        second_best = bc;
                        best = Some((ch, corr));
                    }
                    _ => {
                        if corr > second_best {
                            second_best = corr;
                        }
                    }
                }
            }
            if let Some((ch, corr)) = best {
                labels[sidx] = ch;
                margin_sum += (corr - second_best) as f64;
                margin_cnt += 1;
            }
        }
    }
    // Confidence: độ phân tách occupancy quanh ngưỡng + biên template.
    let dist_sum: f64 = analysis
        .scores
        .iter()
        .map(|s| (s - analysis.occ_threshold).abs())
        .sum();
    let occ_conf = (dist_sum / 64.0 * 2.2).clamp(0.0, 1.0);
    let tmpl_conf = if margin_cnt > 0 {
        (margin_sum / margin_cnt as f64 * 2.5).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let confidence = (0.65 * occ_conf + 0.35 * tmpl_conf).clamp(0.0, 0.99);
    (labels, confidence)
}

fn detect_highlight(analysis: &CellAnalysis, orientation_white: bool) -> Option<(Square, Square)> {
    // Màu parity theo ô visual: hai lớp chẵn/lẻ.
    let mut class_sum = [(0f64, 0f64, 0f64); 2];
    let mut class_cnt = [0f64; 2];
    for vr in 0..8 {
        for vc in 0..8 {
            let idx = vr * 8 + vc;
            let cls = (vr + vc) % 2;
            let b = analysis.border_means[idx];
            class_sum[cls].0 += b.0;
            class_sum[cls].1 += b.1;
            class_sum[cls].2 += b.2;
            class_cnt[cls] += 1.0;
        }
    }
    let class_mean = |cls: usize| {
        (
            class_sum[cls].0 / class_cnt[cls],
            class_sum[cls].1 / class_cnt[cls],
            class_sum[cls].2 / class_cnt[cls],
        )
    };
    let mut devs: Vec<(f64, usize)> = Vec::new(); // (độ lệch, visual idx)
    for vr in 0..8 {
        for vc in 0..8 {
            let idx = vr * 8 + vc;
            let cls = (vr + vc) % 2;
            let m = class_mean(cls);
            let b = analysis.border_means[idx];
            let d = (((b.0 - m.0).powi(2) + (b.1 - m.1).powi(2) + (b.2 - m.2).powi(2)) / 3.0).sqrt();
            devs.push((d, idx));
        }
    }
    devs.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    if devs.len() < 3 {
        return None;
    }
    let median = {
        let mut all: Vec<f64> = devs.iter().map(|d| d.0).collect();
        all.sort_by(|a, b| a.partial_cmp(b).unwrap());
        all[all.len() / 2]
    };
    let (d1, i1) = devs[0];
    let (d2, i2) = devs[1];
    let d3 = devs[2].0;
    if d1 > 16.0 && d2 > 16.0 && d2 > d3 * 1.6 && d1 > 2.0 * median + 8.0 {
        let to_sq = |vidx: usize| {
            let vr = vidx / 8;
            let vc = vidx % 8;
            crate::game::square_from_index(square_idx_from_visual(vr, vc, orientation_white))
        };
        return Some((to_sq(i1), to_sq(i2)));
    }
    None
}

fn labels_to_board_fen(labels: &[char; 64]) -> String {
    let mut out = String::new();
    for rank in (0..8).rev() {
        let mut empty = 0;
        for file in 0..8 {
            let c = labels[rank * 8 + file];
            if c == '.' {
                empty += 1;
            } else {
                if empty > 0 {
                    out.push_str(&empty.to_string());
                    empty = 0;
                }
                out.push(c);
            }
        }
        if empty > 0 {
            out.push_str(&empty.to_string());
        }
        if rank > 0 {
            out.push('/');
        }
    }
    out
}

// ---------------------------------------------------------------- board location
// Port `TemplateRecognizer.locate_board` + `board_pattern_score` (recognizer.py:1632-2026):
// điểm = between/(5+within) * clip(grid_ratio, 0.5, 2.5) * (size/min_side)^1.2.

#[derive(Clone)]
struct Table {
    w: usize,
    h: usize,
    data: Vec<f64>,
}

impl Table {
    fn integral(src: &[f32], w: usize, h: usize) -> Table {
        let mut data = vec![0f64; (w + 1) * (h + 1)];
        for y in 0..h {
            let mut row = 0f64;
            for x in 0..w {
                row += src[y * w + x] as f64;
                data[(y + 1) * (w + 1) + x + 1] = data[y * (w + 1) + x + 1] + row;
            }
        }
        Table { w, h, data }
    }

    /// Tổng trên cửa sổ nửa mở [x1,x2) × [y1,y2).
    fn rect(&self, x1: usize, y1: usize, x2: usize, y2: usize) -> f64 {
        let x2 = x2.min(self.w);
        let y2 = y2.min(self.h);
        if x1 >= x2 || y1 >= y2 {
            return 0.0;
        }
        let s = self.w + 1;
        self.data[y2 * s + x2] - self.data[y1 * s + x2] - self.data[y2 * s + x1] + self.data[y1 * s + x1]
    }
}

struct BoxEval {
    r: Table,
    g: Table,
    b: Table,
    gx: Table, // |d/dx| trên lưới (h, w-1) — chỉ số cột giống cv2 integral
    gy: Table, // |d/dy| trên lưới (h-1, w)
    w: usize,
    h: usize,
}

#[derive(Debug, Clone, Copy)]
struct BoxScore {
    score: f64,
    raw: f64,
    between: f64,
}

impl BoxEval {
    fn build(rgb: &[f32], w: usize, h: usize) -> BoxEval {
        let mut pr = vec![0f32; w * h];
        let mut pg = vec![0f32; w * h];
        let mut pb = vec![0f32; w * h];
        for i in 0..w * h {
            pr[i] = rgb[i * 3];
            pg[i] = rgb[i * 3 + 1];
            pb[i] = rgb[i * 3 + 2];
        }
        let mut gx = vec![0f32; w.saturating_sub(1) * h];
        let mut gy = vec![0f32; w * h.saturating_sub(1)];
        for y in 0..h {
            for x in 0..w.saturating_sub(1) {
                let g = 0.299 * rgb[(y * w + x) * 3]
                    + 0.587 * rgb[(y * w + x) * 3 + 1]
                    + 0.114 * rgb[(y * w + x) * 3 + 2];
                let g2 = 0.299 * rgb[(y * w + x + 1) * 3]
                    + 0.587 * rgb[(y * w + x + 1) * 3 + 1]
                    + 0.114 * rgb[(y * w + x + 1) * 3 + 2];
                gx[y * (w - 1) + x] = (g2 - g).abs();
            }
        }
        for y in 0..h.saturating_sub(1) {
            for x in 0..w {
                let g = 0.299 * rgb[(y * w + x) * 3]
                    + 0.587 * rgb[(y * w + x) * 3 + 1]
                    + 0.114 * rgb[(y * w + x) * 3 + 2];
                let g2 = 0.299 * rgb[((y + 1) * w + x) * 3]
                    + 0.587 * rgb[((y + 1) * w + x) * 3 + 1]
                    + 0.114 * rgb[((y + 1) * w + x) * 3 + 2];
                gy[y * w + x] = (g2 - g).abs();
            }
        }
        let gx_w = w.saturating_sub(1);
        let gy_h = h.saturating_sub(1);
        BoxEval {
            r: Table::integral(&pr, w, h),
            g: Table::integral(&pg, w, h),
            b: Table::integral(&pb, w, h),
            gx: Table::integral(&gx, gx_w.max(1), h),
            gy: Table::integral(&gy, w, gy_h.max(1)),
            w,
            h,
        }
    }

    fn cell_color(&self, x1: usize, y1: usize, x2: usize, y2: usize) -> [f64; 3] {
        let area = ((x2 - x1) * (y2 - y1)).max(1) as f64;
        [
            self.r.rect(x1, y1, x2, y2) / area,
            self.g.rect(x1, y1, x2, y2) / area,
            self.b.rect(x1, y1, x2, y2) / area,
        ]
    }

    fn clamp_i(&self, v: f64, lo: i64, hi: i64) -> usize {
        (v.round() as i64).clamp(lo, hi) as usize
    }

    fn eval(&self, bx: usize, by: usize, bs: usize, use_median: bool) -> BoxScore {
        let cell = bs as f64 / 8.0;
        if cell < 2.0 || bx + bs > self.w || by + bs > self.h {
            return BoxScore { score: f64::NEG_INFINITY, raw: 0.0, between: 0.0 };
        }
        let inset = (cell * 0.14).round().max(1.0);
        let mut light: Vec<[f64; 3]> = Vec::with_capacity(32);
        let mut dark: Vec<[f64; 3]> = Vec::with_capacity(32);
        for row in 0..8 {
            for col in 0..8 {
                let x1 = self.clamp_i(bx as f64 + col as f64 * cell + inset, 0, self.w as i64 - 1);
                let x2 = self.clamp_i(bx as f64 + (col + 1) as f64 * cell - inset, 0, self.w as i64);
                let y1 = self.clamp_i(by as f64 + row as f64 * cell + inset, 0, self.h as i64 - 1);
                let y2 = self.clamp_i(by as f64 + (row + 1) as f64 * cell - inset, 0, self.h as i64);
                let x2 = x2.max(x1 + 1).min(self.w);
                let y2 = y2.max(y1 + 1).min(self.h);
                let color = self.cell_color(x1, y1, x2, y2);
                if (row + col) % 2 == 0 {
                    light.push(color);
                } else {
                    dark.push(color);
                }
            }
        }
        let (first, second, within) = if use_median {
            let first = median_color(&light);
            let second = median_color(&dark);
            let d0: Vec<f64> = light.iter().map(|c| dist(c, &first)).collect();
            let d1: Vec<f64> = dark.iter().map(|c| dist(c, &second)).collect();
            let within = 0.5 * (median_f64(&d0) + median_f64(&d1));
            let within75 = 0.5 * (p75(&d0) + p75(&d1));
            (first, second, 0.6 * within + 0.4 * within75)
        } else {
            let first = mean_color(&light);
            let second = mean_color(&dark);
            let v0 = (light.iter().map(|c| dist(c, &first).powi(2)).sum::<f64>() / 32.0).sqrt();
            let v1 = (dark.iter().map(|c| dist(c, &second).powi(2)).sum::<f64>() / 32.0).sqrt();
            (first, second, 0.5 * (v0 + v1))
        };
        let between = dist(&first, &second);
        // grid_ratio
        let y_top = by.min(self.h - 1);
        let y_bot = (by + bs).min(self.h);
        let x_lft = bx.min(self.w - 1);
        let x_rgt = (bx + bs).min(self.w);
        let mut v_band = 0f64;
        let mut h_band = 0f64;
        for k in 1..8usize {
            let vx = self.clamp_i(bx as f64 + k as f64 * cell, 1, self.w as i64 - 2);
            let band = self
                .gx
                .rect(vx - 1, y_top, (vx + 1).min(self.w - 1), y_bot)
                / ((y_bot - y_top).max(1) as f64 * 2.0);
            v_band += band;
            let vy = self.clamp_i(by as f64 + k as f64 * cell, 1, self.h as i64 - 2);
            let band = self
                .gy
                .rect(x_lft, vy - 1, x_rgt, (vy + 1).min(self.h - 1))
                / ((x_rgt - x_lft).max(1) as f64 * 2.0);
            h_band += band;
        }
        v_band /= 7.0;
        h_band /= 7.0;
        let total_gx = self.gx.rect(bx, by, (bx + bs - 1).min(self.w - 1), by + bs)
            / ((bs * bs.saturating_sub(1)).max(1)) as f64;
        let total_gy = self.gy.rect(bx, by, bx + bs, (by + bs - 1).min(self.h - 1))
            / ((bs * bs.saturating_sub(1)).max(1)) as f64;
        let grid_ratio = 0.5 * (v_band / (total_gx + 2.0) + h_band / (total_gy + 2.0));
        let raw = between / (5.0 + within);
        let score = raw * grid_ratio.clamp(0.5, 2.5);
        BoxScore { score, raw, between }
    }
}

fn dist(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn mean_color(cells: &[[f64; 3]]) -> [f64; 3] {
    let n = cells.len().max(1) as f64;
    let mut out = [0f64; 3];
    for c in cells {
        for k in 0..3 {
            out[k] += c[k];
        }
    }
    for v in &mut out {
        *v /= n;
    }
    out
}

fn median_color(cells: &[[f64; 3]]) -> [f64; 3] {
    let mut out = [0f64; 3];
    for k in 0..3 {
        let mut vals: Vec<f64> = cells.iter().map(|c| c[k]).collect();
        out[k] = median_f64(&vals);
        vals.clear();
    }
    out
}

fn median_f64(vals: &[f64]) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    let mut v = vals.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = v.len() / 2;
    if v.len() % 2 == 0 {
        (v[mid - 1] + v[mid]) / 2.0
    } else {
        v[mid]
    }
}

fn p75(vals: &[f64]) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    let mut v = vals.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((v.len() as f64 - 1.0) * 0.75).round() as usize;
    v[idx.min(v.len() - 1)]
}

/// Chấm nhanh một crop đã vuông (port `board_pattern_score`).
pub fn board_pattern_score(img: &RgbImage) -> f64 {
    let small = image::imageops::resize(img, 256, 256, image::imageops::FilterType::Triangle);
    let mut cells: Vec<[f64; 3]> = Vec::with_capacity(64);
    for row in 0..8 {
        for col in 0..8 {
            let mut acc = [0f64; 3];
            for y in row * 32..(row + 1) * 32 {
                for x in col * 32..(col + 1) * 32 {
                    let p = small.get_pixel(x as u32, y as u32);
                    acc[0] += p[0] as f64;
                    acc[1] += p[1] as f64;
                    acc[2] += p[2] as f64;
                }
            }
            for v in &mut acc {
                *v /= 1024.0;
            }
            cells.push(acc);
        }
    }
    let light: Vec<[f64; 3]> = (0..64).filter(|i| (i / 8 + i % 8) % 2 == 0).map(|i| cells[i]).collect();
    let dark: Vec<[f64; 3]> = (0..64).filter(|i| (i / 8 + i % 8) % 2 == 1).map(|i| cells[i]).collect();
    let base_l = median_color(&light);
    let base_d = median_color(&dark);
    let within = 0.5
        * (median_f64(&light.iter().map(|c| dist(c, &base_l)).collect::<Vec<_>>())
            + median_f64(&dark.iter().map(|c| dist(c, &base_d)).collect::<Vec<_>>()));
    let between = dist(&base_l, &base_d);
    between / (5.0 + within)
}

/// Định vị vùng bàn cờ vuông trong ảnh toàn cảnh (nếu tìm thấy).
pub fn locate_board(image: &DynamicImage) -> Option<BoardRegion> {
    let (w0, h0) = image.dimensions();
    if w0 < 160 || h0 < 160 {
        return None;
    }
    // Ảnh đã là crop sát bàn cờ: giữ nguyên.
    if (w0 as i64 - h0 as i64).abs() <= (w0.max(h0) as f64 * 0.05).round() as i64 + 6 {
        let crop = image.crop_imm(0, 0, w0.min(h0), w0.min(h0)).to_rgb8();
        if board_pattern_score(&crop) >= 2.2 {
            return Some(BoardRegion { x: 0, y: 0, size: w0.min(h0) });
        }
    }
    let scale = (224.0f32 / w0.max(h0) as f32).min(1.0);
    let nw = ((w0 as f32 * scale) as u32).max(44);
    let nh = ((h0 as f32 * scale) as u32).max(44);
    let small = image.resize_exact(nw, nh, image::imageops::FilterType::Triangle).to_rgb8();
    let (w, h) = (nw as usize, nh as usize);
    let mut rgb = vec![0f32; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let p = small.get_pixel(x as u32, y as u32);
            let i = (y * w + x) * 3;
            rgb[i] = p[0] as f32;
            rgb[i + 1] = p[1] as f32;
            rgb[i + 2] = p[2] as f32;
        }
    }
    let eval = BoxEval::build(&rgb, w, h);
    let min_side = w.min(h);
    if min_side < 44 {
        return None;
    }
    let size_step = (min_side / 40).max(4);
    let min_candidate = (min_side as f64 * 0.28).round().max(44.0) as usize;

    let mut tops: Vec<(f64, usize, usize, usize)> = Vec::new();
    let mut size = min_candidate;
    while size <= min_side {
        let position_step = (size / 14).max(3);
        let mut best: Option<(f64, usize, usize, usize)> = None;
        let mut y = 0usize;
        while y + size <= h {
            let mut x = 0usize;
            while x + size <= w {
                let sc = eval.eval(x, y, size, false).score;
                let weighted = sc * (size as f64 / min_side as f64).powf(1.2);
                if best.map(|b| weighted > b.0).unwrap_or(true) {
                    best = Some((weighted, x, y, size));
                }
                x += position_step;
            }
            y += position_step;
        }
        if let Some(b) = best {
            tops.push(b);
        }
        size += size_step;
    }
    if tops.is_empty() {
        return None;
    }
    tops.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

    let mut best_fine: Option<(f64, f64, f64, usize, usize, usize)> = None;
    for &(_, cx, cy, cs) in tops.iter().take(3) {
        let pr = (cs / 12).max(4) as i64;
        let sr = (size_step * 2).max(4) as i64;
        let s_lo = (cs as i64 - sr).max(44) as usize;
        let s_hi = (cs as i64 + sr).min(min_side as i64) as usize;
        let mut cands: Vec<(usize, usize, usize)> = Vec::new();
        let mut s = s_lo;
        while s <= s_hi {
            let y_lo = (cy as i64 - pr).max(0) as usize;
            let y_hi = (h as i64 - s as i64).min(cy as i64 + pr).max(0) as usize;
            let x_lo = (cx as i64 - pr).max(0) as usize;
            let x_hi = (w as i64 - s as i64).min(cx as i64 + pr).max(0) as usize;
            let mut y = y_lo;
            while y <= y_hi {
                let mut x = x_lo;
                while x <= x_hi {
                    cands.push((x, y, s));
                    x += 2;
                }
                y += 2;
            }
            s += 2;
        }
        if cands.is_empty() {
            continue;
        }
        // Lọc top 24 theo điểm thường, rồi chấm lại bằng median.
        let mut scored: Vec<(f64, (usize, usize, usize))> = cands
            .iter()
            .map(|&(x, y, s)| {
                let sc = eval.eval(x, y, s, false).score * (s as f64 / min_side as f64).sqrt();
                (sc, (x, y, s))
            })
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut best_med: Option<(f64, f64, f64, usize, usize, usize)> = None;
        for &(_, (x, y, s)) in scored.iter().take(24) {
            let m = eval.eval(x, y, s, true);
            let wgt = m.score * (s as f64 / min_side as f64).sqrt();
            if best_med.map(|b| wgt > b.0).unwrap_or(true) {
                best_med = Some((wgt, m.raw, m.between, x, y, s));
            }
        }
        if let Some(cand) = best_med {
            if best_fine.map(|b| cand.0 > b.0).unwrap_or(true) {
                best_fine = Some(cand);
            }
        }
    }
    let (_, mut raw_conf, mut sep, mut fx, mut fy, mut fs) = best_fine?;
    // Tinh chỉnh ±2 pixel quanh đáp án tốt nhất.
    let mut best_polish: Option<(f64, f64, f64, usize, usize, usize)> = None;
    let s_lo = fs.saturating_sub(2).max(44);
    let s_hi = (fs + 2).min(min_side);
    for s in s_lo..=s_hi {
        let y_lo = fy.saturating_sub(2);
        let y_hi = (h as i64 - s as i64).min(fy as i64 + 2).max(0) as usize;
        let x_lo = fx.saturating_sub(2);
        let x_hi = (w as i64 - s as i64).min(fx as i64 + 2).max(0) as usize;
        for y in y_lo..=y_hi {
            for x in x_lo..=x_hi {
                let m = eval.eval(x, y, s, true);
                let wgt = m.score * (s as f64 / min_side as f64).sqrt();
                if best_polish.map(|b| wgt > b.0).unwrap_or(true) {
                    best_polish = Some((wgt, m.raw, m.between, x, y, s));
                }
            }
        }
    }
    if let Some((_, r, sp, x, y, s)) = best_polish {
        raw_conf = r;
        sep = sp;
        fx = x;
        fy = y;
        fs = s;
    }
    if raw_conf < 1.5 || sep < 16.0 {
        return None;
    }
    let inv = 1.0 / scale as f64;
    let left = ((fx as f64 * inv).round() as i64).max(0) as u32;
    let top = ((fy as f64 * inv).round() as i64).max(0) as u32;
    let size = ((fs as f64 * inv).round() as i64)
        .max(160)
        .min((w0 - left) as i64)
        .min((h0 - top) as i64) as u32;
    Some(BoardRegion { x: left, y: top, size })
}

pub fn crop_region(image: &DynamicImage, region: &BoardRegion) -> RgbImage {
    let size = region.size.max(8);
    let cropped = image.crop_imm(region.x, region.y, size, size);
    cropped.to_rgb8()
}

/// Giải mã ảnh từ chuỗi base64 / data-URL (JPEG/PNG) — port `vision/codec.py`.
pub fn decode_image_data(data: &str) -> Result<DynamicImage, String> {
    use base64::Engine;
    let payload = if let Some(idx) = data.find(',') {
        if data[..idx].starts_with("data:") {
            &data[idx + 1..]
        } else {
            data
        }
    } else {
        data
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .map_err(|e| format!("Giải mã base64 thất bại: {e}"))?;
    image::load_from_memory(&bytes).map_err(|e| format!("Đọc ảnh thất bại: {e}"))
}

/// Lọc ổn định khung hình (port `FrameProcessor`/`_frame_is_stable`): so sánh thang xám 96×96
/// toàn cục + từng ô 8×8; chỉ khi đạt `stable_frames` liên tiếp mới coi là sẵn sàng xử lý.
#[derive(Debug, Clone)]
pub struct StableFilter {
    pub stable_frames_needed: u32,
    pub threshold: f64,
    candidate: Option<Vec<f32>>,
    stable_count: u32,
    last_digest: u64,
}

impl StableFilter {
    pub fn new(stable_frames: u32, threshold: f64) -> Self {
        StableFilter {
            stable_frames_needed: stable_frames.max(1),
            threshold,
            candidate: None,
            stable_count: 0,
            last_digest: 0,
        }
    }

    pub fn reset(&mut self) {
        self.candidate = None;
        self.stable_count = 0;
        self.last_digest = 0;
    }

    /// Trả về Some(digest-mới) khi frame đã ổn định và chưa từng xử lý digest này.
    pub fn ingest(&mut self, img: &RgbImage) -> Option<u64> {
        let small = image::imageops::resize(img, 96, 96, image::imageops::FilterType::Triangle);
        let mut gray = vec![0f32; 96 * 96];
        for y in 0..96usize {
            for x in 0..96usize {
                let p = small.get_pixel(x as u32, y as u32);
                gray[y * 96 + x] = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
            }
        }
        match &self.candidate {
            None => {
                self.candidate = Some(gray);
                self.stable_count = 1;
                return None;
            }
            Some(cand) => {
                let (mean_diff, max_tile) = frame_diff(&gray, cand);
                let tile_threshold = (self.threshold * 1.8).max(2.5);
                if mean_diff <= self.threshold && max_tile <= tile_threshold {
                    self.stable_count += 1;
                } else {
                    self.candidate = Some(gray);
                    self.stable_count = 1;
                    return None;
                }
            }
        }
        if self.stable_count < self.stable_frames_needed {
            return None;
        }
        let digest = fnv_hash(&self.candidate.as_ref().unwrap());
        if digest == self.last_digest {
            return None;
        }
        self.last_digest = digest;
        Some(digest)
    }
}

pub fn frame_diff(a: &[f32], b: &[f32]) -> (f64, f64) {
    debug_assert_eq!(a.len(), 96 * 96);
    let mut sum = 0f64;
    let mut tiles = [0f64; 64];
    for y in 0..96 {
        for x in 0..96 {
            let d = (a[y * 96 + x] - b[y * 96 + x]).abs() as f64;
            sum += d;
            tiles[(y / 12) * 8 + x / 12] += d;
        }
    }
    let mean = sum / (96 * 96) as f64;
    let max_tile = tiles.iter().map(|t| t / 144.0).fold(0f64, f64::max);
    (mean, max_tile)
}

fn fnv_hash(v: &[f32]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for x in v {
        let q = (*x * 16.0).round() as u64;
        h ^= q;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_board(pieces: &[((usize, usize), bool)], size: u32) -> RgbImage {
        // pieces: ((visual_row, visual_col), is_white)
        let mut img = RgbImage::new(size, size);
        let cs = size / 8;
        for y in 0..size {
            for x in 0..size {
                let (vr, vc) = ((y / cs) as usize, (x / cs) as usize);
                let light = (vr + vc) % 2 == 0;
                img.put_pixel(x, y, if light { [240, 217, 181].into() } else { [181, 136, 99].into() });
            }
        }
        let r = (cs as f32 * 0.34) as i32;
        for &((vr, vc), white) in pieces {
            let cx = (vc as u32 * cs + cs / 2) as i32;
            let cy = (vr as u32 * cs + cs / 2) as i32;
            let col: [u8; 3] = if white { [250, 250, 250] } else { [25, 25, 25] };
            let outline: [u8; 3] = if white { [30, 30, 30] } else { [230, 230, 230] };
            for dy in -r - 2..=r + 2 {
                for dx in -r - 2..=r + 2 {
                    let d2 = dx * dx + dy * dy;
                    if d2 <= (r + 2) * (r + 2) {
                        let c = if d2 <= r * r { col } else { outline };
                        img.put_pixel((cx + dx) as u32, (cy + dy) as u32, c.into());
                    }
                }
            }
        }
        img
    }

    #[test]
    fn occupancy_recognized() {
        // Hàng 8 (visual row 0) đầy quân, hàng 1 (visual row 7) đầy quân, giữa trống.
        let mut pieces = Vec::new();
        for c in 0..8 {
            pieces.push(((0, c), false));
            pieces.push(((7, c), true));
        }
        let img = synthetic_board(&pieces, 256);
        let rec = Recognizer::default().recognize(&img);
        // White orientation: visual row 0 = rank8 (bits 56..63), row7 = rank1 (bits 0..7)
        for i in 0..8 {
            assert_ne!(rec.labels[i], '.', "rank1 file {i} trống nhầm");
            assert_ne!(rec.labels[56 + i], '.', "rank8 file {i} trống nhầm");
        }
        for r in 1..7 {
            for f in 0..8 {
                assert_eq!(rec.labels[r * 8 + f], '.', "ô giữa {f},{r} có quân nhầm");
            }
        }
        assert!(rec.confidence > 0.3, "conf={}", rec.confidence);
    }

    #[test]
    fn locate_synthetic_board() {
        let mut canvas = RgbImage::new(800, 600);
        for y in 0..600 {
            for x in 0..800 {
                canvas.put_pixel(x, y, [70, 70, 80].into());
            }
        }
        let board = synthetic_board(&[], 400);
        // Dán bàn cờ tại (120, 60)
        for y in 0..400 {
            for x in 0..400 {
                canvas.put_pixel(120 + x, 60 + y, board.get_pixel(x, y).clone());
            }
        }
        let dyn_img = DynamicImage::ImageRgb8(canvas);
        let region = locate_board(&dyn_img).expect("tìm thấy bàn cờ");
        assert!((region.x as i32 - 120).abs() <= 12, "x={} y={} size={}", region.x, region.y, region.size);
        assert!((region.y as i32 - 60).abs() <= 12, "y={}", region.y);
        assert!((region.size as i32 - 400).abs() <= 16, "size={}", region.size);
    }

    #[test]
    fn calibration_learns_templates() {
        let mut pieces = Vec::new();
        for c in 0..8 {
            pieces.push(((0, c), false));
            pieces.push(((7, c), true));
        }
        let img = synthetic_board(&pieces, 256);
        let mut rec = Recognizer::default();
        rec.calibrate(&img, crate::game::STARTING_FEN, true);
        assert!(rec.calibrated);
        let data = CalibrationData {
            orientation_white: rec.orientation_white,
            calibrated: rec.calibrated,
            templates: HashMap::new(),
        };
        assert!(data.calibrated);
        let after = rec.recognize(&img);
        assert!(after.confidence > 0.0);
    }

    #[test]
    fn stable_filter_behaviour() {
        let img = synthetic_board(&[], 256);
        let mut f = StableFilter::new(2, 1.8);
        assert!(f.ingest(&img).is_none());
        assert!(f.ingest(&img).is_some());
        assert!(f.ingest(&img).is_none()); // trùng digest
    }
}

