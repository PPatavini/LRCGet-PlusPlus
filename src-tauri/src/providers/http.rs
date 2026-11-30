//! Small HTTP/JSON helpers shared by the providers.

use anyhow::{anyhow, Result};
use serde_json::Value;
use std::sync::OnceLock;
use std::time::Duration;

pub const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

/// Shared client without cookie store (cookies are passed explicitly when needed).
pub fn client() -> &'static reqwest::Client {
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(BROWSER_UA)
            .build()
            .expect("Failed to build provider HTTP client")
    })
}

/// A fresh client with its own cookie jar (Spotify login flow, Deezer session).
pub fn cookie_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(BROWSER_UA)
        .cookie_store(true)
        .build()?)
}

/// Send a request and decode JSON, turning HTTP errors into readable messages.
pub async fn send_json(provider: &str, request: reqwest::RequestBuilder) -> Result<Value> {
    let response = request
        .send()
        .await
        .map_err(|e| anyhow!("{provider}: network error: {}", e.without_url()))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| anyhow!("{provider}: failed to read response: {}", e.without_url()))?;
    if !status.is_success() {
        let preview: String = text.chars().take(200).collect();
        return Err(HttpStatusError {
            provider: provider.to_owned(),
            status: status.as_u16(),
            body: preview,
        }
        .into());
    }
    serde_json::from_str(text.trim()).map_err(|e| anyhow!("{provider}: invalid JSON response: {e}"))
}

#[derive(Debug)]
pub struct HttpStatusError {
    pub provider: String,
    pub status: u16,
    pub body: String,
}

impl std::fmt::Display for HttpStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hint = match self.status {
            401 | 403 => " (check the credentials in LRCGet++ settings)",
            404 => " (not found)",
            429 => " (rate limited, retry later)",
            _ => "",
        };
        write!(f, "{}: HTTP {}{}: {}", self.provider, self.status, hint, self.body)
    }
}

impl std::error::Error for HttpStatusError {}

pub fn status_of(error: &anyhow::Error) -> Option<u16> {
    error.downcast_ref::<HttpStatusError>().map(|e| e.status)
}

// ---- JSON accessors -------------------------------------------------------

pub fn str_at(v: &Value, pointer: &str) -> Option<String> {
    match v.pointer(pointer)? {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub fn f64_at(v: &Value, pointer: &str) -> Option<f64> {
    match v.pointer(pointer)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

pub fn u32_at(v: &Value, pointer: &str) -> Option<u32> {
    f64_at(v, pointer).filter(|n| *n >= 0.0).map(|n| n as u32)
}

pub fn bool_at(v: &Value, pointer: &str) -> Option<bool> {
    match v.pointer(pointer)? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => Some(n.as_i64().unwrap_or(0) != 0),
        _ => None,
    }
}

pub fn array_at<'a>(v: &'a Value, pointer: &str) -> &'a [Value] {
    v.pointer(pointer)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Join the `name` field of an artists array.
pub fn join_names(v: &Value, pointer: &str, field: &str) -> Option<String> {
    let names: Vec<String> = array_at(v, pointer)
        .iter()
        .filter_map(|a| a.get(field).and_then(Value::as_str).map(str::to_owned))
        .collect();
    if names.is_empty() {
        None
    } else {
        Some(names.join(", "))
    }
}

/// Decode the handful of HTML entities that appear in lyrics markup.
pub fn decode_entities(s: &str) -> String {
    let mut out = s
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ");
    // Numeric entities
    let re = regex::Regex::new(r"&#(x?)([0-9a-fA-F]+);").unwrap();
    out = re
        .replace_all(&out, |caps: &regex::Captures| {
            let radix = if &caps[1] == "x" { 16 } else { 10 };
            u32::from_str_radix(&caps[2], radix)
                .ok()
                .and_then(char::from_u32)
                .map(String::from)
                .unwrap_or_default()
        })
        .into_owned();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accessors() {
        let v = json!({"a": {"b": "x", "n": 3, "s": "4.5", "t": 1}, "arr": [{"name": "A"}, {"name": "B"}]});
        assert_eq!(str_at(&v, "/a/b").as_deref(), Some("x"));
        assert_eq!(str_at(&v, "/a/n").as_deref(), Some("3"));
        assert_eq!(f64_at(&v, "/a/s"), Some(4.5));
        assert_eq!(bool_at(&v, "/a/t"), Some(true));
        assert_eq!(join_names(&v, "/arr", "name").as_deref(), Some("A, B"));
        assert!(array_at(&v, "/missing").is_empty());
    }

    #[test]
    fn decodes_entities() {
        assert_eq!(decode_entities("Rock &amp; Roll &#39;n&#x27; &lt;3"), "Rock & Roll 'n' <3");
    }
}
