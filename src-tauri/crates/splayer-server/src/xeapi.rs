//! Rust implementation of NetEase Cloud Music's `xeapi` protocol
//! (public key bootstrap, anonymous token bootstrap, request encryption,
//! encrypted response decryption and session key reuse).
//!
//! Mirrors the official Node.js implementation from
//! `@neteasecloudmusicapienhanced/api` (generateConfig / register_xeapikey /
//! util/crypto.js / util/request.js), since `ncm-api-rs` 0.1.0 does not
//! implement xeapi yet.

use std::io::Read;
use std::sync::LazyLock;
use std::time::Duration;

use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyInit};
use aes::{Aes128, Aes192, Aes256};
use aes_gcm::aead::Aead;
use aes_gcm::{Aes128Gcm, KeyInit as AesGcmKeyInit};
use aes_gcm::aead::consts::U12;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use hmac::{Hmac, Mac};
use md5::{Digest as Md5Digest, Md5};
use rand::Rng;
use rand::RngCore;
use serde_json::{json, Value};
use sha2::Sha256;
use tokio::sync::{Mutex, RwLock};
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret};

use crate::http_util::encode_uri_component;
use crate::state::now_ms;

type HmacSha256 = Hmac<Sha256>;

const API_DOMAIN: &str = "https://interface.music.163.com";
const XEAPI_DOMAIN: &str = "https://interface3.music.163.com";

const XEAPI_STATIC_KEY_HEX: &str =
    "ab1d5a430f6bb04a3f01e81ddd72bd916d5ce591248ac128714806d7f8fb1b84";
const EAPI_KEY: &[u8] = b"e82ckenh8dichen8";
const XEAPI_SIGN_KEY: &str =
    "mUHCwVNWJbunMqAHf5MImuirT6plvs6VSFW62MGHstFQxhBGdEoIhLItH3djc4+FB/OKty3+lL2rGeoFBpVe5g==";
const XEAPI_UA: &str = "NeteaseMusic/9.5.61.260802021928(9005061);Dalvik/2.1.0 (Linux; U; Android 12; HBN-AL00 Build/cd737a2.0)";
const ID_XOR_KEY: &str = "3go8&$8*3*3h0k(2)2";

static STATIC_KEY: LazyLock<Vec<u8>> = LazyLock::new(|| {
    hex::decode(XEAPI_STATIC_KEY_HEX).expect("valid static key")
});

#[derive(Clone, Debug)]
pub struct XeapiPublicKey {
    pub public_key: String,
    pub sk: String,
    pub version: String,
    pub next_update_time: Value,
}

#[derive(Clone, Debug)]
struct XeapiInner {
    device_id: String,
    public_key: Option<XeapiPublicKey>,
    anonymous_token: Option<String>,
    anonymous_attempted: bool,
    session_id: String,
    session_key: String,
}

#[derive(Clone, Debug)]
struct XeapiSnapshot {
    device_id: String,
    public_key: String,
    sk: String,
    version: String,
    anonymous_token: Option<String>,
    session_id: String,
    session_key: String,
}

impl XeapiInner {
    fn snapshot(&self) -> Option<XeapiSnapshot> {
        let key = self.public_key.as_ref()?;
        Some(XeapiSnapshot {
            device_id: self.device_id.clone(),
            public_key: key.public_key.clone(),
            sk: key.sk.clone(),
            version: key.version.clone(),
            anonymous_token: self.anonymous_token.clone(),
            session_id: self.session_id.clone(),
            session_key: self.session_key.clone(),
        })
    }
}

pub struct XeapiResponse {
    pub body: Value,
    pub cookies: Vec<String>,
}

pub struct XeapiClient {
    state: RwLock<XeapiInner>,
    init_lock: Mutex<()>,
    anon_lock: Mutex<()>,
}

impl Default for XeapiClient {
    fn default() -> Self {
        Self::new()
    }
}

impl XeapiClient {
    pub fn new() -> Self {
        Self {
            state: RwLock::new(XeapiInner {
                device_id: generate_device_id(),
                public_key: None,
                anonymous_token: load_anonymous_token(),
                anonymous_attempted: false,
                session_id: String::new(),
                session_key: String::new(),
            }),
            init_lock: Mutex::new(()),
            anon_lock: Mutex::new(()),
        }
    }

