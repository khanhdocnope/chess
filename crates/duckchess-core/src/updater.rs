//! Kiểm tra bản phát hành mới trên GitHub Releases.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

const MAX_RESPONSE_BYTES: u64 = 262_144;
const MAX_RELEASE_NOTES_CHARS: usize = 2_000;

#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct UpdateCheckError(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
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
    let c = raw.trim();
    let c = c.strip_prefix(['v', 'V']).unwrap_or(c);
    c.trim().to_string()
}

fn is_repo(s: &str) -> bool {
    let ok = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
    let mut it = s.split('/');
    matches!((it.next(), it.next(), it.next()), (Some(a), Some(b), None) if ok(a) && ok(b))
}

/// `(các số, là bản tiền phát hành)`
pub fn parse_version(raw: &str) -> Option<(Vec<u64>, bool)> {
    let normalized = normalize_version(raw);
    if normalized.is_empty() {
        return None;
    }
    let core_and_pre = normalized.split('+').next().unwrap_or("");
    let (core, pre) = match core_and_pre.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (core_and_pre, None),
    };
    if let Some(p) = pre {
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
            return None;
        }
    }
    let mut nums = vec![];
    for part in core.split('.') {
        if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        nums.push(part.parse().ok()?);
    }
    Some((nums, pre.is_some()))
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    let (Some((mut l, lpre)), Some((mut c, cpre))) = (parse_version(latest), parse_version(current)) else {
        return false;
    };
    let w = l.len().max(c.len());
    l.resize(w, 0);
    c.resize(w, 0);
    if l != c {
        return l > c;
    }
    cpre && !lpre
}

pub fn is_safe_release_url(url: &str) -> bool {
    let u = url.trim();
    let Some(rest) = u.strip_prefix("https://").or_else(|| u.strip_prefix("HTTPS://")) else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host).split(':').next().unwrap_or("").to_lowercase();
    !host.is_empty()
        && (host == "github.com" || host.ends_with(".github.com") || host.ends_with(".githubusercontent.com"))
}

fn select_installer_asset_url(assets: &Value) -> Option<String> {
    let mut fallback: Option<String> = None;
    for a in assets.as_array()? {
        let name = a.get("name").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let url = a.get("browser_download_url").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let lower = name.to_lowercase();
        if !lower.ends_with(".exe") || !is_safe_release_url(&url) {
            continue;
        }
        if lower.contains("setup") || lower.contains("duckchess") {
            return Some(url);
        }
        fallback.get_or_insert(url);
    }
    fallback
}

pub fn parse_release_payload(payload: &Value, current_version: &str, repo: &str) -> Option<UpdateInfo> {
    let obj = payload.as_object()?;
    let truthy = |k: &str| obj.get(k).map(|v| v.as_bool().unwrap_or(!v.is_null())).unwrap_or(false);
    if truthy("draft") || truthy("prerelease") {
        return None;
    }
    let text = |k: &str| obj.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let tag_name = text("tag_name");
    let name = text("name");
    let release_name = if name.is_empty() { tag_name.clone() } else { name };
    let latest_raw = if tag_name.is_empty() { release_name.clone() } else { tag_name.clone() };
    if latest_raw.is_empty() || !is_newer_version(&latest_raw, current_version) {
        return None;
    }
    let latest_version = normalize_version(&latest_raw);
    let cur = normalize_version(current_version);
    let current_normalized = if cur.is_empty() { current_version.trim().to_string() } else { cur };
    let html_url = text("html_url");
    let release_url = if is_safe_release_url(&html_url) {
        html_url
    } else if is_repo(repo) {
        format!("https://github.com/{repo}/releases/latest")
    } else {
        return None;
    };
    let download_url = obj.get("assets").and_then(select_installer_asset_url);
    let release_notes: String = text("body").chars().take(MAX_RELEASE_NOTES_CHARS).collect();
    Some(UpdateInfo {
        current_version: current_normalized,
        tag_name: if tag_name.is_empty() { format!("v{latest_version}") } else { tag_name },
        release_name: if release_name.is_empty() { format!("v{latest_version}") } else { release_name },
        latest_version,
        release_url,
        download_url,
        release_notes,
        published_at: text("published_at"),
    })
}

