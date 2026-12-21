use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

use crate::AppState;

pub async fn handle_invoke(app: &AppHandle, channel: &str, args: &[Value]) -> Result<Value, String> {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "is-shortcut-registered" => {
            let acc = super::str_arg(args, 0);
            Ok(json!(state.shortcut.is_registered(app, &acc)))
        }
        "register-all-shortcut" => {
            let all = args.first().cloned().unwrap_or(Value::Null);
            match state.shortcut.register_all(app, &all) {
                Some(failed) => Ok(json!(failed)),
                None => Ok(json!(false)),
            }
        }
        _ => Err(format!("Unknown shortcut invoke {channel}")),
    }
}

pub fn handle_send(app: &AppHandle, channel: &str, _args: &[Value]) {
    let state = app.state::<Arc<AppState>>();
    if channel == "unregister-all-shortcut" {
        state.shortcut.unregister_all(app);
    }
}
