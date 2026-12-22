use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::{json, Map, Value};

use crate::qrc::decrypt_qrc;
use crate::state::ServerContext;

const QM_API_URL: &str = "https://u.y.qq.com/cgi-bin/musicu.fcg";

#[derive(Clone, Debug)]
pub struct QqSession {
    pub uid: String,
    pub sid: String,
    pub userip: String,
    pub expire_time: Instant,
}

pub fn routes() -> Router<Arc<ServerContext>> {
    Router::new()
        .route("/api/qqmusic", get(info))
        .route("/api/qqmusic/lyric", get(lyric_route))
        .route("/api/qqmusic/search", get(search_route))
        .route("/api/qqmusic/match", get(match_route))
}

async fn info() -> Json<Value> {
    Json(json!({
        "name": "QQMusicAPI",
        "description": "QQ 音乐歌词获取 API（基于 LDDC 项目，Rust 原生实现）",
        "author": "@imsyy",
        "routes": [
            {
                "path": "/api/qqmusic/lyric",
                "method": "GET",
                "params": {
                    "id": "歌曲 ID（必须）",
                    "name": "歌曲名称（推荐）",
                    "artist": "歌手名称（推荐）",
                    "album": "专辑名称（可选）",
                    "duration": "时长秒数（可选）"
                },
                "description": "获取歌词（LRC 和逐字歌词）"
            },
            {
                "path": "/api/qqmusic/search",
                "method": "GET",
                "params": {
                    "keyword": "搜索关键词",
                    "page": "页码（可选，默认1）",
                    "pageSize": "每页数量（可选，默认20）"
                },
                "description": "搜索歌曲"
            },
            {
                "path": "/api/qqmusic/match",
                "method": "GET",
                "params": {
                    "keyword": "搜索关键词（歌曲名-歌手）"
                },
                "description": "模糊匹配获取歌词（搜索并返回第一个匹配的歌词）"
            }
        ]
    }))
}

fn common_params() -> Value {
    json!({
        "ct": 11,
        "cv": "1003006",
        "v": "1003006",
        "os_ver": "15",
        "phonetype": "24122RKC7C",
        "tmeAppID": "qqmusiclight",
        "nettype": "NETWORK_WIFI",
        "udid": "0"
    })
}

fn value_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn qq_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        "User-Agent",
        HeaderValue::from_static("okhttp/3.14.9"),
    );
    headers.insert("Cookie", HeaderValue::from_static("tmeLoginType=-1;"));
    headers
}

async fn post_qm(ctx: &ServerContext, payload: &Value) -> Result<Value, String> {
    let resp = ctx
        .direct_client
        .post(QM_API_URL)
        .headers(qq_headers())
        .timeout(Duration::from_secs(15))
        .json(payload)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok(data)
}

async fn init_session(ctx: &ServerContext) {
    let mut guard = ctx.qq_session.lock().await;
    if let Some(session) = guard.as_ref() {
        if Instant::now() < session.expire_time {
            return;
        }
    }
    let payload = json!({
        "comm": common_params(),
        "request": {
            "method": "GetSession",
            "module": "music.getSession.session",
            "param": { "caller": 0, "uid": "0", "vkey": 0 }
        }
    });
    match post_qm(ctx, &payload).await {
        Ok(data) => {
            let top_ok = data.get("code").and_then(|v| v.as_i64()) == Some(0);
            let req_ok = data.pointer("/request/code").and_then(|v| v.as_i64()) == Some(0);
            if top_ok && req_ok {
                if let Some(session) = data.pointer("/request/data/session") {
                    let uid = session.get("uid").and_then(value_to_string);
                    let sid = session.get("sid").and_then(value_to_string).unwrap_or_default();
                    let userip = session
                        .get("userip")
                        .and_then(value_to_string)
                        .unwrap_or_default();
                    if let Some(uid) = uid {
                        *guard = Some(QqSession {
                            uid,
                            sid,
                            userip,
                            expire_time: Instant::now() + Duration::from_secs(3600),
                        });
                        ctx.log_info("server", "🔑 QQ 音乐会话初始化成功");
                        return;
                    }
                }
            }
            ctx.log_warn("server", "⚠️ QQ 音乐会话初始化失败，将使用默认参数");
        }
        Err(_) => {
            ctx.log_warn("server", "⚠️ QQ 音乐会话初始化失败，将使用默认参数");
        }
    }
}