    pub async fn device_id(&self) -> String {
        self.state.read().await.device_id.clone()
    }

    pub async fn has_public_key(&self) -> bool {
        self.state.read().await.public_key.is_some()
    }

    /// Cached anonymous MUSIC_A token, if an anonymous registration has succeeded.
    pub async fn anonymous_token(&self) -> Option<String> {
        self.state.read().await.anonymous_token.clone()
    }

    /// Fetch and cache the xeapi public key (no anonymous token bootstrap).
    pub async fn ensure_public_key(&self, http: &reqwest::Client) -> Result<(), String> {
        if self.has_public_key().await {
            return Ok(());
        }
        let _guard = self.init_lock.lock().await;
        if self.has_public_key().await {
            return Ok(());
        }
        let (device_id, current_version) = {
            let state = self.state.read().await;
            (
                state.device_id.clone(),
                state
                    .public_key
                    .as_ref()
                    .map(|k| k.version.clone())
                    .unwrap_or_default(),
            )
        };
        let public_key = fetch_xeapi_public_key(http, &device_id, &current_version).await?;
        let mut state = self.state.write().await;
        state.public_key = Some(public_key);
        Ok(())
    }

    /// Ensure the xeapi public key (and, best-effort, anonymous token) is loaded.
    pub async fn ensure_ready(&self, http: &reqwest::Client) -> Result<(), String> {
        self.ensure_public_key(http).await?;
        let need_anon = {
            let state = self.state.read().await;
            !state.anonymous_attempted && state.anonymous_token.is_none()
        };
        if !need_anon {
            return Ok(());
        }
        let _guard = self.anon_lock.lock().await;
        let need_anon = {
            let state = self.state.read().await;
            !state.anonymous_attempted && state.anonymous_token.is_none()
        };
        if !need_anon {
            return Ok(());
        }
        {
            self.state.write().await.anonymous_attempted = true;
        }
        let Some(mut snapshot) = ({ self.state.read().await.snapshot() }) else {
            return Ok(());
        };
        let mut last_error: Option<String> = None;
        // Some residential IPs get HTTP 200 + `{code: 400}` from NetEase's
        // anonymous registration endpoint. Retry with random CN egress IPs.
        let mut attempts: Vec<Option<String>> = vec![None];
        for _ in 0..4 {
            attempts.push(Some(ncm_api_rs::util::ip::generate_random_chinese_ip()));
        }
        for ip in attempts {
            snapshot.device_id = generate_device_id();
            let username = encode_anonimous_username(&snapshot.device_id);
            let fields = vec![("username".to_string(), username)];
            match self
                .send_with_snapshot(
                    http,
                    &snapshot,
                    "/api/register/anonimous",
                    &fields,
                    None,
                    ip.as_deref(),
                )
                .await
            {
                Ok(resp) => {
                    if value_to_i64(resp.body.get("code")) == Some(200) {
                        if let Some(token) = extract_cookie_value(&resp.cookies, "MUSIC_A") {
                            {
                                let mut state = self.state.write().await;
                                state.anonymous_token = Some(token.clone());
                            }
                            save_anonymous_token(&token);
                            return Ok(());
                        }
                        last_error = Some("MUSIC_A missing from register response".to_string());
                    } else {
                        last_error = Some(format!(
                            "code {}",
                            resp.body.get("code").cloned().unwrap_or(Value::Null)
                        ));
                    }
                }
                Err(error) => last_error = Some(error),
            }
        }
        eprintln!(
            "[server] xeapi anonymous token init failed: {}",
            last_error.unwrap_or_default()
        );
        Ok(())
    }

    /// Send an xeapi request. `http` is used for both the key bootstrap and the request.
    pub async fn request(
        &self,
        http: &reqwest::Client,
        path: &str,
        data: &[(String, String)],
        user_cookie: Option<&str>,
        real_ip: Option<&str>,
    ) -> Result<XeapiResponse, String> {
        self.ensure_ready(http).await?;
        let snapshot = self
            .state
            .read()
            .await
            .snapshot()
            .ok_or_else(|| "xeapi public key is missing".to_string())?;
        self.send_with_snapshot(http, &snapshot, path, data, user_cookie, real_ip)
            .await
    }

