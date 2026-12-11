//! Tự dò bàn cờ 8×8 số trong một vùng chọn rộng (port của `TemplateRecognizer.locate_board`).

use crate::imgops::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoardRegion {
    pub left: usize,
    pub top: usize,
    pub size: usize,
    pub score: f64,
}

impl BoardRegion {
    pub fn crop(&self, img: &Img) -> Img {
        img.crop(self.left, self.top, self.size, self.size)
    }
}

fn rint(v: f64) -> i64 {
    v.round_ties_even() as i64
}

/// Điểm kiểm tra nhanh một ảnh bàn cờ đã cắt: độ tách hai màu ô so với độ nhiễu trong cùng màu.
pub fn board_pattern_score(img: &Img) -> f64 {
    let c = resize_img(img, 256, 256);
    let step = 32;
    let mut colors = vec![[0f32; 3]; 64];
    for row in 0..8 {
        for col in 0..8 {
            for ch in 0..3 {
                let v: Vec<f32> = (row * step..(row + 1) * step).flat_map(|y| (col * step..(col + 1) * step).map(move |x| (y, x))).map(|(y, x)| c.at(x, y)[ch] as f32).collect();
                colors[row * 8 + col][ch] = median(&v);
            }
        }
    }
    let mut bases = [[0f32; 3]; 2];
    let mut within = 0f64;
    for parity in 0..2 {
        let idx: Vec<usize> = (0..64).filter(|i| ((i / 8) + (i % 8)) & 1 == parity).collect();
        for ch in 0..3 {
            bases[parity][ch] = median(&idx.iter().map(|&i| colors[i][ch]).collect::<Vec<_>>());
        }
        let d: Vec<f32> = idx.iter().map(|&i| n3(colors[i], bases[parity])).collect();
        within += median(&d) as f64 / 2.0;
    }
    n3(bases[0], bases[1]) as f64 / (5.0 + within)
}