async fn qm_request(
    ctx: &ServerContext,
    method: &str,
    module: &str,
    param: Value,
) -> Result<Value, String> {
    init_session(ctx).await;
    let session = ctx.qq_session.lock().await.clone();

    let mut comm = common_params();
    if let Some(session) = session {
        if let Some(obj) = comm.as_object_mut() {
            if !session.uid.is_empty() {
                obj.insert("uid".into(), json!(session.uid));
            }
            if !session.sid.is_empty() {
                obj.insert("sid".into(), json!(session.sid));
            }
            if !session.userip.is_empty() {
                obj.insert("userip".into(), json!(session.userip));
            }
        }
    }

    let payload = json!({
        "comm": comm,
        "request": {
            "method": method,
            "module": module,
            "param": param
        }
    });
    let data = post_qm(ctx, &payload).await?;
    let top_code = data.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    let req_code = data
        .pointer("/request/code")
        .and_then(|v| v.as_i64())
        .unwrap_or(-1);
    if top_code != 0 || req_code != 0 {
        let code = if top_code != 0 { top_code } else { req_code };
        return Err(format!("QM API 错误: {code}"));
    }
    Ok(data
        .pointer("/request/data")
        .cloned()
        .unwrap_or(Value::Null))
}

fn b64(input: &str) -> String {
    STANDARD.encode(input.as_bytes())
}

async fn get_qq_lyric(
    ctx: &ServerContext,
    song_id: i64,
    song_name: &str,
    singer_name: &str,
    album_name: &str,
    duration: i64,
) -> Value {
    let param = json!({
        "albumName": b64(album_name),
        "crypt": 1,
        "ct": 19,
        "cv": 2111,
        "interval": duration,
        "lrc_t": 0,
        "qrc": 1,
        "qrc_t": 0,
        "roma": 1,
        "roma_t": 0,
        "singerName": b64(singer_name),
        "songID": song_id,
        "songName": b64(song_name),
        "trans": 1,
        "trans_t": 0,
        "type": 0
    });

    let response = match qm_request(
        ctx,
        "GetPlayLyricInfo",
        "music.musichallSong.PlayLyricInfo",
        param.clone(),
    )
    .await
    {
        Ok(response) => response,
        Err(error) => {
            ctx.log_error("server", &format!("QQ 音乐歌词获取失败: {error}"));
            return json!({ "code": 500, "message": error });
        }
    };

    let mut result: Map<String, Value> = Map::new();
    result.insert("code".into(), json!(200));

    let lyric = response
        .get("lyric")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !lyric.is_empty() {
        match decrypt_qrc(lyric) {
            Ok(decrypted) => {
                result.insert("qrc".into(), json!(decrypted));
            }
            Err(error) => {
                ctx.log_error("server", &format!("QRC 歌词解密失败: {error}"));
            }
        }
    }

    let qrc_t = response.get("qrc_t").and_then(|v| v.as_i64()).unwrap_or(1);
    if qrc_t == 0 && !lyric.is_empty() {
        if let Ok(decrypted) = decrypt_qrc(lyric) {
            result.insert("lrc".into(), json!(decrypted));
        }
    } else {
        let mut lrc_param = param;
        lrc_param["qrc"] = json!(0);
        lrc_param["qrc_t"] = json!(0);
        if let Ok(lrc_response) = qm_request(
            ctx,
            "GetPlayLyricInfo",
            "music.musichallSong.PlayLyricInfo",
            lrc_param,
        )
        .await
        {
            if let Some(lrc) = lrc_response.get("lyric").and_then(|v| v.as_str()) {
                if !lrc.is_empty() {
                    if let Ok(decrypted) = decrypt_qrc(lrc) {
                        result.insert("lrc".into(), json!(decrypted));
                    }
                }
            }
        }
    }

    for key in ["trans", "roma"] {
        if let Some(encrypted) = response.get(key).and_then(|v| v.as_str()) {
            if !encrypted.is_empty() {
                if let Ok(decrypted) = decrypt_qrc(encrypted) {
                    result.insert(key.into(), json!(decrypted));
                }
            }
        }
    }

    Value::Object(result)
}

const SMARTBOX_URL: &str = "https://c.y.qq.com/splcloud/fcgi-bin/smartbox_new.fcg";

async fn smartbox_search(ctx: &ServerContext, keyword: &str) -> Result<(Vec<Value>, i64), String> {
    let resp = ctx
        .direct_client
        .get(SMARTBOX_URL)
        .query(&[
            ("format", "json"),
            ("inCharset", "utf8"),
            ("outCharset", "utf-8"),
            ("key", keyword),
            ("g_tk", "5381"),
        ])
        .header("Referer", "https://y.qq.com/")
        .header(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
        )
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    let list = data
        .pointer("/data/song/itemlist")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let total = data
        .pointer("/data/song/count")
        .and_then(|v| v.as_i64())
        .unwrap_or(list.len() as i64);
    let songs = list
        .into_iter()
        .filter_map(|item| {
            let id = item.get("id").and_then(value_to_string)?;
            let mid = item.get("mid").and_then(value_to_string).unwrap_or_default();
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let artist = item
                .get("singer")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Some(json!({
                "id": id,
                "mid": mid,
                "name": name,
                "artist": if artist.is_empty() { "未知歌手".to_string() } else { artist },
                "album": "",
                "duration": 0
            }))
        })
        .collect();
    Ok((songs, total.max(0)))
}