    /// Equivalent of the Node `register_anonimous` module: fetches a fresh
    /// anonymous token and returns the response body (with `cookie` joined).
    pub async fn register_anonimous(
        &self,
        http: &reqwest::Client,
        user_cookie: Option<&str>,
        real_ip: Option<&str>,
    ) -> Result<XeapiResponse, String> {
        self.ensure_public_key(http).await?;
        let mut snapshot = self
            .state
            .read()
            .await
            .snapshot()
            .ok_or_else(|| "xeapi public key is missing".to_string())?;
        let mut attempts: Vec<Option<String>> = vec![real_ip.map(str::to_string)];
        if real_ip.is_none() {
            for _ in 0..4 {
                attempts.push(Some(ncm_api_rs::util::ip::generate_random_chinese_ip()));
            }
        }
        let mut last_resp: Option<XeapiResponse> = None;
        for ip in attempts {
            // register_anonimous generates a fresh device id on every call in Node.
            snapshot.device_id = generate_device_id();
            let username = encode_anonimous_username(&snapshot.device_id);
            let fields = vec![("username".to_string(), username)];
            let mut resp = self
                .send_with_snapshot(
                    http,
                    &snapshot,
                    "/api/register/anonimous",
                    &fields,
                    user_cookie,
                    ip.as_deref(),
                )
                .await?;
            if value_to_i64(resp.body.get("code")) == Some(200) {
                if let Some(token) = extract_cookie_value(&resp.cookies, "MUSIC_A") {
                    {
                        let mut state = self.state.write().await;
                        state.anonymous_token = Some(token.clone());
                    }
                    save_anonymous_token(&token);
                }
                if let Some(map) = resp.body.as_object_mut() {
                    map.insert("cookie".to_string(), json!(resp.cookies.join(";")));
                }
                return Ok(resp);
            }
            last_resp = Some(resp);
        }
        Ok(last_resp.unwrap_or(XeapiResponse {
            body: json!({ "code": 400 }),
            cookies: vec![],
        }))
    }

