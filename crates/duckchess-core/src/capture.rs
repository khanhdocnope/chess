//! Chụp màn hình cục bộ (feature `capture`, dùng crate `xcap`: Windows/macOS/Linux).

use crate::imgops::Img;

#[derive(Debug, Clone, serde::Serialize)]
pub struct MonitorInfo {
    pub index: usize,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

#[cfg(feature = "capture")]
mod imp {
    use super::*;

    pub fn list_monitors() -> Result<Vec<MonitorInfo>, String> {
        let ms = xcap::Monitor::all().map_err(|e| e.to_string())?;
        Ok(ms
            .iter()
            .enumerate()
            .map(|(i, m)| MonitorInfo {
                index: i,
                name: m.name().unwrap_or_default(),
                x: m.x().unwrap_or(0),
                y: m.y().unwrap_or(0),
                width: m.width().unwrap_or(0),
                height: m.height().unwrap_or(0),
                primary: m.is_primary().unwrap_or(false),
            })
            .collect())
    }

    /// Chụp toàn bộ một màn hình (RGB).
    pub fn grab_monitor(index: usize) -> Result<Img, String> {
        let ms = xcap::Monitor::all().map_err(|e| e.to_string())?;
        let m = ms.get(index).ok_or_else(|| format!("Không có màn hình số {index}"))?;
        let rgba = m.capture_image().map_err(|e| e.to_string())?;
        Ok(Img::from_rgba_raw(rgba.width() as usize, rgba.height() as usize, rgba.as_raw()))
    }
}

#[cfg(not(feature = "capture"))]
mod imp {
    use super::*;
    const MSG: &str = "Bản build này không bật tính năng chụp màn hình (cargo build --features capture)";
    pub fn list_monitors() -> Result<Vec<MonitorInfo>, String> { Err(MSG.into()) }
    pub fn grab_monitor(_: usize) -> Result<Img, String> { Err(MSG.into()) }
}

pub use imp::{grab_monitor, list_monitors};

/// Chụp một vùng của màn hình `index` (toạ độ điểm ảnh trong màn hình đó).
pub fn grab_region(index: usize, r: Region) -> Result<Img, String> {
    let full = grab_monitor(index)?;
    if r.left as usize >= full.w || r.top as usize >= full.h {
        return Err("Vùng chụp nằm ngoài màn hình".into());
    }
    Ok(full.crop(r.left as usize, r.top as usize, r.width as usize, r.height as usize))
}

pub fn capture_supported() -> bool {
    cfg!(feature = "capture")
}