/// Enrich a smartbox suggestion with album and duration from QQ's song detail API.
async fn enrich_qq_song(ctx: &ServerContext, song: &mut Value) {
    let mid = song
        .get("mid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let id = song.get("id").and_then(value_to_string).unwrap_or_default();
    if mid.is_empty() && id.is_empty() {
        return;
    }
    let payload = json!({
        "comm": { "ct": 24, "cv": 0 },
        "request": {
            "module": "music.pf_song_detail_svr",
            "method": "get_song_detail",
            "param": { "song_mid": mid, "song_id": id }
        }
    });
    let Ok(data) = post_qm(ctx, &payload).await else {
        return;
    };
    let top_ok = data.get("code").and_then(|v| v.as_i64()) == Some(0);
    let req_ok = data.pointer("/request/code").and_then(|v| v.as_i64()) == Some(0);
    if !top_ok || !req_ok {
        return;
    }
    let Some(track) = data.pointer("/request/data/track_info") else {
        return;
    };
    if let Some(album) = track.pointer("/album/name").and_then(|v| v.as_str()) {
        song["album"] = json!(album);
    }
    if let Some(interval) = track.get("interval").and_then(|v| v.as_i64()) {
        song["duration"] = json!(interval * 1000);
    }
    if let Some(singers) = track.get("singer").and_then(|v| v.as_array()) {
        let names: Vec<&str> = singers
            .iter()
            .filter_map(|s| s.get("name").and_then(|v| v.as_str()))
            .filter(|n| !n.is_empty())
            .collect();
        if !names.is_empty() {
            song["artist"] = json!(names.join(" / "));
        }
    }
    if let Some(name) = track.get("name").and_then(|v| v.as_str()) {
        if !name.is_empty() {
            song["name"] = json!(name);
        }
    }
    if let Some(tid) = track.get("id").and_then(value_to_string) {
        if !tid.is_empty() {
            song["id"] = json!(tid);
        }
    }
    if let Some(tmid) = track.get("mid").and_then(|v| v.as_str()) {
        if !tmid.is_empty() {
            song["mid"] = json!(tmid);
        }
    }
}

async fn search_qq_music(
    ctx: &ServerContext,
    keyword: &str,
    page: i64,
    page_size: i64,
) -> Value {
    // The lite `DoSearchForQQMusicLite` endpoint started returning 2001 for
    // unauthenticated clients, so use the public web smartbox endpoint and
    // hydrate results with the song detail service.
    let (mut songs, total) = match smartbox_search(ctx, keyword).await {
        Ok(result) => result,
        Err(error) => {
            ctx.log_error("server", &format!("QQ 音乐搜索失败: {error}"));
            return json!({ "code": 500, "message": format!("QM API 错误: {error}") });
        }
    };
    if page > 1 {
        return json!({ "code": 200, "songs": [], "total": total });
    }
    let limit = page_size.max(1) as usize;
    songs.truncate(limit);
    let futures = songs.iter_mut().map(|song| enrich_qq_song(ctx, song));
    futures_util::future::join_all(futures).await;
    json!({
        "code": 200,
        "songs": songs,
        "total": total.max(songs.len() as i64)
    })
}

fn normalize_qq_text(input: &str) -> String {
    let lower = input.to_lowercase();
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
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn split_qq_keyword(keyword: &str) -> (String, String) {
    let trimmed = keyword.trim();
    if let Some(idx) = trimmed.rfind(" - ") {
        let song = trimmed[..idx].trim();
        let artist = trimmed[idx + 3..].trim();
        if !song.is_empty() {
            return (song.to_string(), artist.to_string());
        }
    }
    if let Some(idx) = trimmed.rfind('-') {
        let song = trimmed[..idx].trim();
        let artist = trimmed[idx + 1..].trim();
        if !song.is_empty() && !artist.is_empty() {
            return (song.to_string(), artist.to_string());
        }
    }
    (trimmed.to_string(), String::new())
}

fn split_artists(input: &str) -> Vec<String> {
    input
        .split(|c| matches!(c, '/' | '&' | '、' | ',' | '，' | ';' | '；'))
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

fn qq_song_matches(song: &Value, wanted_name: &str, wanted_artist: &str) -> bool {
    let name = normalize_qq_text(song.get("name").and_then(|v| v.as_str()).unwrap_or(""));
    let want = normalize_qq_text(wanted_name);
    if name.is_empty() || want.is_empty() {
        return false;
    }
    if !name.contains(&want) && !want.contains(&name) {
        return false;
    }
    if !wanted_artist.trim().is_empty() {
        let artist = normalize_qq_text(song.get("artist").and_then(|v| v.as_str()).unwrap_or(""));
        let wanted = normalize_qq_text(wanted_artist);
        if !artist.is_empty() && !wanted.is_empty() && !artist.contains(&wanted) && !wanted.contains(&artist) {
            let artist_parts = split_artists(&artist);
            let wanted_parts = split_artists(&wanted);
            let overlap = wanted_parts.iter().any(|want_part| {
                artist_parts
                    .iter()
                    .any(|part| part.contains(want_part) || want_part.contains(part))
            });
            if !overlap {
                return false;
            }
        }
    }
    true
}

fn parse_js_int(value: &str) -> Option<i64> {
    let trimmed = value.trim();
    let mut chars = trimmed.chars().peekable();
    let mut sign = 1i64;
    if let Some(&c) = chars.peek() {
        if c == '-' {
            sign = -1;
            chars.next();
        } else if c == '+' {
            chars.next();
        }
    }
    let digits: String = chars.take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<i64>().ok().map(|v| v * sign)
}

async fn lyric_route(
    State(ctx): State<Arc<ServerContext>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let Some(id) = params.get("id").filter(|s| !s.is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "code": 400, "message": "id 参数是必须的" })),
        )
            .into_response();
    };
    let Some(song_id) = parse_js_int(id) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "code": 400, "message": "id 必须是有效的数字" })),
        )
            .into_response();
    };
    let name = params.get("name").map(String::as_str).unwrap_or("");
    let artist = params.get("artist").map(String::as_str).unwrap_or("");
    let album = params.get("album").map(String::as_str).unwrap_or("");
    let duration = params
        .get("duration")
        .and_then(|v| parse_js_int(v))
        .unwrap_or(0);
    let result = get_qq_lyric(&ctx, song_id, name, artist, album, duration).await;
    Json(result).into_response()
}

