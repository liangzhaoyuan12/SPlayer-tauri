use std::collections::HashMap;

use axum::body::Bytes;
use axum::http::{HeaderMap, Uri};

/// Merge URL query parameters and POST body parameters (JSON / form-urlencoded).
/// Mirrors the Node server behavior: body overrides query.
pub fn merged_params(headers: &HeaderMap, uri: &Uri, body: &Bytes) -> HashMap<String, String> {
    let mut params: HashMap<String, String> = HashMap::new();
    if let Some(query) = uri.query() {
        for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
            params.insert(k.into_owned(), v.into_owned());
        }
    }
    if !body.is_empty() {
        let content_type = headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if content_type.contains("application/json") {
            if let Ok(serde_json::Value::Object(map)) =
                serde_json::from_slice::<serde_json::Value>(body)
            {
                for (k, v) in map {
                    let s = match v {
                        serde_json::Value::String(s) => s,
                        other => other.to_string(),
                    };
                    params.insert(k, s);
                }
            }
        } else if let Ok(pairs) =
            serde_urlencoded::from_bytes::<Vec<(String, String)>>(body)
        {
            for (k, v) in pairs {
                params.insert(k, v);
            }
        }
    }
    params
}

/// Read a query parameter from the raw Uri without decoding the whole query into a struct.
pub fn query_param(uri: &Uri, key: &str) -> Option<String> {
    let query = uri.query()?;
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        if k == key {
            return Some(v.into_owned());
        }
    }
    None
}

pub fn now_ms() -> u64 {
    crate::state::now_ms()
}

/// JS encodeURIComponent-compatible percent encoding.
pub fn encode_uri_component(input: &str) -> String {
    const UNRESERVED: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.!~*'()";
    let mut out = String::with_capacity(input.len() * 2);
    for byte in input.as_bytes() {
        if UNRESERVED.contains(byte) {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}
