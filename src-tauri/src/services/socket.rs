
pub struct SocketClient {
    pub base_url: Mutex<String>,
    pub token: Mutex<String>,
    client: reqwest::Client,
}

use std::sync::Mutex;

impl SocketClient {
    pub fn new() -> Self {
        Self {
            base_url: Mutex::new(String::new()),
            token: Mutex::new(String::new()),
            client: reqwest::Client::builder()
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    pub fn configure(&self, url: &str, token: &str) {
        *self.base_url.lock().unwrap() = url.to_string();
        *self.token.lock().unwrap() = token.to_string();
    }

    pub async fn post_internal(&self, path: &str, body: serde_json::Value) -> serde_json::Value {
        let url = format!("{}{}", self.base_url.lock().unwrap(), path);
        let token = self.token.lock().unwrap().clone();
        let mut req = self.client.post(&url).json(&body);
        if !token.is_empty() {
            req = req.header("X-SPlayer-Token", token);
        }
        match req.send().await {
            Ok(resp) => resp.json::<serde_json::Value>().await.unwrap_or_else(|_| serde_json::json!({"success": false, "message": "invalid response"})),
            Err(e) => serde_json::json!({"success": false, "message": e.to_string()}),
        }
    }

    pub async fn start_socket(&self, port: u16) -> serde_json::Value {
        self.post_internal("/__internal/socket/start", serde_json::json!({ "port": port })).await
    }
    pub async fn stop_socket(&self) -> serde_json::Value {
        self.post_internal("/__internal/socket/stop", serde_json::json!({})).await
    }
    pub async fn test_port(&self, port: u16) -> bool {
        let res = self
            .post_internal("/__internal/socket/test-port", serde_json::json!({ "port": port }))
            .await;
        res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false)
    }
    pub async fn emit(&self, channel: &str, args: Vec<serde_json::Value>) {
        let _ = self
            .post_internal(
                "/__internal/socket/emit",
                serde_json::json!({ "channel": channel, "args": args }),
            )
            .await;
    }
    pub async fn get_metadata(&self, path: &str) -> Result<serde_json::Value, String> {
        self.post_internal_raw("/__internal/metadata", serde_json::json!({ "path": path })).await
    }
    pub async fn post_internal_raw(&self, path: &str, body: serde_json::Value) -> Result<serde_json::Value, String> {
        let url = format!("{}{}", self.base_url.lock().unwrap(), path);
        let token = self.token.lock().unwrap().clone();
        let mut req = self.client.post(&url).json(&body);
        if !token.is_empty() {
            req = req.header("X-SPlayer-Token", token);
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
        let status = resp.status();
        let val: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            let msg = val.get("error").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or_else(|| status.to_string());
            return Err(msg);
        }
        Ok(val)
    }
}

