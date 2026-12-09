//! Chụp màn hình — thay `mss` + OpenCV bằng `xcap` (Windows/macOS/Linux) và `arboard` cho clipboard.
//!
//! `xcap` chụp theo từng màn hình, nên vùng tuỳ ý được cắt ra từ ảnh màn hình chứa nó.

use anyhow::{anyhow, Context, Result};
use image::{DynamicImage, RgbImage, RgbaImage};

/// Vùng màn hình theo toạ độ vật lý (pixel thật, không phải point).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScreenRegion {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl ScreenRegion {
    pub fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        ScreenRegion {
            x,
            y,
            width: width.max(1),
            height: height.max(1),
        }
    }

    pub fn contains_point(&self, px: i32, py: i32) -> bool {
        px >= self.x
            && py >= self.y
            && px < self.x + self.width as i32
            && py < self.y + self.height as i32
    }

    pub fn right(&self) -> i32 {
        self.x + self.width as i32
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height as i32
    }
}

/// Mô tả màn hình để hiển thị trong UI / API.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MonitorInfo {
    pub index: usize,
    pub id: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
    pub is_primary: bool,
}

impl MonitorInfo {
    pub fn region(&self) -> ScreenRegion {
        ScreenRegion::new(self.x, self.y, self.width, self.height)
    }
}

fn monitor_infos(monitors: &[xcap::Monitor]) -> Vec<MonitorInfo> {
    monitors
        .iter()
        .enumerate()
        .map(|(index, m)| MonitorInfo {
            index,
            id: m.id(),
            name: m.name().to_string(),
            x: m.x(),
            y: m.y(),
            width: m.width(),
            height: m.height(),
            scale_factor: m.scale_factor(),
            is_primary: m.is_primary(),
        })
        .collect()
}

/// Liệt kê màn hình hiện có (thay `LocalCaptureService.list_monitors`).
pub fn list_monitors() -> Result<Vec<MonitorInfo>> {
    let monitors = xcap::Monitor::all().context("không đọc được danh sách màn hình")?;
    Ok(monitor_infos(&monitors))
}

fn pick_monitor<'a>(monitors: &'a [xcap::Monitor], region: &ScreenRegion) -> Option<&'a xcap::Monitor> {
    monitors
        .iter()
        .find(|m| region.contains_point(m.x() + m.width() as i32 / 2, m.y() + m.height() as i32 / 2))
        .or_else(|| {
            // Vùng nằm ngoài mọi màn hình: chọn màn hình giao nhau nhiều nhất.
            monitors.iter().max_by_key(|m| {
                let left = region.x.max(m.x());
                let top = region.y.max(m.y());
                let right = region.right().min(m.x() + m.width() as i32);
                let bottom = region.bottom().min(m.y() + m.height() as i32);
                ((right - left).max(0) as i64) * ((bottom - top).max(0) as i64)
            })
        })
}

/// Chụp toàn bộ màn hình chứa `region` rồi cắt đúng vùng yêu cầu.
pub fn grab_region(region: &ScreenRegion) -> Result<RgbImage> {
    let monitors = xcap::Monitor::all().context("không đọc được danh sách màn hình")?;
    let monitor = pick_monitor(&monitors, region).ok_or_else(|| anyhow!("không tìm thấy màn hình phù hợp"))?;
    let full = monitor
        .capture_image()
        .map_err(|e| anyhow!("chụp màn hình thất bại: {e}"))?;
    let left = (region.x - monitor.x()).max(0) as u32;
    let top = (region.y - monitor.y()).max(0) as u32;
    if left >= full.width() || top >= full.height() {
        return Err(anyhow!(
            "vùng chụp ({},{}) nằm ngoài màn hình {}×{}",
            region.x,
            region.y,
            full.width(),
            full.height()
        ));
    }
    let width = region.width.min(full.width() - left).max(1);
    let height = region.height.min(full.height() - top).max(1);
    let cropped = image::imageops::crop_imm(&full, left, top, width, height).to_image();
    Ok(DynamicImage::ImageRgba8(cropped).to_rgb8())
}

/// Chụp nguyên một màn hình theo chỉ số (0 = màn hình đầu tiên).
pub fn grab_monitor(index: usize) -> Result<RgbImage> {
    let monitors = xcap::Monitor::all().context("không đọc được danh sách màn hình")?;
    let monitor = monitors
        .get(index)
        .ok_or_else(|| anyhow!("màn hình #{index} không tồn tại"))?;
    let img = monitor
        .capture_image()
        .map_err(|e| anyhow!("chụp màn hình thất bại: {e}"))?;
    Ok(DynamicImage::ImageRgba8(img).to_rgb8())
}

/// Đọc ảnh từ clipboard (Ctrl+V) — trả `None` nếu clipboard không có ảnh.
pub fn clipboard_image() -> Option<DynamicImage> {
    let mut clipboard = arboard::Clipboard::new().ok()?;
    let data = clipboard.get_image().ok()?;
    let buffer = RgbaImage::from_raw(data.width as u32, data.height as u32, data.bytes.into_owned())?;
    Some(DynamicImage::ImageRgba8(buffer))
}

/// Chuyển ảnh bất kỳ về RGB8 để nhận diện.
pub fn to_rgb(img: &DynamicImage) -> RgbImage {
    img.to_rgb8()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_geometry() {
        let r = ScreenRegion::new(100, 50, 800, 600);
        assert!(r.contains_point(100, 50));
        assert!(r.contains_point(899, 649));
        assert!(!r.contains_point(900, 650));
        assert_eq!(r.right(), 900);
        assert_eq!(r.bottom(), 650);
        let r2 = ScreenRegion::new(0, 0, 0, 0);
        assert_eq!((r2.width, r2.height), (1, 1));
    }

    #[test]
    fn clipboard_does_not_panic() {
        let _ = clipboard_image();
    }
}