fn n3(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

struct Integral {
    w: usize, // số cột của bảng
    d: Vec<f64>,
}
impl Integral {
    fn build(src: &[f32], sw: usize, sh: usize) -> Self {
        let w = sw + 1;
        let mut d = vec![0f64; w * (sh + 1)];
        for y in 0..sh {
            let mut row = 0f64;
            for x in 0..sw {
                row += src[y * sw + x] as f64;
                d[(y + 1) * w + x + 1] = d[y * w + x + 1] + row;
            }
        }
        Integral { w, d }
    }
    #[inline]
    fn at(&self, y: usize, x: usize) -> f64 {
        self.d[y * self.w + x]
    }
}

struct Sampler {
    w: usize,
    h: usize,
    ch: [Integral; 3],
    gx: Integral,
    gy: Integral,
}

impl Sampler {
    fn eval(&self, bx: i64, by: i64, bs: i64, use_median: bool) -> (f64, f64, f64) {
        let cell = bs as f64 / 8.0;
        let inset = (rint(cell * 0.14)).max(1) as f64;
        let mut light = vec![[0f32; 3]; 0];
        let mut dark = vec![[0f32; 3]; 0];
        for row in 0..8i64 {
            for col in 0..8i64 {
                let x1 = rint(bx as f64 + col as f64 * cell + inset) as usize;
                let x2 = rint(bx as f64 + (col + 1) as f64 * cell - inset) as usize;
                let y1 = rint(by as f64 + row as f64 * cell + inset) as usize;
                let y2 = rint(by as f64 + (row + 1) as f64 * cell - inset) as usize;
                let area = (((x2 as i64 - x1 as i64) * (y2 as i64 - y1 as i64)).max(1)) as f64;
                let mut c = [0f32; 3];
                for k in 0..3 {
                    let i = &self.ch[k];
                    c[k] = ((i.at(y2, x2) - i.at(y1, x2) - i.at(y2, x1) + i.at(y1, x1)) / area) as f32;
                }
                if (row + col) & 1 == 0 { light.push(c) } else { dark.push(c) }
            }
        }
        let (first, second, w_comb);
        if use_median {
            let med = |v: &[[f32; 3]]| -> [f32; 3] {
                let mut o = [0f32; 3];
                for k in 0..3 { o[k] = median(&v.iter().map(|c| c[k]).collect::<Vec<_>>()); }
                o
            };
            first = med(&light);
            second = med(&dark);
            let d0: Vec<f32> = light.iter().map(|c| n3(*c, first)).collect();
            let d1: Vec<f32> = dark.iter().map(|c| n3(*c, second)).collect();
            let within = 0.5 * (median(&d0) + median(&d1)) as f64;
            let within75 = 0.5 * (percentile(&d0, 75.0) + percentile(&d1, 75.0)) as f64;
            w_comb = 0.6 * within + 0.4 * within75;
        } else {
            let mean = |v: &[[f32; 3]]| -> [f32; 3] {
                let mut o = [0f32; 3];
                for c in v { for k in 0..3 { o[k] += c[k]; } }
                for k in 0..3 { o[k] /= v.len() as f32; }
                o
            };
            first = mean(&light);
            second = mean(&dark);
            let rms = |v: &[[f32; 3]], m: [f32; 3]| -> f64 {
                (v.iter().map(|c| ((c[0] - m[0]).powi(2) + (c[1] - m[1]).powi(2) + (c[2] - m[2]).powi(2)) as f64).sum::<f64>() / v.len() as f64).sqrt()
            };
            w_comb = 0.5 * (rms(&light, first) + rms(&dark, second));
        }
        let between = n3(first, second) as f64;

        let (width, height) = (self.w as i64, self.h as i64);
        let y_top = by.clamp(0, height - 1) as usize;
        let y_bot = (by + bs).clamp(1, height) as usize;
        let x_lft = bx.clamp(0, width - 1) as usize;
        let x_rgt = (bx + bs).clamp(1, width) as usize;
        let (mut v_band, mut h_band) = (0f64, 0f64);
        for k in 1..8 {
            let vx = rint(bx as f64 + k as f64 * cell).clamp(1, width - 2) as usize;
            let vy = rint(by as f64 + k as f64 * cell).clamp(1, height - 2) as usize;
            v_band += (self.gx.at(y_bot, vx + 1) - self.gx.at(y_top, vx + 1) - self.gx.at(y_bot, vx - 1) + self.gx.at(y_top, vx - 1))
                / (((y_bot - y_top) * 2).max(1)) as f64;
            h_band += (self.gy.at(vy + 1, x_rgt) - self.gy.at(vy - 1, x_rgt) - self.gy.at(vy + 1, x_lft) + self.gy.at(vy - 1, x_lft))
                / (((x_rgt - x_lft) * 2).max(1)) as f64;
        }
        v_band /= 7.0;
        h_band /= 7.0;
        let (bxu, byu, bsu) = (bx as usize, by as usize, bs as usize);
        let total_gx = (self.gx.at(byu + bsu, bxu + bsu - 1) - self.gx.at(byu, bxu + bsu - 1) - self.gx.at(byu + bsu, bxu) + self.gx.at(byu, bxu))
            / ((bsu * (bsu - 1)).max(1)) as f64;
        let total_gy = (self.gy.at(byu + bsu - 1, bxu + bsu) - self.gy.at(byu, bxu + bsu) - self.gy.at(byu + bsu - 1, bxu) + self.gy.at(byu, bxu))
            / (((bsu - 1) * bsu).max(1)) as f64;
        let grid_ratio = 0.5 * (v_band / (total_gx + 2.0) + h_band / (total_gy + 2.0));
        let raw = between / (5.0 + w_comb);
        (raw * grid_ratio.clamp(0.5, 2.5), raw, between)
    }
}

fn snap_1d(prof: &[f32], approx_start: i64, approx_size: i64, max_len: i64, inv_scale: f64) -> (f64, f64) {
    let cell0 = approx_size as f64 / 8.0;
    let rad_pos = 8.max((inv_scale * 2.5).round() as i64);
    let rad_cell = 1.5f64.max(inv_scale * 0.5);
    let s_lo = 0.max(approx_start - rad_pos);
    let s_hi = (max_len - 80).min(approx_start + rad_pos);
    let starts: Vec<f32> = (s_lo..=s_hi).map(|v| v as f32).collect();
    let c_lo = 16f64.max(cell0 - rad_cell);
    let c_hi = (max_len as f64 / 8.0).min(cell0 + rad_cell) + 0.01;
    let mut cells = vec![];
    let mut c = c_lo;
    while c < c_hi { cells.push(c as f32); c += 0.25; }
    let n = prof.len();
    let smooth: Vec<f32> = (0..n)
        .map(|i| {
            let g = |j: isize| if j < 0 || j >= n as isize { 0.0 } else { prof[j as usize] };
            0.25 * g(i as isize - 1) + 0.5 * g(i as isize) + 0.25 * g(i as isize + 1)
        })
        .collect();
    let (mut best_score, mut best) = (-1f32, (approx_start as f64, approx_size as f64));
    for &cell in &cells {
        let mut best_here: Option<(f32, f32)> = None;
        for &s in &starts {
            let lines: Vec<i64> = (1..8).map(|k| (s + k as f32 * cell).round_ties_even() as i64).collect();
            if lines[0] < 1 || lines[6] >= n as i64 - 1 || (s + 8.0 * cell) > max_len as f32 + 2.0 { continue; }
            let peak = lines.iter().map(|&l| smooth[l as usize]).sum::<f32>() / 7.0;
            if best_here.map(|b| peak > b.0).unwrap_or(true) { best_here = Some((peak, s)); }
        }
        if let Some((val, s)) = best_here {
            if val > best_score { best_score = val; best = (s as f64, (cell * 8.0) as f64); }
        }
    }
    best
}

fn snap_fullres(img: &Img, left0: i64, top0: i64, size0: i64, inv_scale: f64) -> (usize, usize, usize) {
    let (width, height) = (img.w as i64, img.h as i64);
    let margin = 12.max((size0 as f64 * 0.05).round() as i64);
    let rx1 = 0.max(left0 - margin);
    let ry1 = 0.max(top0 - margin);
    let rx2 = width.min(left0 + size0 + margin);
    let ry2 = height.min(top0 + size0 + margin);
    let (rw, rh) = ((rx2 - rx1) as usize, (ry2 - ry1) as usize);
    let g = img.crop(rx1 as usize, ry1 as usize, rw, rh).gray_u8();
    let roi: Vec<f32> = g.iter().map(|&v| v as f32).collect();
    let dgx = |y: usize, x: usize| (roi[y * rw + x + 1] - roi[y * rw + x]).abs().clamp(0.0, 40.0);
    let dgy = |y: usize, x: usize| (roi[(y + 1) * rw + x] - roi[y * rw + x]).abs().clamp(0.0, 40.0);
    let sy1 = 0.max(top0 - ry1) as usize;
    let sy2 = (rh as i64).min(top0 + size0 - ry1) as usize;
    let sx1 = 0.max(left0 - rx1) as usize;
    let sx2 = (rw as i64).min(left0 + size0 - rx1) as usize;
    let prof_x: Vec<f32> = (0..rw - 1).map(|x| (sy1..sy2.min(rh)).map(|y| dgx(y, x)).sum::<f32>() / (sy2.min(rh) - sy1).max(1) as f32).collect();
    let prof_y: Vec<f32> = (0..rh - 1).map(|y| (sx1..sx2.min(rw)).map(|x| dgy(y, x)).sum::<f32>() / (sx2.min(rw) - sx1).max(1) as f32).collect();
    let (lx_rel, sw_snap) = snap_1d(&prof_x, left0 - rx1, size0, rw as i64, inv_scale);
    let (ty_rel, sh_snap) = snap_1d(&prof_y, top0 - ry1, size0, rh as i64, inv_scale);
    let mut final_size = 160.max((0.5 * (sw_snap + sh_snap)).round() as i64);
    let final_left = 0.max((width - final_size).min((rx1 as f64 + lx_rel).round() as i64));
    let final_top = 0.max((height - final_size).min((ry1 as f64 + ty_rel).round() as i64));
    final_size = final_size.min(width - final_left).min(height - final_top);
    (final_left as usize, final_top as usize, final_size.max(1) as usize)
}

pub fn locate_board(img: &Img) -> Option<BoardRegion> {
    let (ow, oh) = (img.w as i64, img.h as i64);
    if ow.min(oh) < 160 { return None; }
    // Đường nhanh: vùng chọn đã sát và gần vuông.
    if (ow - oh).abs() <= 6.max((ow.max(oh) as f64 * 0.05).round() as i64) {
        let raw = board_pattern_score(img);
        if raw >= 2.2 {
            let t = trim_dark(img);
            if t.h as f64 >= oh as f64 * 0.96 && t.w as f64 >= ow as f64 * 0.96 && (t.w as i64 - t.h as i64).abs() <= 4.max((t.w as f64 * 0.02).round() as i64) {
                return Some(BoardRegion { left: 0, top: 0, size: ow.min(oh) as usize, score: raw });
            }
        }
    }
    let scale = 1f64.min(224.0 / ow.max(oh) as f64);
    let sample = if scale < 1.0 { resize_img(img, (ow as f64 * scale).round() as usize, (oh as f64 * scale).round() as usize) } else { img.clone() };
    let (width, height) = (sample.w as i64, sample.h as i64);
    let minimum_side = width.min(height);
    if minimum_side < 44 { return None; }
    let (sw, sh) = (sample.w, sample.h);
    let gray: Vec<f32> = sample.gray_u8().iter().map(|&v| v as f32).collect();
    let mut gx = vec![0f32; (sw - 1) * sh];
    for y in 0..sh { for x in 0..sw - 1 { gx[y * (sw - 1) + x] = (gray[y * sw + x + 1] - gray[y * sw + x]).abs(); } }
    let mut gy = vec![0f32; sw * (sh - 1)];
    for y in 0..sh - 1 { for x in 0..sw { gy[y * sw + x] = (gray[(y + 1) * sw + x] - gray[y * sw + x]).abs(); } }
    let chan = |k: usize| -> Vec<f32> { sample.px.iter().map(|p| p[k] as f32).collect() };
    let s = Sampler {
        w: sw, h: sh,
        ch: [Integral::build(&chan(0), sw, sh), Integral::build(&chan(1), sw, sh), Integral::build(&chan(2), sw, sh)],
        gx: Integral::build(&gx, sw - 1, sh),
        gy: Integral::build(&gy, sw, sh - 1),
    };
    let size_step = 4.max((minimum_side as f64 / 40.0).round() as i64);
    let min_cand = 44.max((minimum_side as f64 * 0.28).round() as i64);
    let mut top: Vec<(f64, i64, i64, i64)> = vec![];
    let mut size = min_cand;
    while size <= minimum_side {
        let step = 3.max((size as f64 / 14.0).round() as i64);
        let mut best: Option<(f64, i64, i64)> = None;
        let mut y = 0;
        while y <= height - size {
            let mut x = 0;
            while x <= width - size {
                let (score, _, _) = s.eval(x, y, size, false);
                let weighted = score * (size as f64 / minimum_side as f64).powf(1.2);
                if best.map(|b| weighted > b.0).unwrap_or(true) { best = Some((weighted, x, y)); }
                x += step;
            }
            y += step;
        }
        if let Some((w, x, y)) = best { top.push((w, x, y, size)); }
        size += size_step;
    }
    if top.is_empty() { return None; }
    top.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));

    let mut best_fine: Option<(f64, f64, f64, i64, i64, i64)> = None;
    for &(_, cx, cy, cs) in top.iter().take(3) {
        let pr = 4.max((cs as f64 / 12.0).round() as i64);
        let sr = 4.max(size_step * 2);
        let mut cands: Vec<(i64, i64, i64)> = vec![];
        let mut sv = 44.max(cs - sr);
        while sv <= minimum_side.min(cs + sr) {
            let mut yy = 0.max(cy - pr);
            while yy <= (height - sv).min(cy + pr) {
                let mut xx = 0.max(cx - pr);
                while xx <= (width - sv).min(cx + pr) { cands.push((xx, yy, sv)); xx += 2; }
                yy += 2;
            }
            sv += 2;
        }
        if cands.is_empty() { continue; }
        let mut scored: Vec<(f64, usize)> = cands.iter().enumerate().map(|(i, c)| {
            let (sc, _, _) = s.eval(c.0, c.1, c.2, false);
            (sc * (c.2 as f64 / minimum_side as f64).powf(0.5), i)
        }).collect();
        scored.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let sub: Vec<(i64, i64, i64)> = scored.iter().rev().take(24).rev().map(|(_, i)| cands[*i]).collect();
        let mut bi: Option<(f64, f64, f64, usize)> = None;
        for (j, c) in sub.iter().enumerate() {
            let (ms, mr, mb) = s.eval(c.0, c.1, c.2, true);
            let mw = ms * (c.2 as f64 / minimum_side as f64).powf(0.5);
            if bi.map(|b| mw > b.0).unwrap_or(true) { bi = Some((mw, mr, mb, j)); }
        }
        let (mw, mr, mb, j) = bi.unwrap();
        let c = sub[j];
        if best_fine.map(|b| mw > b.0).unwrap_or(true) { best_fine = Some((mw, mr, mb, c.0, c.1, c.2)); }
    }
    let (_, mut raw_conf, mut sep, mut fx, mut fy, mut fs) = best_fine?;
    if raw_conf < 1.5 || sep < 16.0 { return None; }
    let mut polish = vec![];
    for sv in 44.max(fs - 2)..=minimum_side.min(fs + 2) {
        for yy in 0.max(fy - 2)..=(height - sv).min(fy + 2) {
            for xx in 0.max(fx - 2)..=(width - sv).min(fx + 2) { polish.push((xx, yy, sv)); }
        }
    }
    if !polish.is_empty() {
        let mut bi: Option<(f64, f64, f64, (i64, i64, i64))> = None;
        for c in &polish {
            let (ms, mr, mb) = s.eval(c.0, c.1, c.2, true);
            let mw = ms * (c.2 as f64 / minimum_side as f64).powf(0.5);
            if bi.map(|b| mw > b.0).unwrap_or(true) { bi = Some((mw, mr, mb, *c)); }
        }
        let (_, mr, mb, c) = bi.unwrap();
        raw_conf = mr; sep = mb; fx = c.0; fy = c.1; fs = c.2;
        if raw_conf < 1.5 || sep < 16.0 { return None; }
    }
    let inv = 1.0 / scale;
    let left0 = 0.max((fx as f64 * inv).round() as i64);
    let top0 = 0.max((fy as f64 * inv).round() as i64);
    let size0 = 160.max((fs as f64 * inv).round() as i64).min(ow - left0).min(oh - top0);
    let (pl, pt, ps) = snap_fullres(img, left0, top0, size0, inv);
    if ((ow - oh).abs() as f64) <= 4f64.max(ow as f64 * 0.02)
        && pl as f64 <= 3f64.max(ow as f64 * 0.02)
        && pt as f64 <= 3f64.max(oh as f64 * 0.02)
        && ps as f64 >= ow.min(oh) as f64 * 0.96
    {
        return Some(BoardRegion { left: 0, top: 0, size: ow.min(oh) as usize, score: raw_conf });
    }
    let (rl, rt) = refine_shift(img, pl, pt, ps);
    Some(BoardRegion { left: rl, top: rt, size: ps, score: raw_conf })
}

