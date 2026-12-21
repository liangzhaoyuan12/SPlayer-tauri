use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SystemMediaEventType {
    Play,
    Pause,
    Stop,
    NextSong,
    PreviousSong,
    ToggleShuffle,
    ToggleRepeat,
    SetRate,
    SetVolume,
    Seek,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemMediaEvent {
    #[serde(rename = "type")]
    pub type_: SystemMediaEventType,
    pub position_ms: Option<f64>,
    pub rate: Option<f64>,
    pub volume: Option<f64>,
}

impl SystemMediaEvent {
    pub const fn new(t: SystemMediaEventType) -> Self {
        Self { type_: t, position_ms: None, rate: None, volume: None }
    }
    pub const fn seek(pos: f64) -> Self {
        Self { type_: SystemMediaEventType::Seek, position_ms: Some(pos), rate: None, volume: None }
    }
    pub const fn set_rate(rate: f64) -> Self {
        Self { type_: SystemMediaEventType::SetRate, position_ms: None, rate: Some(rate), volume: None }
    }
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub const fn set_volume(volume: f64) -> Self {
        Self { type_: SystemMediaEventType::SetVolume, position_ms: None, rate: None, volume: Some(volume) }
    }
}

#[derive(Clone, PartialEq)]
pub struct MetadataPayload {
    pub song_name: String,
    pub author_name: String,
    pub album_name: String,
    pub cover_data: Option<Vec<u8>>,
    pub original_cover_url: Option<String>,
    pub ncm_id: Option<i64>,
    pub duration: Option<f64>,
}

impl fmt::Debug for MetadataPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MetadataPayload")
            .field("song_name", &self.song_name)
            .field("author_name", &self.author_name)
            .field("album_name", &self.album_name)
            .field(
                "cover_data",
                &self.cover_data.as_ref().map_or_else(
                    || "None".to_string(),
                    |bytes| format!("Some({} bytes)", bytes.len()),
                ),
            )
            .field("original_cover_url", &self.original_cover_url)
            .field("ncm_id", &self.ncm_id)
            .field("duration", &self.duration)
            .finish()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataParam {
    pub song_name: String,
    pub author_name: String,
    pub album_name: String,
    pub cover_data: Option<Vec<u8>>,
    pub original_cover_url: Option<String>,
    pub ncm_id: Option<i64>,
    pub duration: Option<f64>,
}

impl From<MetadataParam> for MetadataPayload {
    fn from(param: MetadataParam) -> Self {
        Self {
            song_name: param.song_name,
            author_name: param.author_name,
            album_name: param.album_name,
            cover_data: param.cover_data,
            original_cover_url: param.original_cover_url,
            ncm_id: param.ncm_id,
            duration: param.duration,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaybackStatus {
    Playing,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepeatMode {
    None,
    Track,
    List,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PlayStatePayload {
    pub status: PlaybackStatus,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelinePayload {
    pub current_time: f64,
    pub total_time: f64,
    pub seeked: Option<bool>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayModePayload {
    pub is_shuffling: bool,
    pub repeat_mode: RepeatMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiscordDisplayMode {
    Name,
    State,
    Details,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordConfigPayload {
    pub show_when_paused: bool,
    pub display_mode: Option<DiscordDisplayMode>,
}
