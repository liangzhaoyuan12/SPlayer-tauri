//! 将播放信息同步到系统的媒体控件和/或 Discord RPC（Tauri/Rust 进程内版本）

use std::sync::Arc;

use anyhow::Result;

mod discord;
mod logger;
pub mod model;
pub use model::*;
mod sys_media;

pub type EventCallback = Arc<dyn Fn(SystemMediaEvent) + Send + Sync>;

pub fn initialize(log_dir: String) -> Result<()> {
    logger::init(log_dir)?;
    discord::init();
    sys_media::get_platform_controls().initialize()?;
    Ok(())
}

pub fn shutdown() {
    discord::disable();
    let _ = sys_media::get_platform_controls().shutdown();
}

pub fn enable_system_media() -> Result<()> {
    sys_media::get_platform_controls().enable()
}

pub fn disable_system_media() -> Result<()> {
    sys_media::get_platform_controls().disable()
}

pub fn register_event_handler(callback: EventCallback) -> Result<()> {
    sys_media::get_platform_controls().register_event_handler(callback)
}

pub fn update_metadata(payload: MetadataParam) {
    let internal_payload = MetadataPayload::from(payload);
    discord::update_metadata(internal_payload.clone());
    sys_media::get_platform_controls().update_metadata(internal_payload);
}

pub fn update_play_state(payload: PlayStatePayload) {
    discord::update_play_state(payload);
    sys_media::get_platform_controls().update_playback_status(payload);
}

pub fn update_playback_rate(rate: f64) {
    sys_media::get_platform_controls().update_playback_rate(rate);
}

pub fn update_volume(volume: f64) {
    sys_media::get_platform_controls().update_volume(volume);
}

pub fn update_timeline(payload: TimelinePayload) {
    discord::update_timeline(payload);
    sys_media::get_platform_controls().update_timeline(payload);
}

pub fn update_play_mode(payload: PlayModePayload) {
    sys_media::get_platform_controls().update_play_mode(payload);
}

pub fn enable_discord_rpc() {
    discord::enable();
}

pub fn disable_discord_rpc() {
    discord::disable();
}

pub fn update_discord_config(payload: DiscordConfigPayload) {
    discord::update_config(payload);
}