pub fn fetch_latest_release(repo: &str, current_version: &str, timeout_sec: f64) -> Result<Option<UpdateInfo>, UpdateCheckError> {
    let repo = repo.trim();
    if !is_repo(repo) {
        return Err(UpdateCheckError("Cấu hình kho GitHub không hợp lệ.".into()));
    }
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let agent_version = {
        let v = normalize_version(current_version);
        if v.is_empty() { "dev".to_string() } else { v }
    };
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs_f64(timeout_sec)).build();
    let resp = agent
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .set("User-Agent", &format!("duckchess/{agent_version}"))
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(403 | 429, _) => {
                UpdateCheckError("GitHub API đang giới hạn lượt truy cập, vui lòng thử lại sau.".into())
            }
            ureq::Error::Status(404, _) => UpdateCheckError("Chưa tìm thấy bản phát hành nào trên GitHub.".into()),
            ureq::Error::Status(code, _) => UpdateCheckError(format!("GitHub trả về mã lỗi HTTP {code}.")),
            ureq::Error::Transport(_) => UpdateCheckError("Không thể kết nối tới GitHub để kiểm tra cập nhật.".into()),
        })?;
    let mut buf = Vec::new();
    resp.into_reader()
        .take(MAX_RESPONSE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| UpdateCheckError("Không thể kết nối tới GitHub để kiểm tra cập nhật.".into()))?;
    if buf.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(UpdateCheckError("Phản hồi từ GitHub vượt quá kích thước cho phép.".into()));
    }
    let payload: Value = serde_json::from_slice(&buf)
        .map_err(|_| UpdateCheckError("Dữ liệu phản hồi từ GitHub không hợp lệ.".into()))?;
    Ok(parse_release_payload(&payload, current_version, repo))
}

#[derive(Debug, Clone)]
pub enum UpdateEvent {
    Available(UpdateInfo, bool),
    UpToDate(String, bool),
    Failed(String, bool),
}

/// Bộ kiểm tra nền; kết quả gửi qua kênh `Sender<UpdateEvent>` (thay cho Qt Signal).
pub struct UpdateChecker {
    repo: String,
    current_version: String,
    timeout_sec: f64,
    checking: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
    tx: Sender<UpdateEvent>,
}

impl UpdateChecker {
    pub fn new(repo: &str, current_version: &str, timeout_sec: f64, tx: Sender<UpdateEvent>) -> Self {
        Self {
            repo: repo.into(),
            current_version: current_version.into(),
            timeout_sec,
            checking: Arc::new(AtomicBool::new(false)),
            closed: Arc::new(AtomicBool::new(false)),
            tx,
        }
    }

    pub fn check_async(&self, manual: bool) -> bool {
        if self.closed.load(Ordering::SeqCst) || self.checking.swap(true, Ordering::SeqCst) {
            return false;
        }
        let (repo, cur, t) = (self.repo.clone(), self.current_version.clone(), self.timeout_sec);
        let (checking, closed, tx) = (self.checking.clone(), self.closed.clone(), self.tx.clone());
        std::thread::Builder::new()
            .name("duckchess-update-checker".into())
            .spawn(move || {
                let ev = match fetch_latest_release(&repo, &cur, t) {
                    Err(e) => UpdateEvent::Failed(e.0, manual),
                    Ok(Some(info)) => UpdateEvent::Available(info, manual),
                    Ok(None) => {
                        let n = normalize_version(&cur);
                        UpdateEvent::UpToDate(if n.is_empty() { cur } else { n }, manual)
                    }
                };
                if !closed.load(Ordering::SeqCst) {
                    let _ = tx.send(ev);
                }
                checking.store(false, Ordering::SeqCst);
            })
            .ok();
        true
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn version_ordering() {
        assert!(is_newer_version("v1.3", "1.2"));
        assert!(is_newer_version("1.2.1", "1.2"));
        assert!(!is_newer_version("1.2.0", "1.2"));
        assert!(is_newer_version("1.2", "1.2-beta.1"));
        assert!(!is_newer_version("garbage", "1.2"));
    }

    #[test]
    fn safe_urls() {
        assert!(is_safe_release_url("https://github.com/a/b/releases"));
        assert!(is_safe_release_url("https://objects.githubusercontent.com/x"));
        assert!(!is_safe_release_url("http://github.com/x"));
        assert!(!is_safe_release_url("https://evilgithub.com/x"));
        assert!(!is_safe_release_url("https://github.com.evil.io/x"));
    }

    #[test]
    fn payload_parsing() {
        let p = json!({
            "tag_name": "v1.3", "name": "Bản 1.3", "html_url": "https://github.com/duckconvitt/duckchess/releases/tag/v1.3",
            "body": "ghi chú", "published_at": "2026-01-01T00:00:00Z",
            "assets": [{"name": "duckchess-Setup.exe", "browser_download_url": "https://github.com/x/y/releases/download/v1.3/duckchess-Setup.exe"}]
        });
        let info = parse_release_payload(&p, "1.2", "duckconvitt/duckchess").unwrap();
        assert_eq!(info.latest_version, "1.3");
        assert!(info.download_url.is_some());
        assert!(parse_release_payload(&json!({"tag_name":"v1.3","draft":true}), "1.2", "a/b").is_none());
        assert!(parse_release_payload(&p, "1.3", "a/b").is_none());
    }
}