async fn search_route(
    State(ctx): State<Arc<ServerContext>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let Some(keyword) = params.get("keyword").filter(|s| !s.is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "code": 400, "message": "keyword 参数是必须的" })),
        )
            .into_response();
    };
    let page = params
        .get("page")
        .and_then(|v| parse_js_int(v))
        .filter(|v| *v != 0)
        .unwrap_or(1);
    let page_size = params
        .get("pageSize")
        .and_then(|v| parse_js_int(v))
        .filter(|v| *v != 0)
        .unwrap_or(20);
    let result = search_qq_music(&ctx, keyword, page, page_size).await;
    Json(result).into_response()
}

async fn match_route(
    State(ctx): State<Arc<ServerContext>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let Some(keyword) = params.get("keyword").filter(|s| !s.is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "code": 400, "message": "keyword 参数是必须的" })),
        )
            .into_response();
    };
    let (wanted_name, wanted_artist) = split_qq_keyword(keyword);
    let mut songs = smartbox_search(&ctx, keyword)
        .await
        .map(|(songs, _)| songs)
        .unwrap_or_default();
    if songs.is_empty() && !wanted_name.is_empty() && wanted_name != keyword.trim() {
        songs = smartbox_search(&ctx, &wanted_name)
            .await
            .map(|(songs, _)| songs)
            .unwrap_or_default();
    }
    let matched = songs
        .iter()
        .position(|song| qq_song_matches(song, &wanted_name, &wanted_artist));
    let Some(song) = matched.and_then(|idx| songs.get(idx)).cloned() else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "code": 404, "message": "未找到匹配的歌曲" })),
        )
            .into_response();
    };
    let mut song = song;
    enrich_qq_song(&ctx, &mut song).await;
    let id_str = song.get("id").and_then(|v| v.as_str()).unwrap_or("0");
    let song_id = parse_js_int(id_str).unwrap_or(0);
    let name = song.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let artist = song.get("artist").and_then(|v| v.as_str()).unwrap_or("");
    let album = song.get("album").and_then(|v| v.as_str()).unwrap_or("");
    let duration_ms = song.get("duration").and_then(|v| v.as_i64()).unwrap_or(0);
    let lyric_result = get_qq_lyric(
        &ctx,
        song_id,
        name,
        artist,
        album,
        duration_ms / 1000,
    )
    .await;

    let mut out: Map<String, Value> = Map::new();
    out.insert("code".into(), json!(200));
    out.insert(
        "song".into(),
        json!({
            "id": song.get("id").cloned().unwrap_or(json!("")),
            "mid": song.get("mid").cloned().unwrap_or(json!("")),
            "name": name,
            "artist": artist,
            "album": album,
            "duration": duration_ms
        }),
    );
    if let Value::Object(map) = lyric_result {
        for (k, v) in map {
            if k != "code" {
                out.insert(k, v);
            }
        }
    }
    Json(Value::Object(out)).into_response()
}
