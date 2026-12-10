//! Tải, cài và xoá Stockfish chính thức (GitHub Releases của official-stockfish/Stockfish).
//! Chỉ xoá thư mục do app quản lý (`managed_stockfish_dir`), không bao giờ đụng tới Stockfish người dùng tự đặt.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::config::managed_stockfish_dir;
use crate::updater::is_safe_release_url;

const RELEASE_API: &str = "https://api.github.com/repos/official-stockfish/Stockfish/releases/latest";
const MAX_ARCHIVE_BYTES: u64 = 200 * 1024 * 1024;

#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct InstallError(pub String);

fn e<T: ToString>(m: T) -> InstallError {
    InstallError(m.to_string())
}

#[derive(Debug, Clone)]
pub enum Progress {
    Resolving,
    Downloading { received: u64, total: Option<u64> },
    Extracting,
    Done(PathBuf),
}

/// Danh sách tên file theo độ ưu tiên giảm dần cho nền tảng hiện tại (tên mới `universal` từ sf_19, rồi tên cũ).
pub fn asset_preferences() -> Vec<String> {
    let mut v: Vec<&str> = vec![];
    #[cfg(target_os = "windows")]
    {
        #[cfg(target_arch = "aarch64")]
        v.push("stockfish-windows-arm64-universal.zip");
        #[cfg(target_arch = "x86_64")]
        {
            v.push("stockfish-windows-x86-64-universal.zip");
            if std::is_x86_feature_detected!("avx2") {
                v.push("stockfish-windows-x86-64-avx2.zip");
            }
            v.push("stockfish-windows-x86-64-sse41-popcnt.zip");
            v.push("stockfish-windows-x86-64.zip");
        }
    }
    #[cfg(target_os = "linux")]
    {
        #[cfg(target_arch = "x86_64")]
        {
            v.push("stockfish-linux-x86-64-universal.tar.gz");
            if std::is_x86_feature_detected!("avx2") {
                v.push("stockfish-ubuntu-x86-64-avx2.tar");
            }
            v.push("stockfish-ubuntu-x86-64-sse41-popcnt.tar");
            v.push("stockfish-ubuntu-x86-64.tar");
        }
        #[cfg(target_arch = "aarch64")]
        v.push("stockfish-linux-arm64-universal.tar.gz");
    }
    #[cfg(target_os = "macos")]
    {
        v.push("stockfish-macos-universal.tar.gz");
        #[cfg(target_arch = "aarch64")]
        v.push("stockfish-macos-m1-apple-silicon.tar");
        #[cfg(target_arch = "x86_64")]
        {
            v.push("stockfish-macos-x86-64-avx2.tar");
            v.push("stockfish-macos-x86-64.tar");
        }
    }
    v.into_iter().map(String::from).collect()
}

pub fn select_asset(assets: &Value, prefs: &[String]) -> Option<(String, String)> {
    let list = assets.as_array()?;
    let get = |name: &str| -> Option<(String, String)> {
        list.iter().find_map(|a| {
            let n = a.get("name")?.as_str()?;
            let u = a.get("browser_download_url")?.as_str()?;
            (n == name && is_safe_release_url(u)).then(|| (n.to_string(), u.to_string()))
        })
    };
    prefs.iter().find_map(|p| get(p))
}

pub fn managed_binary() -> Option<PathBuf> {
    find_binary(&managed_stockfish_dir())
}

fn find_binary(dir: &Path) -> Option<PathBuf> {
    let rd = std::fs::read_dir(dir).ok()?;
    let mut subdirs = vec![];
    for ent in rd.flatten() {
        let p = ent.path();
        if p.is_dir() {
            subdirs.push(p);
            continue;
        }
        let name = p.file_name()?.to_string_lossy().to_lowercase();
        if name.starts_with("stockfish") && (name.ends_with(".exe") || p.extension().is_none()) {
            return Some(p);
        }
    }
    subdirs.into_iter().find_map(|d| find_binary(&d))
}

pub fn is_installed() -> bool {
    managed_binary().is_some()
}