    async fn send_with_snapshot(
        &self,
        http: &reqwest::Client,
        snap: &XeapiSnapshot,
        path: &str,
        data: &[(String, String)],
        user_cookie: Option<&str>,
        real_ip: Option<&str>,
    ) -> Result<XeapiResponse, String> {
        let mut cookies: Vec<(String, String)> = Vec::new();
        if let Some(cookie) = user_cookie {
            for part in cookie.split(';') {
                if let Some((k, v)) = part.split_once('=') {
                    let key = k.trim();
                    if !key.is_empty() {
                        set_cookie(&mut cookies, key, v.trim());
                    }
                }
            }
        }

        let os_in = get_cookie(&cookies, "os").unwrap_or_else(|| "pc".to_string());
        let (default_os, default_appver, default_osver, default_channel) = match os_in.as_str() {
            "linux" => ("linux", "1.2.1.0428", "Deepin 20.9", "netease"),
            "android" => ("android", "8.20.20.231215173437", "14", "xiaomi"),
            "iPhone OS" | "iphone" => ("iPhone OS", "9.0.90", "16.2", "distribution"),
            "osx" => ("osx", "3.1.10.5100", "15.5", "netease"),
            _ => (
                "pc",
                "3.1.17.204416",
                "Microsoft-Windows-10-Professional-build-19045-64bit",
                "netease",
            ),
        };

        let nuid = random_hex(16);
        let now = now_ms();
        let wncmid = format!(
            "{}.{}.01.0",
            random_lowercase(6),
            now
        );
        add_cookie_if_absent(&mut cookies, "__remember_me", "true");
        add_cookie_if_absent(&mut cookies, "ntes_kaola_ad", "1");
        add_cookie_if_absent(&mut cookies, "_ntes_nuid", &nuid);
        add_cookie_if_absent(&mut cookies, "_ntes_nnid", &format!("{nuid},{now}"));
        add_cookie_if_absent(&mut cookies, "WNMCID", &wncmid);
        add_cookie_if_absent(&mut cookies, "WEVNSM", "1.0.0");
        add_cookie_if_absent(&mut cookies, "osver", default_osver);
        add_cookie_if_absent(&mut cookies, "deviceId", &snap.device_id);
        add_cookie_if_absent(&mut cookies, "os", default_os);
        add_cookie_if_absent(&mut cookies, "channel", default_channel);
        add_cookie_if_absent(&mut cookies, "appver", default_appver);

        // xeapi specific overrides (mirrors util/request.js case 'xeapi').
        let cookie_os = get_cookie(&cookies, "os").unwrap_or_else(|| "pc".to_string());
        let cookie_appver = get_cookie(&cookies, "appver").unwrap_or_default();
        let cookie_osver = get_cookie(&cookies, "osver").unwrap_or_default();
        let xeapi_os = if cookie_os == "android" {
            cookie_os.as_str()
        } else {
            "android"
        };
        let xeapi_appver = if cookie_os == "android" && !cookie_appver.is_empty() {
            cookie_appver
        } else {
            "9.1.65".to_string()
        };
        let xeapi_osver = if cookie_os == "android" && !cookie_osver.is_empty() {
            cookie_osver
        } else {
            "16".to_string()
        };
        let xeapi_buildver = get_cookie(&cookies, "buildver").unwrap_or_else(|| {
            let now_str = now.to_string();
            now_str.chars().take(10).collect()
        });
        let device_id = get_cookie(&cookies, "deviceId").unwrap_or_else(|| snap.device_id.clone());
        let sdevice_id = get_cookie(&cookies, "sDeviceId").unwrap_or_else(|| device_id.clone());

        set_cookie(&mut cookies, "os", xeapi_os);
        set_cookie(&mut cookies, "osver", &xeapi_osver);
        set_cookie(&mut cookies, "appver", &xeapi_appver);
        set_cookie(&mut cookies, "buildver", &xeapi_buildver);
        set_cookie(&mut cookies, "deviceId", &device_id);
        set_cookie(&mut cookies, "sDeviceId", &sdevice_id);

        let music_u = get_cookie(&cookies, "MUSIC_U");
        if music_u.is_none() && get_cookie(&cookies, "MUSIC_A").is_none() {
            if let Some(token) = snap.anonymous_token.as_ref().filter(|t| !t.is_empty()) {
                set_cookie(&mut cookies, "MUSIC_A", token);
            }
        }
        let cookie_header = cookies
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");

        let mut content_fields: Vec<(String, String)> = data
            .iter()
            .filter(|(k, _)| k != "e_r")
            .cloned()
            .collect();
        if content_fields.is_empty() {
            content_fields.clear();
        }
        let content = if content_fields.is_empty() {
            None
        } else {
            Some(
                serde_urlencoded::to_string(&content_fields)
                    .map_err(|e| format!("encode xeapi body failed: {e}"))?,
            )
        };

        let mut fields = serde_json::Map::new();
        if let Some(content) = content {
            if !content.is_empty() {
                fields.insert("content".to_string(), json!(content));
            }
        }
        fields.insert("queryString".to_string(), json!("e_r=true"));
        let plaintext = serde_json::to_string(&Value::Object(fields))
            .map_err(|e| format!("encode xeapi plaintext failed: {e}"))?;

        let active_session_key = if snap.session_key.is_empty() {
            None
        } else {
            Some(snap.session_key.as_bytes().to_vec())
        };
        let use_session = active_session_key.is_some();
        let dynamic_key = match active_session_key {
            Some(key) => key,
            None => {
                let mut key = vec![0u8; 16];
                rand::thread_rng().fill_bytes(&mut key);
                key
            }
        };

        // C = AES-ECB(dynamicKey, midTransform(AES-ECB(staticKey, plaintext)))
        let inner = aes_ecb_encrypt(&STATIC_KEY, plaintext.as_bytes())?;
        let transformed = mid_transform(&inner);
        let c_bytes = aes_ecb_encrypt(&dynamic_key, &transformed)?;
        let c_value = URL_SAFE_NO_PAD.encode(&c_bytes);

        // S = X25519 ephemeral public key + IV + AES-128-GCM ciphertext/tag
        let peer_raw = STANDARD
            .decode(&snap.public_key)
            .map_err(|e| format!("invalid xeapi public key: {e}"))?;
        let (ephemeral_public, shared_secret) = x25519_exchange(&peer_raw)?;
        let aes_key = derive_x25519_aes_key(&shared_secret, &ephemeral_public);
        let mut iv = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut iv);
        let gcm = Aes128Gcm::new_from_slice(&aes_key)
            .map_err(|_| "invalid xeapi gcm key".to_string())?;
        let nonce: aes_gcm::Nonce<U12> = iv.into();
        let s_plaintext = format!(
            "{}|{}|{}",
            STANDARD.encode(&dynamic_key),
            xeapi_os,
            snap.sk
        );
        let encrypted_s = gcm
            .encrypt(&nonce, s_plaintext.as_bytes())
            .map_err(|e| format!("xeapi s encrypt failed: {e}"))?;
        let mut s_bytes = Vec::with_capacity(32 + 12 + encrypted_s.len());
        s_bytes.extend_from_slice(&ephemeral_public);
        s_bytes.extend_from_slice(&iv);
        s_bytes.extend_from_slice(&encrypted_s);
        let s_value = STANDARD.encode(&s_bytes);

