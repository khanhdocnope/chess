//! Các phép xử lý ảnh tối thiểu (thay cho OpenCV): resize INTER_AREA, Gaussian blur, BGR→Gray/Lab, percentile.

use image::DynamicImage;

/// Ảnh RGB 8-bit.
#[derive(Clone, Debug)]
pub struct Img {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[u8; 3]>,
}

impl Img {
    pub fn new(w: usize, h: usize) -> Self {
        Img { w, h, px: vec![[0; 3]; w * h] }
    }
    pub fn from_dynamic(d: &DynamicImage) -> Self {
        let rgb = d.to_rgb8();
        let (w, h) = (rgb.width() as usize, rgb.height() as usize);
        Img { w, h, px: rgb.pixels().map(|p| p.0).collect() }
    }
    pub fn from_rgba_raw(w: usize, h: usize, rgba: &[u8]) -> Self {
        Img { w, h, px: rgba.chunks_exact(4).map(|c| [c[0], c[1], c[2]]).collect() }
    }
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        image::open(path).map(|d| Self::from_dynamic(&d)).map_err(|e| e.to_string())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        image::load_from_memory(bytes).map(|d| Self::from_dynamic(&d)).map_err(|e| e.to_string())
    }
    #[inline]
    pub fn at(&self, x: usize, y: usize) -> [u8; 3] {
        self.px[y * self.w + x]
    }
    pub fn crop(&self, x: usize, y: usize, w: usize, h: usize) -> Img {
        let w = w.min(self.w.saturating_sub(x));
        let h = h.min(self.h.saturating_sub(y));
        let mut px = Vec::with_capacity(w * h);
        for yy in y..y + h {
            px.extend_from_slice(&self.px[yy * self.w + x..yy * self.w + x + w]);
        }
        Img { w, h, px }
    }
    pub fn to_rgba(&self) -> Vec<u8> {
        self.px.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect()
    }
    /// Cùng hàm với `cv2.cvtColor(..., COLOR_BGR2GRAY)` (số nguyên cố định 14 bit).
    pub fn gray_u8(&self) -> Vec<u8> {
        self.px
            .iter()
            .map(|p| ((p[0] as u32 * 4899 + p[1] as u32 * 9617 + p[2] as u32 * 1868 + 8192) >> 14) as u8)
            .collect()
    }
}

/// Trọng số lấy mẫu một trục: area khi thu nhỏ, tuyến tính (tâm nửa điểm ảnh) khi phóng to.
fn axis_weights(src: usize, dst: usize) -> Vec<Vec<(usize, f32)>> {
    let scale = src as f64 / dst as f64;
    let mut out = Vec::with_capacity(dst);
    for d in 0..dst {
        let mut v: Vec<(usize, f32)> = Vec::new();
        if dst <= src {
            let start = d as f64 * scale;
            let end = start + scale;
            let first = start.floor() as usize;
            let last = (end.ceil() as usize).min(src);
            let mut total = 0.0;
            for s in first..last {
                let ov = (end.min((s + 1) as f64) - start.max(s as f64)).max(0.0);
                if ov > 0.0 {
                    v.push((s, ov as f32));
                    total += ov;
                }
            }
            for e in v.iter_mut() {
                e.1 = (e.1 as f64 / total) as f32;
            }
        } else {
            let center = (d as f64 + 0.5) * scale - 0.5;
            let i0 = center.floor();
            let frac = (center - i0) as f32;
            let a = (i0.max(0.0) as usize).min(src - 1);
            let b = ((i0 + 1.0).max(0.0) as usize).min(src - 1);
            v.push((a, 1.0 - frac));
            v.push((b, frac));
        }
        out.push(v);
    }
    out
}

/// Resize nhiều kênh xen kẽ (`ch` kênh) bằng phép lấy mẫu tách trục.
pub fn resize_area(src: &[f32], sw: usize, sh: usize, ch: usize, dw: usize, dh: usize) -> Vec<f32> {
    let wx = axis_weights(sw, dw);
    let wy = axis_weights(sh, dh);
    let mut tmp = vec![0f32; dw * sh * ch];
    for y in 0..sh {
        for (dx, ws) in wx.iter().enumerate() {
            for c in 0..ch {
                let mut acc = 0.0;
                for &(sx, w) in ws {
                    acc += src[(y * sw + sx) * ch + c] * w;
                }
                tmp[(y * dw + dx) * ch + c] = acc;
            }
        }
    }
    let mut out = vec![0f32; dw * dh * ch];
    for (dy, ws) in wy.iter().enumerate() {
        for x in 0..dw {
            for c in 0..ch {
                let mut acc = 0.0;
                for &(sy, w) in ws {
                    acc += tmp[(sy * dw + x) * ch + c] * w;
                }
                out[(dy * dw + x) * ch + c] = acc;
            }
        }
    }
    out
}

