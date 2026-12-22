use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use base64::{engine::general_purpose::STANDARD, Engine};
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag};
use md5::{Digest, Md5};
use serde_json::{json, Map, Value};
use walkdir::WalkDir;

pub const BYTES_MARK: &str = "__splayer_bytes__";

pub fn encode_bytes(data: &[u8]) -> Value {
    json!({ BYTES_MARK: STANDARD.encode(data) })
}

fn resolve_path(path: &str) -> PathBuf {
    let normalized = path.replace('\\', "/");
    let p = PathBuf::from(&normalized);
    if p.is_absolute() {
        p
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&p))
            .unwrap_or(p)
    }
}

fn parse_tagged_file(path: &Path) -> Result<TaggedFile, String> {
    let probe = Probe::open(path).map_err(|e| e.to_string())?;
    probe.read().map_err(|e| e.to_string())
}

fn tag_of(tagged: &TaggedFile) -> Option<&Tag> {
    tagged.primary_tag().or_else(|| tagged.tags().first())
}

fn codec_name(file_type: FileType) -> &'static str {
    match file_type {
        FileType::Aac => "AAC",
        FileType::Aiff => "AIFF",
        FileType::Ape => "Monkey's Audio",
        FileType::Flac => "FLAC",
        FileType::Mpeg => "MPEG 1 Layer 3",
        FileType::Mp4 => "MPEG-4 AAC",
        FileType::Mpc => "Musepack",
        FileType::Opus => "Opus",
        FileType::Vorbis => "Vorbis I",
        FileType::Speex => "Speex",
        FileType::Wav => "PCM",
        FileType::WavPack => "WavPack",
        FileType::Custom(name) => name,
        _ => "Unknown",
    }
}

fn format_json(tagged: &TaggedFile) -> Value {
    let properties = tagged.properties();
    let duration = properties.duration().as_secs_f64();
    let bitrate = properties
        .audio_bitrate()
        .or_else(|| properties.overall_bitrate())
        .map(|kbps| kbps as f64 * 1000.0)
        .unwrap_or(0.0);
    let sample_rate = properties.sample_rate().unwrap_or(0);
    let mut map = Map::new();
    map.insert("codec".into(), json!(codec_name(tagged.file_type())));
    map.insert("duration".into(), json!(duration));
    map.insert("bitrate".into(), json!(bitrate));
    map.insert("sampleRate".into(), json!(sample_rate));
    if let Some(channels) = properties.channels() {
        map.insert("numberOfChannels".into(), json!(channels));
    }
    if let Some(depth) = properties.bit_depth() {
        map.insert("bitsPerSample".into(), json!(depth));
    }
    Value::Object(map)
}