        // R = AES-ECB(staticKey, "{version}|{sessionId if session active}")
        let r_plaintext = format!(
            "{}|{}",
            snap.version,
            if use_session {
                snap.session_id.as_str()
            } else {
                ""
            }
        );
        let r_value = STANDARD.encode(aes_ecb_encrypt(&STATIC_KEY, r_plaintext.as_bytes())?);

        let form_body = serde_urlencoded::to_string([
            ("C", c_value.as_str()),
            ("S", s_value.as_str()),
            ("R", r_value.as_str()),
        ])
        .map_err(|e| format!("encode xeapi form failed: {e}"))?;

        let url = format!(
            "{}/xeapi/{}",
            XEAPI_DOMAIN,
            path.strip_prefix("/api/").unwrap_or(path)
        );
        let mut req = http
            .post(&url)
            .header("User-Agent", XEAPI_UA)
            .header("X-Client-Enc-State", "ENCRYPTED")
            .header("x-aeapi", "true")
            .header(
                "content-type",
                "application/x-www-form-urlencoded;charset=utf-8",
            )
            .header("x-deviceid", &device_id)
            .header("x-os", xeapi_os)
            .header("x-osver", &xeapi_osver)
            .header("x-appver", &xeapi_appver)
            .header("x-sdeviceid", &sdevice_id)
            .header("x-buildver", &xeapi_buildver)
            .header("Cookie", &cookie_header)
            .body(form_body)
            .timeout(Duration::from_secs(30));
        if let Some(music_u) = music_u {
            req = req.header("x-music-u", music_u);
        }
        if let Some(ip) = real_ip.filter(|ip| !ip.is_empty()) {
            req = req
                .header("X-Real-IP", ip)
                .header("X-Forwarded-For", ip);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| format!("xeapi request failed: {e}"))?;
        let status = resp.status();
        let resp_headers = resp.headers().clone();
        let body_bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("xeapi read response failed: {e}"))?
            .to_vec();

        let mut cookies_out = Vec::new();
        for value in resp_headers.get_all("set-cookie").iter() {
            if let Ok(text) = value.to_str() {
                cookies_out.push(clean_cookie(text));
            }
        }
        let ssid = resp_headers
            .get("x-encr-ssid")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let sskey = resp_headers
            .get("x-encr-sskey")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        if let (Some(id), Some(key)) = (ssid, sskey) {
            if !id.is_empty() && !key.is_empty() {
                let mut state = self.state.write().await;
                state.session_id = id;
                state.session_key = key;
            }
        }

        // Response body is AES-ECB(eapiKey) encrypted; may wrap gzip data.
        let decrypted = aes_ecb_decrypt(EAPI_KEY, &body_bytes).map_err(|e| {
            format!(
                "xeapi response decrypt failed (http {}): {e}",
                status.as_u16()
            )
        })?;
        let plain = if decrypted.len() >= 2 && decrypted[0] == 0x1f && decrypted[1] == 0x8b {
            let mut out = Vec::new();
            flate2::read::GzDecoder::new(decrypted.as_slice())
                .read_to_end(&mut out)
                .map_err(|e| format!("xeapi response gunzip failed: {e}"))?;
            out
        } else {
            decrypted
        };
        let body: Value = serde_json::from_slice(&plain)
            .map_err(|e| format!("xeapi response json invalid: {e}"))?;
        Ok(XeapiResponse {
            body,
            cookies: cookies_out,
        })
    }
}

fn anonymous_token_file() -> std::path::PathBuf {
    std::env::temp_dir().join("splayer_anonymous_token")
}

