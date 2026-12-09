//! Kiểm tra bản mới từ GitHub Releases — port `desktop/updater.py` (version compare, URL an toàn,
//! chọn asset .exe, giới hạn kích thước phản hồi). Dùng `ureq` đồng bộ; GUI gọi trên thread riêng.

use serde::Deserialize;

const MAX_RESPONSE_BYTES: usize = 262_144;
const MAX_RELEASE_NOTES_CHARS: usize = 2_000;

#[derive(Debug, Clone, PartialEq)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub tag_name: String,
    pub release_name: String,
    pub release_url: String,
    pub download_url: Option<String>,
    pub release_notes: String,
    pub published_at: String,
}

pub fn normalize_version(raw: &str) -> String {
    let cleaned = raw.trim();
    let stripped = if cleaned.starts_with('v') || cleaned.starts_with('V') {
        &cleaned[1..]
    } else {
        cleaned
    };
    stripped.trim().to_string()
}

/// (số, có-phải-prerelease) — port `parse_version`.
pub fn parse_version(raw: &str) -> Option<(Vec<u64>, bool)> {
    let normalized = normalize_version(raw);
    if normalized.is_empty() {
        return None;
    }
    let core_and_pre = normalized.split('+').next().unwrap_or("");
    let (core, pre) = match core_and_pre.split_once('-') {
        Some((c, p)) => (c, !p.is_empty()),
        None => (core_and_pre, false),
    };
    if core.is_empty() {
        return None;
    }
    let mut nums = Vec::new();
    for part in core.split('.') {
        if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        nums.push(part.parse::<u64>().ok()?);
    }
    Some((nums, pre))
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    let (Some((ln, lp)), Some((cn, cp))) = (parse_version(latest), parse_version(current)) else {
        return false;
    };
    let width = ln.len().max(cn.len());
    let pad = |v: &[u64]| {
        let mut out = v.to_vec();
        out.resize(width, 0);
        out
    };
    let (lp2, cp2) = (pad(&ln), pad(&cn));
    if lp2 != cp2 {
        return lp2 > cp2;
    }
    cp && !lp
}

pub fn is_safe_release_url(url: &str) -> bool {
    let cleaned = url.trim();
    let Some(rest) = cleaned.strip_prefix("https://").or_else(|| {
        cleaned
            .to_lowercase()
            .starts_with("https://")
            .then(|| &cleaned[8..])
    }) else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("").to_lowercase();
    let host = host.split(':').next().unwrap_or("");
    host == "github.com" || host.ends_with(".github.com") || host.ends_with(".githubusercontent.com")
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: Option<String>,
    browser_download_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: Option<String>,
    name: Option<String>,
    html_url: Option<String>,
    body: Option<String>,
    published_at: Option<String>,
    draft: Option<bool>,
    prerelease: Option<bool>,
    assets: Option<Vec<GhAsset>>,
}

fn select_installer_asset_url(assets: &[GhAsset]) -> Option<String> {
    let mut fallback: Option<String> = None;
    for asset in assets {
        let name = asset.name.as_deref().unwrap_or("").trim();
        let url = asset.browser_download_url.as_deref().unwrap_or("").trim();
        if !name.to_lowercase().ends_with(".exe") || !is_safe_release_url(url) {
            continue;
        }
        let lower = name.to_lowercase();
        if lower.contains("setup") || lower.contains("duckchess") {
            return Some(url.to_string());
        }
        if fallback.is_none() {
            fallback = Some(url.to_string());
        }
    }
    fallback
}

fn valid_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let ok = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    };
    matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), None) if ok(a) && ok(b))
}

pub fn parse_release_payload(
    payload: &serde_json::Value,
    current_version: &str,
    repo: &str,
) -> Option<UpdateInfo> {
    let rel: GhRelease = serde_json::from_value(payload.clone()).ok()?;
    if rel.draft.unwrap_or(false) || rel.prerelease.unwrap_or(false) {
        return None;
    }
    let tag_name = rel.tag_name.clone().unwrap_or_default().trim().to_string();
    let release_name = rel
        .name
        .clone()
        .unwrap_or_else(|| tag_name.clone())
        .trim()
        .to_string();
    let latest_raw = if !tag_name.is_empty() { tag_name.clone() } else { release_name.clone() };
    if latest_raw.is_empty() || !is_newer_version(&latest_raw, current_version) {
        return None;
    }
    let latest_version = normalize_version(&latest_raw);
    let current_normalized = normalize_version(current_version);
    let current_normalized = if current_normalized.is_empty() {
        current_version.trim().to_string()
    } else {
        current_normalized
    };
    let html_url = rel.html_url.clone().unwrap_or_default();
    let release_url = if is_safe_release_url(&html_url) {
        html_url.trim().to_string()
    } else if valid_repo(repo) {
        format!("https://github.com/{repo}/releases/latest")
    } else {
        return None;
    };
    let download_url = rel.assets.as_ref().and_then(|a| select_installer_asset_url(a));
    let release_notes: String = rel
        .body
        .clone()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(MAX_RELEASE_NOTES_CHARS)
        .collect();
    Some(UpdateInfo {
        current_version: current_normalized,
        latest_version: latest_version.clone(),
        tag_name: if tag_name.is_empty() { format!("v{latest_version}") } else { tag_name },
        release_name: if release_name.is_empty() { format!("v{latest_version}") } else { release_name },
        release_url,
        download_url,
        release_notes,
        published_at: rel.published_at.unwrap_or_default().trim().to_string(),
    })
}

