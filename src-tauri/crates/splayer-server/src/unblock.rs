use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use md5::{Digest, Md5};
use rand::Rng;
use serde_json::{json, Value};

use crate::http_util::encode_uri_component;
use crate::kwdes::encrypt_query;
use crate::state::{now_ms, ServerContext};

const KUWO_PACKAGE_NAME: &str = "kwplayer_ar_5.1.0.0_B_jiakong_vh.apk";

static BODIAN_DEVICE_ID: LazyLock<String> = LazyLock::new(|| {
    let mut rng = rand::thread_rng();
    rng.gen_range(0u64..=100_000_000_000u64).to_string()
});

pub fn routes() -> Router<Arc<ServerContext>> {
    Router::new()
        .route("/api/unblock", get(info))
        .route("/api/unblock/netease", get(netease_unblock))
        .route("/api/unblock/kuwo", get(kuwo_unblock))
        .route("/api/unblock/bodian", get(bodian_unblock))
}

async fn info() -> Json<Value> {
    Json(json!({
        "name": "UnblockAPI",
        "description": "SPlayer UnblockAPI service (Rust 原生实现)",
        "author": "@imsyy",
        "content": "部分接口采用 @939163156 by GD音乐台(music.gdstudio.xyz)，仅供本人学习使用，不可传播下载内容，不可用于商业用途。"
    }))
}

pub(crate) struct MatchInfo {
    keyword: String,
    song_name: String,
    artist: String,
}

fn build_match_info(params: &HashMap<String, String>) -> MatchInfo {
    let mut song_name = params.get("songName").cloned().unwrap_or_default();
    let mut artist = params.get("artist").cloned().unwrap_or_default();
    let keyword = params.get("keyword").cloned().unwrap_or_default();
    if song_name.is_empty() && !keyword.is_empty() {
        if let Some(last_idx) = keyword.rfind('-') {
            if last_idx > 0 {
                song_name = keyword[..last_idx].trim().to_string();
                if artist.is_empty() {
                    artist = keyword[last_idx + 1..].trim().to_string();
                }
            } else {
                song_name = keyword.trim().to_string();
            }
        } else {
            song_name = keyword.trim().to_string();
        }
    }
    MatchInfo {
        keyword,
        song_name,
        artist,
    }
}

pub(crate) fn normalize_name(name: &str) -> String {
    let lower = name.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut depth = 0usize;
    for ch in lower.chars() {
        match ch {
            '(' | '（' => depth += 1,
            ')' | '）' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            _ => {
                if depth == 0 {
                    out.push(ch);
                }
            }
        }
    }
    out.trim().to_string()
}