fn load_anonymous_token() -> Option<String> {
    for path in [
        anonymous_token_file(),
        std::env::temp_dir().join("anonymous_token"),
    ] {
        if let Ok(text) = std::fs::read_to_string(&path) {
            let token = text.trim().to_string();
            if !token.is_empty() && token.len() < 8192 {
                return Some(token);
            }
        }
    }
    None
}

fn save_anonymous_token(token: &str) {
    let _ = std::fs::write(anonymous_token_file(), token);
}

async fn fetch_xeapi_public_key(
    http: &reqwest::Client,
    device_id: &str,
    current_version: &str,
) -> Result<XeapiPublicKey, String> {
    let mut nonce = String::with_capacity(16);
    for _ in 0..16 {
        nonce.push(char::from(b'0' + rand::thread_rng().gen_range(0..10)));
    }
    let timestamp = now_ms().to_string();
    let signature = xeapi_sign(&timestamp, &nonce);
    let form = serde_urlencoded::to_string([
        ("appVersion", "9.5.61"),
        ("currentKeyVersion", current_version),
        ("deviceId", device_id),
        ("nonce", nonce.as_str()),
        ("os", "android"),
        ("requestType", "active"),
        ("signature", signature.as_str()),
        ("t1", ""),
        ("t2", ""),
        ("timestamp", timestamp.as_str()),
        ("uid", ""),
    ])
    .map_err(|e| format!("encode sk request failed: {e}"))?;
    let mut req = http
        .post(format!("{API_DOMAIN}/api/bsr/sk/get"))
        .header("User-Agent", XEAPI_UA)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form)
        .timeout(Duration::from_secs(15));
    if !device_id.is_empty() {
        req = req.header(
            "Cookie",
            format!("deviceId={}", encode_uri_component(device_id)),
        );
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("xeapi public key request failed: {e}"))?;
    let data: Value = resp
        .json()
        .await
        .map_err(|e| format!("xeapi public key response invalid: {e}"))?;
    if value_to_i64(data.get("code")) != Some(200) {
        return Err(format!("xeapi public key request failed: {data}"));
    }
    let payload = data
        .get("data")
        .ok_or_else(|| "xeapi public key response missing data".to_string())?;
    let encrypted = payload
        .get("encryptedData")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "xeapi public key response missing encryptedData".to_string())?;
    let resp_timestamp = value_to_string(payload.get("timestamp")).unwrap_or_default();
    let resp_signature = payload
        .get("signature")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if resp_signature.is_empty() || xeapi_sign(&resp_timestamp, &nonce) != resp_signature {
        return Err("xeapi public key response signature mismatch".to_string());
    }
    let cipher = STANDARD
        .decode(encrypted)
        .map_err(|e| format!("invalid xeapi encryptedData: {e}"))?;
    let plain = aes_ecb_decrypt(&STATIC_KEY, &cipher)?;
    let key_json: Value = serde_json::from_slice(&plain)
        .map_err(|e| format!("xeapi public key json invalid: {e}"))?;
    let public_key = key_json
        .get("publicKey")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "xeapi public key response missing publicKey".to_string())?
        .to_string();
    let sk = key_json
        .get("sk")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "xeapi public key response missing sk".to_string())?
        .to_string();
    if STANDARD.decode(&public_key).map(|b| b.len() != 32).unwrap_or(true) {
        return Err("xeapi public key has invalid length".to_string());
    }
    Ok(XeapiPublicKey {
        public_key,
        sk,
        version: value_to_string(key_json.get("version")).unwrap_or_default(),
        next_update_time: key_json.get("nextUpdateTime").cloned().unwrap_or(Value::Null),
    })
}

fn xeapi_sign(timestamp: &str, nonce: &str) -> String {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(XEAPI_SIGN_KEY.as_bytes())
        .expect("HMAC accepts any key length");
    mac.update(timestamp.as_bytes());
    mac.update(nonce.as_bytes());
    STANDARD.encode(mac.finalize().into_bytes())
}

fn x25519_exchange(peer_public: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    if peer_public.len() != 32 {
        return Err("invalid xeapi peer public key length".to_string());
    }
    let mut secret_bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut secret_bytes);
    let secret = StaticSecret::from(secret_bytes);
    let public = X25519PublicKey::from(&secret);
    let peer_arr: [u8; 32] = peer_public
        .try_into()
        .map_err(|_| "invalid peer key".to_string())?;
    let peer = X25519PublicKey::from(peer_arr);
    let shared = secret.diffie_hellman(&peer);
    Ok((public.as_bytes().to_vec(), shared.as_bytes().to_vec()))
}