/// Truy vấn GitHub API lấy bản phát hành mới nhất. Lỗi trả về chuỗi tiếng Việt như bản gốc.
pub fn fetch_latest_release(repo: &str, current_version: &str, timeout_sec: f64) -> Result<Option<UpdateInfo>, String> {
    let cleaned = repo.trim();
    if !valid_repo(cleaned) {
        return Err("Cấu hình kho GitHub không hợp lệ.".to_string());
    }
    let url = format!("https://api.github.com/repos/{cleaned}/releases/latest");
    let agent_version = {
        let v = normalize_version(current_version);
        if v.is_empty() { "dev".to_string() } else { v }
    };
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs_f64(timeout_sec.clamp(1.0, 30.0))))
        .user_agent(&format!("duckchess/{agent_version}"))
        .build()
        .new_agent();
    let resp = match agent.get(&url).header("Accept", "application/vnd.github+json").call() {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(code)) => {
            return Err(match code {
                403 | 429 => "GitHub API đang giới hạn lượt truy cập, vui lòng thử lại sau.".to_string(),
                404 => "Chưa tìm thấy bản phát hành nào trên GitHub.".to_string(),
                _ => format!("GitHub trả về mã lỗi HTTP {code}."),
            })
        }
        Err(_) => return Err("Không thể kết nối tới GitHub để kiểm tra cập nhật.".to_string()),
    };
    let mut bytes: Vec<u8> = Vec::new();
    {
        use std::io::Read;
        let mut limited = resp.into_body().into_reader().take((MAX_RESPONSE_BYTES + 1) as u64);
        if limited.read_to_end(&mut bytes).is_err() {
            return Err("Không thể đọc phản hồi từ GitHub.".to_string());
        }
    }
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err("Phản hồi từ GitHub vượt quá kích thước cho phép.".to_string());
    }
    let payload: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|_| "Dữ liệu phản hồi từ GitHub không hợp lệ.".to_string())?;
    Ok(parse_release_payload(&payload, current_version, cleaned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(is_newer_version("v1.2.1", "1.2.0"));
        assert!(!is_newer_version("1.2.0", "1.2.0"));
        assert!(is_newer_version("1.2.0", "1.2.0-beta.1"));
        assert!(!is_newer_version("1.2.0-beta.1", "1.2.0"));
        assert!(is_newer_version("v2", "1.9.9"));
        assert!(!is_newer_version("abc", "1.0"));
        assert_eq!(normalize_version("  V1.2 "), "1.2");
    }

    #[test]
    fn safe_url() {
        assert!(is_safe_release_url("https://github.com/duckconvitt/duckchess/releases/tag/v1"));
        assert!(is_safe_release_url("https://objects.githubusercontent.com/x"));
        assert!(!is_safe_release_url("http://github.com/x"));
        assert!(!is_safe_release_url("https://evilgithub.com/x"));
        assert!(!is_safe_release_url("https://github.com.evil.com/x"));
    }

    #[test]
    fn payload_parse() {
        let payload = serde_json::json!({
            "tag_name": "v1.3.0", "name": "1.3.0", "draft": false, "prerelease": false,
            "html_url": "https://github.com/duckconvitt/duckchess/releases/tag/v1.3.0",
            "body": "notes", "published_at": "2026-01-01T00:00:00Z",
            "assets": [
                {"name": "duckchess-Setup.exe", "browser_download_url": "https://github.com/x/duckchess-Setup.exe"},
                {"name": "other.exe", "browser_download_url": "https://github.com/x/other.exe"}
            ]
        });
        let info = parse_release_payload(&payload, "1.2.1", "duckconvitt/duckchess").unwrap();
        assert_eq!(info.latest_version, "1.3.0");
        assert_eq!(info.download_url.as_deref(), Some("https://github.com/x/duckchess-Setup.exe"));
        assert!(parse_release_payload(&payload, "1.3.0", "duckconvitt/duckchess").is_none());
    }
}