/// Màu nền của 64 ô: trung vị bốn mảng ở góc mỗi ô (ít bị quân cờ che); `None` nếu vượt ra ngoài ảnh.
fn cell_means(img: &Img, left: i64, top: i64, size: i64) -> Option<Vec<[f32; 3]>> {
    if left < 0 || top < 0 || left + size > img.w as i64 || top + size > img.h as i64 || size < 64 {
        return None;
    }
    let cell = size as f64 / 8.0;
    let patch = ((cell * 0.18).round() as usize).max(3);
    let inset = ((cell * 0.05).round() as usize).max(1);
    let mut out = Vec::with_capacity(64);
    for row in 0..8usize {
        for col in 0..8usize {
            let cx = (left as f64 + col as f64 * cell).round() as usize;
            let cy = (top as f64 + row as f64 * cell).round() as usize;
            let cw = ((left as f64 + (col + 1) as f64 * cell).round() as usize).saturating_sub(cx);
            let ch = ((top as f64 + (row + 1) as f64 * cell).round() as usize).saturating_sub(cy);
            let corners = [
                (cx + inset, cy + inset),
                (cx + cw.saturating_sub(inset + patch), cy + inset),
                (cx + inset, cy + ch.saturating_sub(inset + patch)),
                (cx + cw.saturating_sub(inset + patch), cy + ch.saturating_sub(inset + patch)),
            ];
            let mut means = [[0f32; 3]; 4];
            for (i, (px, py)) in corners.iter().enumerate() {
                let (mut acc, mut n) = ([0f64; 3], 0f64);
                for y in *py..(*py + patch).min(img.h) {
                    for x in *px..(*px + patch).min(img.w) {
                        let p = img.at(x, y);
                        for k in 0..3 { acc[k] += p[k] as f64; }
                        n += 1.0;
                    }
                }
                let n = n.max(1.0);
                means[i] = [(acc[0] / n) as f32, (acc[1] / n) as f32, (acc[2] / n) as f32];
            }
            let mut c = [0f32; 3];
            for k in 0..3 {
                c[k] = median(&means.iter().map(|m| m[k]).collect::<Vec<_>>());
            }
            out.push(c);
        }
    }
    Some(out)
}