/// Tải bản Stockfish mới nhất vào thư mục do app quản lý. `progress` được gọi từ thread hiện tại.
pub fn install(timeout_sec: f64, progress: &dyn Fn(Progress)) -> Result<PathBuf, InstallError> {
    if let Some(p) = managed_binary() {
        progress(Progress::Done(p.clone()));
        return Ok(p);
    }
    progress(Progress::Resolving);
    let prefs = asset_preferences();
    if prefs.is_empty() {
        return Err(e("Nền tảng này chưa được hỗ trợ tải Stockfish tự động. Hãy cài thủ công và đặt CHESSAI_STOCKFISH_PATH."));
    }
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs_f64(timeout_sec)).timeout_read(Duration::from_secs(60)).build();
    // Ưu tiên API để chọn đúng tệp; nếu bị giới hạn lượt (403/429) hoặc lỗi thì tải thẳng theo tên tệp dự kiến.
    let api: Option<Value> = agent
        .get(RELEASE_API)
        .set("Accept", "application/vnd.github+json")
        .set("User-Agent", "duckchess-stockfish-installer")
        .call()
        .ok()
        .and_then(|r| r.into_json().ok());
    let mut candidates: Vec<(String, String)> = vec![];
    if let Some(rel) = &api {
        if let Some(c) = select_asset(rel.get("assets").unwrap_or(&Value::Null), &prefs) {
            candidates.push(c);
        }
    }
    for n in &prefs {
        let url = format!("https://github.com/official-stockfish/Stockfish/releases/latest/download/{n}");
        if !candidates.iter().any(|c| c.0 == *n) {
            candidates.push((n.clone(), url));
        }
    }
    let mut chosen = None;
    let mut last_err = String::new();
    for (name, url) in candidates {
        match agent.get(&url).set("User-Agent", "duckchess-stockfish-installer").call() {
            Ok(r) => {
                chosen = Some((name, r));
                break;
            }
            Err(x) => last_err = x.to_string(),
        }
    }
    let Some((name, resp)) = chosen else {
        return Err(e(format!("Không tải được Stockfish từ GitHub ({last_err}). Hãy cài thủ công và đặt CHESSAI_STOCKFISH_PATH.")));
    };
    log::info!("Downloading Stockfish: {name}");
    let total = resp.header("Content-Length").and_then(|v| v.parse::<u64>().ok());
    if total.map(|t| t > MAX_ARCHIVE_BYTES).unwrap_or(false) {
        return Err(e("Tệp Stockfish vượt quá giới hạn kích thước cho phép"));
    }
    let dir = managed_stockfish_dir();
    std::fs::create_dir_all(&dir).map_err(e)?;
    let archive = dir.join(format!("{name}.part"));
    let result = (|| -> Result<PathBuf, InstallError> {
        let mut reader = resp.into_reader();
        let mut out = std::fs::File::create(&archive).map_err(e)?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut received = 0u64;
        loop {
            let n = reader.read(&mut buf).map_err(|x| e(format!("Gián đoạn khi tải: {x}")))?;
            if n == 0 { break; }
            received += n as u64;
            if received > MAX_ARCHIVE_BYTES { return Err(e("Tệp Stockfish vượt quá giới hạn kích thước cho phép")); }
            out.write_all(&buf[..n]).map_err(e)?;
            progress(Progress::Downloading { received, total });
        }
        out.flush().map_err(e)?;
        drop(out);
        progress(Progress::Extracting);
        extract(&archive, &name, &dir)?;
        let bin = find_binary(&dir).ok_or_else(|| e("Đã giải nén nhưng không thấy tệp thực thi Stockfish"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755));
        }
        Ok(bin)
    })();
    let _ = std::fs::remove_file(&archive);
    match result {
        Ok(bin) => {
            progress(Progress::Done(bin.clone()));
            Ok(bin)
        }
        Err(err) => {
            let _ = std::fs::remove_dir_all(&dir); // không để lại bản cài dở
            Err(err)
        }
    }
}

fn extract(archive: &Path, name: &str, dest: &Path) -> Result<(), InstallError> {
    let file = std::fs::File::open(archive).map_err(e)?;
    if name.ends_with(".zip") {
        let mut zip = zip::ZipArchive::new(file).map_err(|x| e(format!("Tệp zip hỏng: {x}")))?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(e)?;
            let Some(rel) = entry.enclosed_name() else { continue }; // chặn ../ và đường dẫn tuyệt đối
            let target = dest.join(rel);
            if entry.is_dir() {
                std::fs::create_dir_all(&target).map_err(e)?;
            } else {
                if let Some(parent) = target.parent() { std::fs::create_dir_all(parent).map_err(e)?; }
                let mut out = std::fs::File::create(&target).map_err(e)?;
                std::io::copy(&mut entry, &mut out).map_err(e)?;
            }
        }
        Ok(())
    } else {
        let reader: Box<dyn Read> = if name.ends_with(".gz") { Box::new(flate2::read::GzDecoder::new(file)) } else { Box::new(file) };
        let mut ar = tar::Archive::new(reader);
        for ent in ar.entries().map_err(e)? {
            let mut ent = ent.map_err(e)?;
            ent.unpack_in(dest).map_err(e)?; // unpack_in từ chối đường dẫn thoát khỏi dest
        }
        Ok(())
    }
}

/// Xoá Stockfish do app quản lý. Trả `false` nếu không có gì để xoá.
pub fn uninstall() -> Result<bool, InstallError> {
    let dir = managed_stockfish_dir();
    if !dir.exists() {
        return Ok(false);
    }
    std::fs::remove_dir_all(&dir).map_err(|x| e(format!("Không thể xoá Stockfish: {x}")))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn picks_first_preferred_safe_asset() {
        let assets = json!([
            {"name": "stockfish-ubuntu-x86-64.tar", "browser_download_url": "https://github.com/x/y/releases/download/t/a.tar"},
            {"name": "stockfish-ubuntu-x86-64-avx2.tar", "browser_download_url": "https://evil.example.com/a.tar"},
            {"name": "stockfish-ubuntu-x86-64-sse41-popcnt.tar", "browser_download_url": "https://github.com/x/y/releases/download/t/b.tar"},
        ]);
        let prefs = vec!["stockfish-ubuntu-x86-64-avx2.tar".to_string(), "stockfish-ubuntu-x86-64-sse41-popcnt.tar".to_string(), "stockfish-ubuntu-x86-64.tar".to_string()];
        let (n, _) = select_asset(&assets, &prefs).unwrap();
        assert_eq!(n, "stockfish-ubuntu-x86-64-sse41-popcnt.tar"); // avx2 bị loại vì URL không an toàn
        assert!(select_asset(&assets, &["nope".to_string()]).is_none());
    }
}