fn common_json(tagged: &TaggedFile, include_pictures: bool) -> Value {
    let tag = tag_of(tagged);
    let mut common = Map::new();
    let title = tag.and_then(|t| t.title()).map(|v| v.to_string());
    let artist = tag.and_then(|t| t.artist()).map(|v| v.to_string());
    let album = tag.and_then(|t| t.album()).map(|v| v.to_string());
    let album_artist = tag
        .and_then(|t| t.get_string(&ItemKey::AlbumArtist))
        .map(|s| s.to_string());
    let genres: Vec<String> = tag
        .map(|t| {
            t.get_strings(&ItemKey::Genre)
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let year = tag.and_then(|t| t.year());
    let track_no = tag.and_then(|t| t.track());
    let track_total = tag.and_then(|t| t.track_total());
    let disk_no = tag.and_then(|t| t.disk());
    let disk_total = tag.and_then(|t| t.disk_total());
    let comment = tag.and_then(|t| t.comment()).map(|v| v.to_string());
    let lyrics = tag
        .and_then(|t| t.get_string(&ItemKey::Lyrics))
        .map(|s| s.to_string());

    common.insert("title".into(), json!(title));
    common.insert("artist".into(), json!(artist));
    common.insert("album".into(), json!(album));
    common.insert("albumartist".into(), json!(album_artist));
    common.insert("genre".into(), json!(genres));
    common.insert("year".into(), json!(year));
    common.insert(
        "track".into(),
        json!({
            "no": track_no,
            "of": track_total
        }),
    );
    common.insert(
        "disk".into(),
        json!({
            "no": disk_no,
            "of": disk_total
        }),
    );
    common.insert(
        "comment".into(),
        match comment {
            Some(text) if !text.is_empty() => json!([{ "text": text }]),
            _ => json!([]),
        },
    );
    if let Some(lyrics) = lyrics.filter(|l| !l.is_empty()) {
        common.insert("lyrics".into(), json!([{ "text": lyrics }]));
    }

    if include_pictures {
        let mut pictures = Vec::new();
        if let Some(tag) = tag {
            for picture in tag.pictures() {
                let format = picture
                    .mime_type()
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_else(|| "image/jpeg".to_string());
                pictures.push(json!({
                    "format": format,
                    "data": encode_bytes(picture.data())
                }));
            }
        }
        common.insert("picture".into(), json!(pictures));
    }

    Value::Object(common)
}

fn parse_db_to_ratio(value: &str) -> Option<f64> {
    let cleaned = value
        .trim()
        .trim_end_matches("dB")
        .trim_end_matches("db")
        .trim();
    let db = cleaned.parse::<f64>().ok()?;
    Some(10f64.powf(db / 20.0))
}

fn parse_peak(value: &str) -> Option<f64> {
    value.trim().parse::<f64>().ok()
}

fn replay_gain_json(tag: Option<&Tag>) -> Value {
    let mut out = Map::new();
    if let Some(tag) = tag {
        if let Some(v) = tag
            .get_string(&ItemKey::ReplayGainTrackGain)
            .and_then(parse_db_to_ratio)
        {
            out.insert("trackGain".into(), json!(v));
        }
        if let Some(v) = tag
            .get_string(&ItemKey::ReplayGainTrackPeak)
            .and_then(parse_peak)
        {
            out.insert("trackPeak".into(), json!(v));
        }
        if let Some(v) = tag
            .get_string(&ItemKey::ReplayGainAlbumGain)
            .and_then(parse_db_to_ratio)
        {
            out.insert("albumGain".into(), json!(v));
        }
        if let Some(v) = tag
            .get_string(&ItemKey::ReplayGainAlbumPeak)
            .and_then(parse_peak)
        {
            out.insert("albumPeak".into(), json!(v));
        }
    }
    Value::Object(out)
}

fn file_md5(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Md5::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn basename(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string()
}

/// `getMetadata` implementation (blocking; call through `spawn_blocking`).
pub fn get_metadata_blocking(path: &str) -> Result<Value, String> {
    let file_path = resolve_path(path);
    let meta = std::fs::metadata(&file_path).map_err(|e| e.to_string())?;
    let file_size_mb = meta.len() as f64 / (1024.0 * 1024.0);
    let tagged = parse_tagged_file(&file_path)?;
    let tag = tag_of(&tagged);
    let lyrics = tag
        .and_then(|t| t.get_string(&ItemKey::Lyrics))
        .map(|s| s.to_string())
        .unwrap_or_default();
    let md5 = file_md5(&file_path)?;
    let out = json!({
        "fileName": basename(&file_path),
        "fileSize": file_size_mb,
        "common": common_json(&tagged, true),
        "lyric": lyrics,
        "format": format_json(&tagged),
        "md5": md5,
        "replayGain": replay_gain_json(tag)
    });
    Ok(out)
}

#[derive(Clone)]
struct LyricEntry {
    lyric: String,
    format: &'static str,
}

impl LyricEntry {
    fn to_json(&self) -> Value {
        json!({ "lyric": self.lyric, "format": self.format })
    }
}

/// `getLyric` implementation (blocking).
pub fn get_lyric_blocking(path: &str) -> Result<Value, String> {
    let abs_path = resolve_path(path);
    let dir = abs_path.parent().unwrap_or_else(|| Path::new("."));
    let base_name = abs_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    let entries = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    let mut files: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str() {
            files.push(name.to_string());
        }
    }
    let mut external: Option<LyricEntry> = None;
    for format in ["ttml", "yrc", "lrc"] {
        let target = format!("{base_name}.{format}").to_lowercase();
        if let Some(matched) = files.iter().find(|f| f.to_lowercase() == target) {
            let lyric_path = dir.join(matched);
            if let Ok(lyric) = std::fs::read_to_string(&lyric_path) {
                if !lyric.trim().is_empty() {
                    external = Some(LyricEntry { lyric, format });
                    break;
                }
            }
        }
    }
    let mut embedded: Option<LyricEntry> = None;
    if let Ok(tagged) = parse_tagged_file(&abs_path) {
        if let Some(tag) = tag_of(&tagged) {
            if let Some(text) = tag.get_string(&ItemKey::Lyrics) {
                if !text.is_empty() {
                    embedded = Some(LyricEntry {
                        lyric: text.to_string(),
                        format: "lrc",
                    });
                }
            }
        }
    }
    let main = external
        .clone()
        .or_else(|| embedded.clone())
        .unwrap_or(LyricEntry {
            lyric: String::new(),
            format: "lrc",
        });
    let mut map = Map::new();
    map.insert("lyric".into(), json!(main.lyric));
    map.insert("format".into(), json!(main.format));
    if let Some(external) = external {
        map.insert("external".into(), external.to_json());
    }
    if let Some(embedded) = embedded {
        map.insert("embedded".into(), embedded.to_json());
    }
    Ok(Value::Object(map))
}

/// `getCover` implementation (blocking).
pub fn get_cover_blocking(path: &str) -> Result<Option<Value>, String> {
    let abs_path = resolve_path(path);
    let tagged = parse_tagged_file(&abs_path)?;
    if let Some(tag) = tag_of(&tagged) {
        if let Some(picture) = tag.pictures().first() {
            let format = picture
                .mime_type()
                .map(|m| m.as_str().to_string())
                .unwrap_or_else(|| "image/jpeg".to_string());
            return Ok(Some(json!({
                "data": encode_bytes(picture.data()),
                "format": format
            })));
        }
    }
    // Fallback: same basename .jpg file
    let path_str = abs_path.to_string_lossy().to_string();
    let last_dot = path_str.rfind('.');
    let last_sep = path_str.rfind(['/', '\\']);
    let cover_path = match last_dot {
        Some(dot) if last_sep.map(|sep| dot > sep).unwrap_or(true) => {
            format!("{}.jpg", &path_str[..dot])
        }
        _ => path_str,
    };
    let cover_path = PathBuf::from(cover_path);
    if let Ok(data) = std::fs::read(&cover_path) {
        return Ok(Some(json!({
            "data": encode_bytes(&data),
            "format": "image/jpeg"
        })));
    }
    Ok(None)
}

struct LyricFiles {
    lrc: String,
    ttml: String,
}

fn find_lyric_file(dir: &Path, id: u64, ext: &str) -> Option<PathBuf> {
    let target = format!("{id}.{ext}").to_lowercase();
    for entry in WalkDir::new(dir).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str() else {
            continue;
        };
        let lower = name.to_lowercase();
        if lower.ends_with(&target) {
            return Some(entry.path().to_path_buf());
        }
    }
    None
}

/// `readLocalLyric` implementation (blocking).
pub fn read_local_lyric_blocking(lyric_dirs: &[String], id: u64) -> Value {
    let mut result = LyricFiles {
        lrc: String::new(),
        ttml: String::new(),
    };
    for dir in lyric_dirs {
        let dir_path = Path::new(dir);
        if result.ttml.is_empty() {
            if let Some(file) = find_lyric_file(dir_path, id, "ttml") {
                if let Ok(content) = std::fs::read_to_string(file) {
                    result.ttml = content;
                }
            }
        }
        if result.lrc.is_empty() {
            if let Some(file) = find_lyric_file(dir_path, id, "lrc") {
                if let Ok(content) = std::fs::read_to_string(file) {
                    result.lrc = content;
                }
            }
        }
        if !result.ttml.is_empty() && !result.lrc.is_empty() {
            break;
        }
    }
    json!({ "lrc": result.lrc, "ttml": result.ttml })
}