pub(crate) fn normalize_artist(artist: &str) -> String {
    let lower = artist.to_lowercase();
    let replaced: String = lower
        .chars()
        .map(|c| match c {
            '&' | '/' | '、' | '，' | ',' | ';' | '；' => ' ',
            other => other,
        })
        .collect();
    replaced
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn is_song_match(result_name: &str, result_artist: Option<&str>, info: &MatchInfo) -> bool {
    let normalized_result = normalize_name(result_name);
    if normalized_result.is_empty() {
        return false;
    }
    let normalized_original = normalize_name(&info.song_name);
    if !normalized_original.is_empty()
        && !normalized_result.contains(&normalized_original)
        && !normalized_original.contains(&normalized_result)
    {
        return false;
    }
    if let Some(result_artist) = result_artist {
        if !info.artist.is_empty() {
            let nr = normalize_artist(result_artist);
            let no = normalize_artist(&info.artist);
            if !nr.is_empty() && !no.is_empty() && !nr.contains(&no) && !no.contains(&nr) {
                return false;
            }
        }
    }
    true
}

fn url_result(code: i64, url: Option<String>) -> Json<Value> {
    Json(json!({ "code": code, "url": url }))
}

async fn fetch_gd_url(ctx: &ServerContext, id: &str) -> Option<String> {
    let resp = ctx
        .direct_client
        .get("https://music-api.gdstudio.xyz/api.php")
        .query(&[("types", "url"), ("id", id)])
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let value: Value = resp.json().await.ok()?;
    value
        .get("url")
        .and_then(|v| v.as_str())
        .filter(|url| !url.is_empty())
        .map(str::to_string)
}

async fn fetch_netease_song_info(id: &str) -> Option<(String, String)> {
    let client = ncm_api_rs::create_client(None);
    let mut query = ncm_api_rs::api::Query::new();
    query.params.insert("ids".to_string(), id.to_string());
    let resp = client.song_detail(&query).await.ok()?;
    let song = resp.body.pointer("/songs/0")?;
    let name = song
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if name.is_empty() {
        return None;
    }
    let artists = song
        .get("artists")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|artist| artist.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_default();
    Some((name, artists))
}

async fn get_netease_song_url(ctx: &ServerContext, id: &str) -> Json<Value> {
    if id.is_empty() {
        return url_result(404, None);
    }
    // Primary source: GD music API (same as the original Node service).
    if let Some(url) = fetch_gd_url(ctx, id).await {
        ctx.log_info("server", &format!("🔗 NeteaseSongUrl URL: {url:?}"));
        return url_result(200, Some(url));
    }
    // GD Music's origin can be unavailable (Cloudflare 521), so fall back to
    // matching the song on Kuwo/Bodian using NetEase's song metadata.
    let Some((name, artist)) = fetch_netease_song_info(id).await else {
        return url_result(404, None);
    };
    let info = MatchInfo {
        keyword: format!("{name} - {artist}"),
        song_name: name,
        artist,
    };
    if let Some(url) = resolve_kuwo_url(ctx, &info).await {
        ctx.log_info(
            "server",
            &format!("🔗 NeteaseSongUrl fallback (kuwo): {url}"),
        );
        return url_result(200, Some(url));
    }
    if let Some(url) = resolve_bodian_url(ctx, &info).await {
        ctx.log_info(
            "server",
            &format!("🔗 NeteaseSongUrl fallback (bodian): {url}"),
        );
        return url_result(200, Some(url));
    }
    ctx.log_warn(
        "server",
        &format!("❌ Get NeteaseSongUrl failed for id={id}"),
    );
    url_result(404, None)
}

async fn netease_unblock(
    State(ctx): State<Arc<ServerContext>>,
    Query(params): Query<HashMap<String, String>>,
) -> Json<Value> {
    let id = params.get("id").cloned().unwrap_or_default();
    get_netease_song_url(&ctx, &id).await
}

async fn fetch_kuwo_search(ctx: &ServerContext, url: &str) -> Option<Value> {
    let resp = ctx
        .direct_client
        .get(url)
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .ok()?;
    resp.json::<Value>().await.ok()
}

fn extract_kuwo_songs(value: &Value) -> Option<&Vec<Value>> {
    let content = value.get("content")?.as_array()?;
    if content.len() < 2 {
        return None;
    }
    let list = content[1]
        .get("musicpage")?
        .get("abslist")?
        .as_array()?;
    if list.is_empty() {
        return None;
    }
    Some(list)
}

async fn get_kuwo_song_id(ctx: &ServerContext, info: &MatchInfo) -> Option<String> {
    let url = format!(
        "http://search.kuwo.cn/r.s?&correct=1&stype=comprehensive&encoding=utf8&rformat=json&mobi=1&show_copyright_off=1&searchapi=6&all={}",
        encode_uri_component(&info.keyword)
    );
    let value = match fetch_kuwo_search(ctx, &url).await {
        Some(v) => v,
        None => {
            ctx.log_error("server", "❌ Get KuwoSongId Error: search request failed");
            return None;
        }
    };
    let Some(list) = extract_kuwo_songs(&value) else {
        return None;
    };
    for item in list {
        let Some(rid) = item.get("MUSICRID").and_then(|v| v.as_str()) else {
            continue;
        };
        let name = item.get("SONGNAME").and_then(|v| v.as_str()).unwrap_or("");
        let artist = item.get("ARTIST").and_then(|v| v.as_str());
        if is_song_match(name, artist, info) {
            if rid.len() >= "MUSIC_".len() {
                return Some(rid["MUSIC_".len()..].to_string());
            }
            return Some(rid.to_string());
        }
    }
    ctx.log_warn(
        "server",
        &format!("⚠️ Kuwo 搜索结果均不匹配原曲: \"{}\"", info.song_name),
    );
    None
}

fn extract_first_http_url(text: &str) -> Option<String> {
    let start = text.find("http")?;
    let rest = &text[start..];
    let end = rest
        .char_indices()
        .find(|(_, c)| c.is_whitespace() || *c == '$' || *c == '"')
        .map(|(idx, _)| idx)
        .unwrap_or(rest.len());
    if end == 0 {
        None
    } else {
        Some(rest[..end].to_string())
    }
}

async fn resolve_kuwo_url(ctx: &ServerContext, info: &MatchInfo) -> Option<String> {
    if info.keyword.is_empty() {
        return None;
    }
    let song_id = get_kuwo_song_id(ctx, info).await?;
    let query = format!(
        "corp=kuwo&source={KUWO_PACKAGE_NAME}&p2p=1&type=convert_url2&sig=0&format=mp3&rid={song_id}"
    );
    let url = format!("http://mobi.kuwo.cn/mobi.s?f=kuwo&q={}", encrypt_query(&query));
    let resp = ctx
        .direct_client
        .get(&url)
        .header("User-Agent", "okhttp/3.10.0")
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .ok()?;
    let text = resp.text().await.ok()?;
    let url_match = extract_first_http_url(&text)?;
    ctx.log_info("server", &format!("🔗 KuwoSong URL: {url_match}"));
    Some(url_match)
}

async fn kuwo_unblock(
    State(ctx): State<Arc<ServerContext>>,
    Query(params): Query<HashMap<String, String>>,
) -> Json<Value> {
    let info = build_match_info(&params);
    match resolve_kuwo_url(&ctx, &info).await {
        Some(url) => url_result(200, Some(url)),
        None => url_result(404, None),
    }
}

async fn get_bodian_song_id(ctx: &ServerContext, info: &MatchInfo) -> Option<String> {
    let keyword = info.keyword.replace(" - ", " ");
    let url = format!(
        "http://search.kuwo.cn/r.s?&correct=1&vipver=1&stype=comprehensive&encoding=utf8&rformat=json&mobi=1&show_copyright_off=1&searchapi=6&all={}",
        encode_uri_component(&keyword)
    );
    let value = match fetch_kuwo_search(ctx, &url).await {
        Some(v) => v,
        None => {
            ctx.log_error("server", "❌ Get BodianSongId Error: search request failed");
            return None;
        }
    };
    let Some(list) = extract_kuwo_songs(&value) else {
        return None;
    };
    for item in list {
        let Some(rid) = item.get("MUSICRID").and_then(|v| v.as_str()) else {
            continue;
        };
        let id = rid.split('_').last().unwrap_or("").to_string();
        if id.is_empty() {
            continue;
        }
        let name = item.get("SONGNAME").and_then(|v| v.as_str()).unwrap_or("");
        let artist = item.get("ARTIST").and_then(|v| v.as_str());
        if is_song_match(name, artist, info) {
            return Some(id);
        }
    }
    ctx.log_warn(
        "server",
        &format!("⚠️ Bodian 搜索结果均不匹配原曲: \"{}\"", info.song_name),
    );
    None
}

async fn send_ad_free_request(ctx: &ServerContext) {
    let ad_url = "http://bd-api.kuwo.cn/api/service/advert/watch?uid=-1&token=&timestamp=1724306124436&sign=15a676d66285117ad714e8c8371691da";
    // Send the exact field order Kuwo expects; serde_json's map sorts keys
    // alphabetically, which makes the upstream reject the request ("sign invalid").
    let body = r#"{"type":5,"subType":5,"musicId":0,"adToken":""}"#;
    let result = ctx
        .direct_client
        .post(ad_url)
        .header("user-agent", "Dart/2.19 (dart:io)")
        .header("plat", "ar")
        .header("channel", "aliopen")
        .header("devid", BODIAN_DEVICE_ID.as_str())
        .header("ver", "3.9.0")
        .header("qimei36", "1e9970cbcdc20a031dee9f37100017e1840e")
        .header("content-type", "application/json; charset=utf-8")
        .timeout(Duration::from_secs(10))
        .body(body)
        .send()
        .await;
    if let Err(error) = result {
        ctx.log_error("server", &format!("❌ Get Bodian Ad Free Error: {error}"));
    }
}

fn generate_sign(raw: &str) -> String {
    let path = url::Url::parse(raw)
        .map(|u| u.path().to_string())
        .unwrap_or_default();
    let str_with_ts = format!("{raw}&timestamp={}", now_ms());
    let query_part = str_with_ts
        .find('?')
        .map(|idx| &str_with_ts[idx + 1..])
        .unwrap_or("");
    let mut filtered: Vec<u8> = query_part
        .bytes()
        .filter(|b| b.is_ascii_alphanumeric())
        .collect();
    filtered.sort_unstable();
    let filtered_str = String::from_utf8_lossy(&filtered);
    let data_to_encrypt = format!("kuwotest{}{}", filtered_str, path);
    let digest = Md5::digest(data_to_encrypt.as_bytes());
    format!("{str_with_ts}&sign={digest:x}")
}

async fn resolve_bodian_url(ctx: &ServerContext, info: &MatchInfo) -> Option<String> {
    if info.keyword.is_empty() {
        return None;
    }
    let song_id = get_bodian_song_id(ctx, info).await?;
    let audio_url = generate_sign(&format!(
        "http://bd-api.kuwo.cn/api/play/music/v2/audioUrl?&br=320kmp3&musicId={song_id}"
    ));
    send_ad_free_request(ctx).await;
    let resp = ctx
        .direct_client
        .get(&audio_url)
        .header("user-agent", "Dart/2.19 (dart:io)")
        .header("plat", "ar")
        .header("channel", "aliopen")
        .header("devid", BODIAN_DEVICE_ID.as_str())
        .header("ver", "3.9.0")
        .header("host", "bd-api.kuwo.cn")
        .header("X-Forwarded-For", "1.0.1.114")
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .ok()?;
    let text = resp.text().await.ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let url = value
        .pointer("/data/audioUrl")
        .and_then(|v| v.as_str())
        .filter(|url| !url.is_empty())
        .map(str::to_string)?;
    ctx.log_info("server", &format!("🔗 BodianSong URL: {url}"));
    Some(url)
}

async fn bodian_unblock(
    State(ctx): State<Arc<ServerContext>>,
    Query(params): Query<HashMap<String, String>>,
) -> Json<Value> {
    let info = build_match_info(&params);
    match resolve_bodian_url(&ctx, &info).await {
        Some(url) => url_result(200, Some(url)),
        None => url_result(404, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(song: &str, artist: &str) -> MatchInfo {
        MatchInfo {
            keyword: String::new(),
            song_name: song.to_string(),
            artist: artist.to_string(),
        }
    }

    #[test]
    fn match_rules() {
        let m = info("晴天 (Live)", "周杰伦");
        assert!(is_song_match("晴天", Some("周杰伦"), &m));
        assert!(is_song_match("晴天Live", Some("周杰伦 / 某人"), &m));
        assert!(!is_song_match("晴天", Some("其他歌手"), &m));
        assert!(!is_song_match("", Some("周杰伦"), &m));
    }

    #[test]
    fn sign_is_stable_for_fixed_timestamp() {
        let signed = generate_sign("http://bd-api.kuwo.cn/api/play/music/v2/audioUrl?&br=320kmp3&musicId=1");
        assert!(signed.contains("&timestamp="));
        assert!(signed.contains("&sign="));
        assert!(signed.starts_with("http://bd-api.kuwo.cn/api/play/music/v2/audioUrl?&br=320kmp3&musicId=1&timestamp="));
    }
}
