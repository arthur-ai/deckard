//! What the SIEM connectors share: the TLS they trust a server by, and turning result
//! rows into records. Port of `discovery/siem/` and `discovery/address.py`.

pub mod records;
pub mod tls;

use serde_json::Value;

/// `retry.backoff_seconds`: Retry-After (capped at 30 s), else jitter over a doubling
/// window.
pub fn backoff(attempt: u32, retry_after: Option<&str>) -> std::time::Duration {
    if let Some(s) = retry_after.and_then(|r| r.trim().parse::<f64>().ok()).filter(|s| s.is_finite() && *s >= 0.0) {
        return std::time::Duration::from_secs_f64(s.min(30.0));
    }
    let window = 2f64.powi(attempt as i32 - 1).min(30.0);
    std::time::Duration::from_secs_f64(rand::random::<f64>() * window)
}

/// `RETRY_STATUSES`.
pub const RETRY_STATUSES: &[u16] = &[429, 500, 502, 503, 504];

/// `str(value)` of a JSON value as Python holds it.
pub fn py_str(v: &Value) -> String {
    crate::google_http::py_str(v)
}

/// The scheme of a URL that is not https, as the "must be https" errors name it:
/// `repr(url.split('://', 1)[0] or url)`.
pub fn scheme_repr(url: &str) -> String {
    let scheme = url.split("://").next().unwrap_or_default();
    deckard_core::py::repr(if scheme.is_empty() { url } else { scheme })
}