pub fn resize_img(img: &Img, dw: usize, dh: usize) -> Img {
    let src: Vec<f32> = img.px.iter().flat_map(|p| [p[0] as f32, p[1] as f32, p[2] as f32]).collect();
    let out = resize_area(&src, img.w, img.h, 3, dw, dh);
    Img {
        w: dw,
        h: dh,
        px: out
            .chunks_exact(3)
            .map(|c| [c[0].round().clamp(0.0, 255.0) as u8, c[1].round().clamp(0.0, 255.0) as u8, c[2].round().clamp(0.0, 255.0) as u8])
            .collect(),
    }
}

#[inline]
fn reflect101(i: isize, n: usize) -> usize {
    let n = n as isize;
    if n == 1 {
        return 0;
    }
    let mut i = i;
    loop {
        if i < 0 {
            i = -i;
        } else if i >= n {
            i = 2 * (n - 1) - i;
        } else {
            return i as usize;
        }
    }
}

/// `cv2.GaussianBlur(src, (0,0), sigma)` cho ảnh float32 một kênh, biên REFLECT_101.
pub fn gaussian_blur(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let ksize = (((sigma as f64 * 3.0 * 2.0 + 1.0).round() as i64) | 1) as isize;
    let half = ksize / 2;
    let mut kernel: Vec<f32> = (0..ksize)
        .map(|i| {
            let x = (i - half) as f32;
            (-(x * x) / (2.0 * sigma * sigma)).exp()
        })
        .collect();
    let sum: f32 = kernel.iter().sum();
    kernel.iter_mut().for_each(|k| *k /= sum);
    let mut tmp = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (k, kv) in kernel.iter().enumerate() {
                acc += kv * src[y * w + reflect101(x as isize + k as isize - half, w)];
            }
            tmp[y * w + x] = acc;
        }
    }
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (k, kv) in kernel.iter().enumerate() {
                acc += kv * tmp[reflect101(y as isize + k as isize - half, h) * w + x];
            }
            out[y * w + x] = acc;
        }
    }
    out
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// Tương đương `cv2.cvtColor(bgr_uint8, COLOR_BGR2LAB)` (L·255/100, a+128, b+128, làm tròn về uint8).
pub fn rgb_to_lab_cv8(p: [u8; 3]) -> [f32; 3] {
    let (r, g, b) = (
        srgb_to_linear(p[0] as f32 / 255.0),
        srgb_to_linear(p[1] as f32 / 255.0),
        srgb_to_linear(p[2] as f32 / 255.0),
    );
    let x = (0.412453 * r + 0.357580 * g + 0.180423 * b) / 0.950456;
    let y = 0.212671 * r + 0.715160 * g + 0.072169 * b;
    let z = (0.019334 * r + 0.119193 * g + 0.950227 * b) / 1.088754;
    let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let l = if y > 0.008856 { 116.0 * y.cbrt() - 16.0 } else { 903.3 * y };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    let q = |v: f32| v.round().clamp(0.0, 255.0);
    [q(l * 255.0 / 100.0), q(500.0 * (fx - fy) + 128.0), q(200.0 * (fy - fz) + 128.0)]
}

/// `np.percentile(values, q)` với nội suy tuyến tính.
pub fn percentile(values: &[f32], q: f64) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let mut v: Vec<f32> = values.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let pos = (v.len() - 1) as f64 * q / 100.0;
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(v.len() - 1);
    let frac = (pos - lo as f64) as f32;
    v[lo] + (v[hi] - v[lo]) * frac
}

pub fn median(values: &[f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let mut v = values.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_matches_numpy() {
        let v = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert!((percentile(&v, 80.0) - 4.2).abs() < 1e-5);
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), 2.5);
    }

    #[test]
    fn area_resize_halves_by_mean() {
        let src = [0.0, 10.0, 20.0, 30.0];
        let out = resize_area(&src, 2, 2, 1, 1, 1);
        assert!((out[0] - 15.0).abs() < 1e-5);
    }

    #[test]
    fn lab_extremes() {
        let w = rgb_to_lab_cv8([255, 255, 255]);
        assert!((w[0] - 255.0).abs() <= 1.0 && (w[1] - 128.0).abs() <= 1.0);
        let k = rgb_to_lab_cv8([0, 0, 0]);
        assert_eq!(k[0], 0.0);
    }

    #[test]
    fn gaussian_keeps_constant() {
        let src = vec![0.5f32; 30 * 30];
        let out = gaussian_blur(&src, 30, 30, 3.0);
        assert!(out.iter().all(|v| (v - 0.5).abs() < 1e-4));
    }
}
