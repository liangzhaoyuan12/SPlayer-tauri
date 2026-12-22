use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::redirect::Policy;
use reqwest::Client;
use serde_json::Value;

use crate::host::HostBridge;
use crate::socket::SocketManager;
use crate::xeapi::XeapiClient;

pub struct ServerContext {
    pub host: Arc<dyn HostBridge>,
    pub token: String,
    pub dev: bool,
    pub renderer_dir: Option<PathBuf>,
    pub port: u16,
    pub direct_client: Client,
    proxy_override: Mutex<Option<String>>,
    proxy_clients: Mutex<HashMap<String, Client>>,
    pub qq_session: tokio::sync::Mutex<Option<crate::qqmusic::QqSession>>,
    pub socket: Arc<SocketManager>,
    pub xeapi: XeapiClient,
    pub started_at: Instant,
}

impl ServerContext {
    pub fn new(
        host: Arc<dyn HostBridge>,
        token: String,
        dev: bool,
        renderer_dir: Option<PathBuf>,
        port: u16,
    ) -> Arc<Self> {
        let direct_client = build_http_client(None).expect("failed to build http client");
        Arc::new(Self {
            host,
            token,
            dev,
            renderer_dir,
            port,
            direct_client,
            proxy_override: Mutex::new(None),
            proxy_clients: Mutex::new(HashMap::new()),
            qq_session: tokio::sync::Mutex::new(None),
            socket: Arc::new(SocketManager::new()),
            xeapi: XeapiClient::new(),
            started_at: Instant::now(),
        })
    }

    pub fn set_proxy(&self, url: String) {
        if let Ok(mut guard) = self.proxy_override.lock() {
            *guard = Some(url);
        }
    }

    /// Resolve the outbound proxy for proxied requests.
    /// Prefers the value pushed through `/__internal/proxy`, then the host store.
    pub fn resolve_proxy(&self) -> String {
        if let Ok(guard) = self.proxy_override.lock() {
            if let Some(value) = guard.as_ref() {
                return value.clone();
            }
        }
        self.host
            .store_get("proxy")
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .unwrap_or_default()
    }

    /// Return a pooled reqwest client honoring the current outbound proxy.
    pub fn outbound_client(&self) -> Result<Client, String> {
        let proxy = self.resolve_proxy();
        self.client_for_proxy(&proxy)
    }

    pub fn client_for_proxy(&self, proxy: &str) -> Result<Client, String> {
        if proxy.is_empty() {
            return Ok(self.direct_client.clone());
        }
        if let Ok(guard) = self.proxy_clients.lock() {
            if let Some(client) = guard.get(proxy) {
                return Ok(client.clone());
            }
        }
        let client = build_http_client(Some(proxy))?;
        if let Ok(mut guard) = self.proxy_clients.lock() {
            guard.insert(proxy.to_string(), client.clone());
        }
        Ok(client)
    }

    pub fn log_info(&self, scope: &str, message: &str) {
        self.host.log("info", scope, message);
    }

    pub fn log_warn(&self, scope: &str, message: &str) {
        self.host.log("warn", scope, message);
    }

    pub fn log_error(&self, scope: &str, message: &str) {
        self.host.log("error", scope, message);
    }

    pub fn log_debug(&self, scope: &str, message: &str) {
        self.host.log("debug", scope, message);
    }
}

pub fn build_http_client(proxy: Option<&str>) -> Result<Client, String> {
    let mut builder = Client::builder()
        .redirect(Policy::limited(10))
        .connect_timeout(Duration::from_secs(15))
        .pool_max_idle_per_host(32)
        .tcp_nodelay(true);
    if let Some(proxy) = proxy.filter(|p| !p.trim().is_empty()) {
        let p = reqwest::Proxy::all(proxy).map_err(|e| format!("invalid proxy url: {e}"))?;
        builder = builder.proxy(p);
    }
    builder.build().map_err(|e| e.to_string())
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn value_is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) => true,
        Value::Object(_) => true,
    }
}