fn derive_x25519_aes_key(shared_secret: &[u8], ephemeral_public: &[u8]) -> [u8; 16] {
    let zeros = [0u8; 32];
    let secret = if shared_secret.is_empty() {
        &zeros[..]
    } else {
        shared_secret
    };
    let prk = hmac_sha256(&zeros, secret);
    let mut msg = Vec::with_capacity(ephemeral_public.len() + 1);
    msg.extend_from_slice(ephemeral_public);
    msg.push(1);
    let full = hmac_sha256(&prk, &msg);
    let mut key = [0u8; 16];
    key.copy_from_slice(&full[..16]);
    key
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

fn mid_transform(cipher: &[u8]) -> Vec<u8> {
    let mut random = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut random);
    let xored: Vec<u8> = cipher
        .iter()
        .enumerate()
        .map(|(idx, byte)| byte ^ random[idx & 0x0f])
        .collect();
    let rot = if xored.is_empty() {
        0
    } else {
        ((random[0] as usize) & 0x0f) % xored.len()
    };
    let mut out = Vec::with_capacity(16 + xored.len());
    out.extend_from_slice(&random);
    out.extend_from_slice(&xored[rot..]);
    out.extend_from_slice(&xored[..rot]);
    out
}

fn pkcs7_pad(data: &[u8]) -> Vec<u8> {
    let pad = 16 - (data.len() % 16);
    let mut out = Vec::with_capacity(data.len() + pad);
    out.extend_from_slice(data);
    out.extend(std::iter::repeat(pad as u8).take(pad));
    out
}

fn pkcs7_unpad(mut data: Vec<u8>) -> Result<Vec<u8>, String> {
    let Some(&last) = data.last() else {
        return Err("empty plaintext".to_string());
    };
    let pad = last as usize;
    if pad == 0 || pad > 16 || pad > data.len() {
        return Err("invalid pkcs7 padding".to_string());
    }
    let new_len = data.len() - pad;
    data.truncate(new_len);
    Ok(data)
}

fn aes_ecb_encrypt_raw(key: &[u8], data: &mut [u8]) -> Result<(), String> {
    if data.len() % 16 != 0 {
        return Err("aes ecb data is not block aligned".to_string());
    }
    match key.len() {
        16 => {
            let mut cipher = Aes128::new_from_slice(key).map_err(|_| "invalid aes key")?;
            for chunk in data.chunks_exact_mut(16) {
                let mut block = GenericArray::clone_from_slice(chunk);
                cipher.encrypt_block_mut(&mut block);
                chunk.copy_from_slice(&block);
            }
        }
        24 => {
            let mut cipher = Aes192::new_from_slice(key).map_err(|_| "invalid aes key")?;
            for chunk in data.chunks_exact_mut(16) {
                let mut block = GenericArray::clone_from_slice(chunk);
                cipher.encrypt_block_mut(&mut block);
                chunk.copy_from_slice(&block);
            }
        }
        32 => {
            let mut cipher = Aes256::new_from_slice(key).map_err(|_| "invalid aes key")?;
            for chunk in data.chunks_exact_mut(16) {
                let mut block = GenericArray::clone_from_slice(chunk);
                cipher.encrypt_block_mut(&mut block);
                chunk.copy_from_slice(&block);
            }
        }
        _ => return Err("unsupported aes key length".to_string()),
    }
    Ok(())
}

fn aes_ecb_decrypt_raw(key: &[u8], data: &mut [u8]) -> Result<(), String> {
    if data.len() % 16 != 0 {
        return Err("aes ecb data is not block aligned".to_string());
    }
    match key.len() {
        16 => {
            let mut cipher = Aes128::new_from_slice(key).map_err(|_| "invalid aes key")?;
            for chunk in data.chunks_exact_mut(16) {
                let mut block = GenericArray::clone_from_slice(chunk);
                cipher.decrypt_block_mut(&mut block);
                chunk.copy_from_slice(&block);
            }
        }
        24 => {
            let mut cipher = Aes192::new_from_slice(key).map_err(|_| "invalid aes key")?;
            for chunk in data.chunks_exact_mut(16) {
                let mut block = GenericArray::clone_from_slice(chunk);
                cipher.decrypt_block_mut(&mut block);
                chunk.copy_from_slice(&block);
            }
        }
        32 => {
            let mut cipher = Aes256::new_from_slice(key).map_err(|_| "invalid aes key")?;
            for chunk in data.chunks_exact_mut(16) {
                let mut block = GenericArray::clone_from_slice(chunk);
                cipher.decrypt_block_mut(&mut block);
                chunk.copy_from_slice(&block);
            }
        }
        _ => return Err("unsupported aes key length".to_string()),
    }
    Ok(())
}