fn line_alternation(c: &[[f32; 3]], idx: [usize; 8]) -> f32 {
    (0..7).map(|i| n3(c[idx[i]], c[idx[i + 1]])).sum::<f32>() / 7.0
}

/// Tỉ lệ độ xen kẽ sáng–tối của cạnh yếu nhất so với phần giữa bàn; cạnh là nền trang → tỉ lệ ≈ 0.
fn border_ratio(c: &[[f32; 3]]) -> f32 {
    let row = |r: usize| line_alternation(c, std::array::from_fn(|i| r * 8 + i));
    let col = |k: usize| line_alternation(c, std::array::from_fn(|i| i * 8 + k));
    let border = row(0).min(row(7)).min(col(0)).min(col(7));
    let mut inner: Vec<f32> = (1..7).map(row).chain((1..7).map(col)).collect();
    inner.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let interior = (inner[5] + inner[6]) / 2.0;
    border / (interior + 1.0)
}

/// Bàn cờ xen kẽ nên cửa sổ trượt một ô vẫn "giống bàn cờ". Nếu một cạnh ngoài không còn xen kẽ
/// (đang phủ lên nền trang), thử dịch ±1 ô để cả bốn cạnh đều xen kẽ.
fn refine_shift(img: &Img, left: usize, top: usize, size: usize) -> (usize, usize) {
    let (l, t, s) = (left as i64, top as i64, size as i64);
    let Some(cur) = cell_means(img, l, t, s) else { return (left, top) };
    let cur_ratio = border_ratio(&cur);
    if cur_ratio >= 0.25 {
        return (left, top);
    }
    let cell = (s as f64 / 8.0).round() as i64;
    let mut best = (cur_ratio, l, t);
    for dy in -1..=1i64 {
        for dx in -1..=1i64 {
            if dx == 0 && dy == 0 { continue; }
            if let Some(c) = cell_means(img, l + dx * cell, t + dy * cell, s) {
                let r = border_ratio(&c);
                if r > best.0 { best = (r, l + dx * cell, t + dy * cell); }
            }
        }
    }
    if best.0 >= 0.35 && best.0 > cur_ratio + 0.2 { (best.1 as usize, best.2 as usize) } else { (left, top) }
}

/// Cắt viền tối (dùng chung với vision.rs).
pub fn trim_dark(img: &Img) -> Img {
    crate::vision::trim_dark_border_pub(img)
}