fn aes_ecb_encrypt(key: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = pkcs7_pad(plaintext);
    aes_ecb_encrypt_raw(key, &mut out)?;
    Ok(out)
}

fn aes_ecb_decrypt(key: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    if ciphertext.len() % 16 != 0 {
        return Err("ciphertext is not block aligned".to_string());
    }
    let mut out = ciphertext.to_vec();
    aes_ecb_decrypt_raw(key, &mut out)?;
    pkcs7_unpad(out)
}

pub fn generate_device_id() -> String {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut rng = rand::thread_rng();
    (0..52)
        .map(|_| HEX[rng.gen_range(0..HEX.len())] as char)
        .collect()
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

fn random_lowercase(len: usize) -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
    let mut rng = rand::thread_rng();
    (0..len)
        .map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char)
        .collect()
}

/// Mirrors `module/register_anonimous.js` username encoding.
pub fn encode_anonimous_username(device_id: &str) -> String {
    let xored: Vec<u8> = device_id
        .bytes()
        .enumerate()
        .map(|(idx, byte)| byte ^ ID_XOR_KEY.as_bytes()[idx % ID_XOR_KEY.len()])
        .collect();
    // Node converts the XOR string via CryptoJS.enc.Utf8 (char codes are
    // treated as Unicode code points, so re-encode them as UTF-8).
    let xored_string: String = xored.iter().map(|b| *b as char).collect();
    let digest = Md5::digest(xored_string.as_bytes());
    let b64_digest = STANDARD.encode(digest);
    let raw = format!("{device_id} {b64_digest}");
    STANDARD.encode(raw.as_bytes())
}

fn get_cookie(cookies: &[(String, String)], key: &str) -> Option<String> {
    cookies
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
}

fn set_cookie(cookies: &mut Vec<(String, String)>, key: &str, value: &str) {
    if let Some(entry) = cookies.iter_mut().find(|(k, _)| k == key) {
        entry.1 = value.to_string();
    } else {
        cookies.push((key.to_string(), value.to_string()));
    }
}

fn add_cookie_if_absent(cookies: &mut Vec<(String, String)>, key: &str, value: &str) {
    if get_cookie(cookies, key).is_none() {
        cookies.push((key.to_string(), value.to_string()));
    }
}

fn clean_cookie(cookie: &str) -> String {
    cookie
        .split(';')
        .map(str::trim)
        .filter(|part| !part.to_ascii_lowercase().starts_with("domain="))
        .collect::<Vec<_>>()
        .join("; ")
}

fn extract_cookie_value(cookies: &[String], name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    for cookie in cookies {
        for part in cookie.split(';') {
            let part = part.trim();
            if let Some(rest) = part.strip_prefix(&prefix) {
                if !rest.is_empty() {
                    return Some(rest.to_string());
                }
            }
        }
    }
    None
}

fn value_to_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.parse::<i64>().ok(),
        _ => None,
    }
}

fn value_to_string(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_ecb_roundtrip() {
        for key_len in [16usize, 24, 32] {
            let key = vec![7u8; key_len];
            let plaintext = b"hello xeapi";
            let enc = aes_ecb_encrypt(&key, plaintext).unwrap();
            assert_ne!(enc, plaintext);
            let dec = aes_ecb_decrypt(&key, &enc).unwrap();
            assert_eq!(dec, plaintext);
        }
    }

    #[test]
    fn sign_and_username_shape() {
        let sign = xeapi_sign("1700000000000", "0123456789012345");
        assert_eq!(STANDARD.decode(&sign).unwrap().len(), 32);
        let username = encode_anonimous_username("0123456789ABCDEF");
        assert!(!username.is_empty());
        assert!(STANDARD.decode(&username).is_ok());
    }
}
