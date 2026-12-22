use base64::Engine;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

use crate::ipc::emit_to;
use crate::logger;
use crate::services::cache::now_ms;
use crate::services::local_db::process_music_list;
use crate::AppState;

pub async fn handle_invoke(
    app: &AppHandle,
    from: &str,
    channel: &str,
    args: &[Value],
) -> Result<Value, String> {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "file-exists" => {
            let path = super::str_arg(args, 0);
            Ok(json!(Path::new(&path).exists()))
        }
        "save-file" => {
            let cfg = args.first().cloned().unwrap_or(Value::Null);
            let target_path = cfg.get("targetPath").and_then(|v| v.as_str()).unwrap_or("");
            let file_name = cfg.get("fileName").and_then(|v| v.as_str()).unwrap_or("file");
            let ext = cfg.get("ext").and_then(|v| v.as_str()).unwrap_or("");
            let content = cfg.get("content").and_then(|v| v.as_str()).unwrap_or("");
            let encoding = cfg.get("encoding").and_then(|v| v.as_str()).unwrap_or("utf-8");
            let dir = PathBuf::from(target_path);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let full = dir.join(format!("{file_name}.{ext}"));
            let bytes: Vec<u8> = match encoding.to_lowercase().as_str() {
                "gbk" => encoding_rs::GBK.encode(content).0.into_owned(),
                "utf-16" | "utf-16le" | "utf16le" => encoding_rs::UTF_16LE.encode(content).0.into_owned(),
                "iso-8859-1" | "latin1" => content.chars().map(|c| c as u8).collect(),
                _ => content.as_bytes().to_vec(),
            };
            std::fs::write(&full, bytes).map_err(|e| e.to_string())?;
            Ok(json!({"success": true}))
        }
        "get-default-dir" => {
            let kind = super::str_arg(args, 0);
            Ok(json!(state.paths.default_dir_by_type(&kind)))
        }
        "local-music-sync" => {
            let dirs: Vec<String> = args
                .first()
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            handle_local_music_sync(app, &state, from, dirs).await
        }
        "get-downloaded-songs" => {
            let dir_path = super::str_arg(args, 0);
            let cover_dir = state.local_music.codir();
            match state.local_music.scan(&[dir_path], true, None, None) {
                Ok(tracks) => Ok(json!(process_music_list(tracks, &cover_dir))),
                Err(e) => {
                    logger::error("ipc", &format!("Failed to get downloaded songs: {e}"));
                    Ok(json!([]))
                }
            }
        }
        "get-music-metadata" => {
            let path = super::str_arg(args, 0);
            tokio::task::spawn_blocking(move || splayer_server::metadata::get_metadata_blocking(&path))
                .await
                .map_err(|e| e.to_string())?
        }
        "set-music-metadata" => {
            let path = super::str_arg(args, 0);
            let meta_arg = args.get(1).cloned().unwrap_or_else(|| json!({}));
            let cover = meta_arg
                .get("cover")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let metadata = native_tools::SongMetadata {
                title: meta_arg
                    .get("name")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("未知曲目")
                    .to_string(),
                artist: meta_arg
                    .get("artist")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("未知艺术家")
                    .to_string(),
                album: meta_arg
                    .get("album")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("未知专辑")
                    .to_string(),
                cover_url: None,
                lyric: meta_arg
                    .get("lyric")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                description: meta_arg
                    .get("alia")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                album_artist: meta_arg
                    .get("albumArtist")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                genre: meta_arg.get("genre").and_then(|v| v.as_str()).map(|s| s.to_string()),
                year: meta_arg.get("year").and_then(|v| v.as_u64()).map(|n| n as u32),
                track_number: meta_arg.get("trackNumber").and_then(|v| v.as_u64()).map(|n| n as u32),
                disc_number: meta_arg.get("discNumber").and_then(|v| v.as_u64()).map(|n| n as u32),
            };
            native_tools::write_music_metadata(path, metadata, cover)
                .await
                .map_err(|e| e.to_string())?;
            Ok(json!(true))
        }
        "get-music-lyric" => {
            let path = super::str_arg(args, 0);
            tokio::task::spawn_blocking(move || splayer_server::metadata::get_lyric_blocking(&path))
                .await
                .map_err(|e| e.to_string())?
        }
        "get-music-cover" => {
            let path = super::str_arg(args, 0);
            let cover = tokio::task::spawn_blocking(move || {
                splayer_server::metadata::get_cover_blocking(&path)
            })
            .await
            .map_err(|e| e.to_string())??;
            Ok(cover.unwrap_or(Value::Null))
        }
        "read-local-lyric" => {
            let lyric_dirs: Vec<String> = args
                .first()
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            let id = args.get(1).and_then(|v| v.as_i64()).unwrap_or(0).max(0) as u64;
            tokio::task::spawn_blocking(move || {
                splayer_server::metadata::read_local_lyric_blocking(&lyric_dirs, id)
            })
            .await
            .map_err(|e| e.to_string())
        }
        "delete-file" => {
            let path = super::str_arg(args, 0);
            match std::fs::remove_file(&path) {
                Ok(_) => Ok(json!(true)),
                Err(e) => {
                    logger::warn("ipc", &format!("delete-file failed: {e}"));
                    Ok(json!(false))
                }
            }
        }
        "choose-image" => {
            let picked = app
                .dialog()
                .file()
                .add_filter("Images", &["jpg", "jpeg", "png"])
                .blocking_pick_file();
            let result = picked
                .and_then(|p| p.into_path().ok())
                .map(|p| json!(p.to_string_lossy()));
            Ok(result.unwrap_or(Value::Null))
        }
        "choose-path" => {
            let title = args
                .first()
                .and_then(|v| v.as_str())
                .unwrap_or("选择文件夹")
                .to_string();
            let multi = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
            let dialog = app
                .dialog()
                .file()
                .set_title(title)
                .set_directory(state.paths.default_downloads_dir());
            if multi {
                let picked = dialog.blocking_pick_folders();
                let Some(list) = picked else { return Ok(Value::Null) };
                let paths: Vec<String> = list
                    .into_iter()
                    .filter_map(|p| p.into_path().ok())
                    .map(|p| p.to_string_lossy().to_string())
                    .collect();
                if paths.is_empty() {
                    Ok(Value::Null)
                } else {
                    Ok(json!(paths))
                }
            } else {
                let picked = dialog.blocking_pick_folder();
                let Some(p) = picked else { return Ok(Value::Null) };
                match p.into_path() {
                    Ok(path) => Ok(json!(path.to_string_lossy())),
                    Err(_) => Ok(Value::Null),
                }
            }
        }
        "download-file" => {
            let url = super::str_arg(args, 0);
            let options = args.get(1).cloned().unwrap_or_else(|| json!({}));
            Ok(download_file(app, &state, from, url, options).await)
        }
        "cancel-download" => {
            let song_id = args.first().cloned().unwrap_or(Value::Null);
            let key = match &song_id {
                Value::Number(n) => n.to_string(),
                Value::String(s) => s.clone(),
                _ => String::new(),
            };
            let task = state.downloads.lock().unwrap().get(&key).cloned();
            if let Some(task) = task {
                task.cancel();
                Ok(json!(true))
            } else {
                Ok(json!(false))
            }
        }
        "check-if-same-path" => {
            let local_paths: Vec<String> = args
                .first()
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            let selected = super::str_arg(args, 1);
            let selected_norm = crate::paths::normalize_lexical(&PathBuf::from(selected));
            let same = local_paths.iter().any(|p| {
                crate::paths::normalize_lexical(&PathBuf::from(p)) == selected_norm
            });
            Ok(json!(same))
        }
        "check-if-subfolder" => {
            let local_paths: Vec<String> = args
                .first()
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            let selected = super::str_arg(args, 1);
            let selected_norm = crate::paths::normalize_lexical(&PathBuf::from(selected));
            let is_sub = local_paths.iter().any(|p| {
                let existing = crate::paths::normalize_lexical(&PathBuf::from(p));
                if let Ok(rel) = selected_norm.strip_prefix(&existing) {
                    !rel.as_os_str().is_empty() && !rel.starts_with("..")
                } else {
                    false
                }
            });
            Ok(json!(is_sub))
        }
        "analyze-audio" => analyze_audio(app, &state, args, false).await,
        "analyze-audio-head" => analyze_audio(app, &state, args, true).await,
        "suggest-transition" => {
            let a = super::str_arg(args, 0);
            let b = super::str_arg(args, 1);
            if !Path::new(&a).exists() || !Path::new(&b).exists() {
                return Ok(Value::Null);
            }
            logger::info("ipc", &format!("SuggestTransition: {a} -> {b}"));
            let result = tokio::task::spawn_blocking(move || native_tools::suggest_transition(a, b))
                .await
                .ok()
                .flatten();
            Ok(result.and_then(|v| serde_json::to_value(v).ok()).unwrap_or(Value::Null))
        }
        "suggest-long-mix" => {
            let a = super::str_arg(args, 0);
            let b = super::str_arg(args, 1);
            if !Path::new(&a).exists() || !Path::new(&b).exists() {
                return Ok(Value::Null);
            }
            logger::info("ipc", &format!("SuggestLongMix: {a} -> {b}"));
            let result = tokio::task::spawn_blocking(move || native_tools::suggest_long_mix(a, b))
                .await
                .ok()
                .flatten();
            Ok(result.and_then(|v| serde_json::to_value(v).ok()).unwrap_or(Value::Null))
        }
        _ => Err(format!("Unknown file invoke {channel}")),
    }
}

async fn handle_local_music_sync(
    app: &AppHandle,
    state: &Arc<AppState>,
    from: &str,
    dirs: Vec<String>,
) -> Result<Value, String> {
    let cover_dir = state.local_music.codir();
    let app_progress = app.clone();
    let from_progress = from.to_string();
    let local_music = state.local_music.clone();
    let result = tokio::task::spawn_blocking(move || {
        let app_p = app_progress.clone();
        let from_p = from_progress.clone();
        local_music.scan(
            &dirs,
            false,
            Some(Box::new(move |current, total| {
                emit_to(
                    &app_p,
                    &from_p,
                    "music-sync-progress",
                    vec![json!({"current": current, "total": total})],
                );
            })),
            None,
        )
    })
    .await
    .map_err(|e| e.to_string())?;
    match result {
        Ok(tracks) => {
            let final_tracks = process_music_list(tracks, &cover_dir);
            let chunk_size = 1000usize;
            for chunk in final_tracks.chunks(chunk_size) {
                emit_to(app, from, "music-sync-tracks-batch", vec![json!(chunk)]);
                tokio::task::yield_now().await;
            }
            emit_to(app, from, "music-sync-complete", vec![json!({"success": true})]);
            Ok(json!({"success": true}))
        }
        Err(msg) => {
            if msg.contains("SCAN_IN_PROGRESS") {
                return Ok(json!({"success": false, "message": "扫描正在进行中，请稍候"}));
            }
            emit_to(
                app,
                from,
                "music-sync-complete",
                vec![json!({"success": false, "message": msg})],
            );
            Ok(json!({"success": false, "message": msg}))
        }
    }
}

async fn download_file(
    app: &AppHandle,
    state: &Arc<AppState>,
    from: &str,
    url: String,
    options: Value,
) -> Value {
    let file_name = options
        .get("fileName")
        .and_then(|v| v.as_str())
        .unwrap_or("未知文件名")
        .to_string();
    let file_type = options
        .get("fileType")
        .and_then(|v| v.as_str())
        .unwrap_or("mp3")
        .to_string();
    let path_str = options
        .get("path")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| state.paths.default_downloads_dir().to_string_lossy().to_string());
    let download_dir = PathBuf::from(&path_str);
    if let Err(e) = std::fs::create_dir_all(&download_dir) {
        return json!({"status": "error", "message": e.to_string()});
    }
    let final_file = if file_type.is_empty() {
        download_dir.join(&file_name)
    } else {
        download_dir.join(format!("{file_name}.{file_type}"))
    };
    if options.get("skipIfExist").and_then(|v| v.as_bool()).unwrap_or(false) && final_file.exists() {
        return json!({"status": "skipped", "message": "文件已存在"});
    }
    let temp_dir = download_dir.join(".splayer_temp");
    let _ = std::fs::create_dir_all(&temp_dir);
    let temp_name = if file_type.is_empty() {
        file_name.clone()
    } else {
        format!("{file_name}.{file_type}")
    };
    let temp_file = temp_dir.join(&temp_name);

    let download_meta = options.get("downloadMeta").and_then(|v| v.as_bool()).unwrap_or(false);
    let download_cover = options.get("downloadCover").and_then(|v| v.as_bool()).unwrap_or(false);
    let download_lyric = options.get("downloadLyric").and_then(|v| v.as_bool()).unwrap_or(false);
    let save_meta_file = options.get("saveMetaFile").and_then(|v| v.as_bool()).unwrap_or(false);
    let lyric = options.get("lyric").and_then(|v| v.as_str()).map(|s| s.to_string());
    let song_data = options.get("songData").cloned();
    let metadata = if download_meta && song_data.is_some() {
        let sd = song_data.clone().unwrap();
        let title = sd.get("name").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or("未知曲目");
        let artist = extract_artist_names(sd.get("artists")).join(", ");
        let artist = if artist.is_empty() { "未知艺术家".to_string() } else { artist };
        let album = match sd.get("album") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Object(o)) => o.get("name").and_then(|v| v.as_str()).unwrap_or("未知专辑").to_string(),
            _ => "未知专辑".to_string(),
        };
        let cover_url = if download_cover {
            sd.get("coverSize")
                .and_then(|cs| cs.get("l"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| sd.get("cover").and_then(|v| v.as_str()).map(|s| s.to_string()))
        } else {
            None
        };
        let album_artists = options
            .get("albumArtists")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
            .filter(|s| !s.is_empty());
        Some(native_tools::SongMetadata {
            title: title.to_string(),
            artist,
            album,
            cover_url,
            lyric: if download_lyric { lyric.clone() } else { None },
            description: Some(sd.get("alia").and_then(|v| v.as_str()).unwrap_or("").to_string()),
            album_artist: album_artists,
            genre: None,
            year: None,
            track_number: None,
            disc_number: None,
        })
    } else {
        None
    };

    let thread_count = options
        .get("threadCount")
        .and_then(|v| v.as_u64())
        .or_else(|| state.store_get("downloadThreadCount").and_then(|v| v.as_u64()))
        .unwrap_or(8) as u32;
    let enable_http2 = options
        .get("enableDownloadHttp2")
        .and_then(|v| v.as_bool())
        .or_else(|| state.store_get("enableDownloadHttp2").and_then(|v| v.as_bool()))
        .unwrap_or(true);
    let referer = options.get("referer").and_then(|v| v.as_str()).map(|s| s.to_string());
    let mut final_url = url;
    if enable_http2 && final_url.starts_with("http://") {
        final_url = final_url.replacen("http://", "https://", 1);
    }
    let task = native_tools::DownloadTask::new();
    let task = Arc::new(task);
    let song_id = song_data
        .as_ref()
        .and_then(|sd| sd.get("id"))
        .and_then(|v| match v {
            Value::Number(n) => Some(n.to_string()),
            Value::String(s) => Some(s.clone()),
            _ => None,
        })
        .unwrap_or_else(|| "0".into());
    state.downloads.lock().unwrap().insert(song_id.clone(), task.clone());

    let app_cb = app.clone();
    let from_cb = from.to_string();
    let song_id_cb = song_id.clone();
    let on_progress: native_tools::ProgressCallback = Arc::new(move |progress| {
        emit_to(
            &app_cb,
            &from_cb,
            "download-progress",
            vec![json!({
                "id": song_id_cb.parse::<i64>().ok(),
                "percent": progress.percent,
                "transferredBytes": progress.transferred_bytes,
                "totalBytes": progress.total_bytes
            })],
        );
    });

    let download_result = task
        .download(
            final_url,
            temp_file.to_string_lossy().to_string(),
            metadata,
            thread_count,
            referer,
            on_progress,
            enable_http2,
        )
        .await;
    state.downloads.lock().unwrap().remove(&song_id);
    match download_result {
        Ok(()) => {
            if let Err(e) = tokio::fs::rename(&temp_file, &final_file).await {
                return json!({"status": "error", "message": e.to_string()});
            }
            if lyric.is_some() && save_meta_file && download_lyric {
                let lrc_path = download_dir.join(format!("{file_name}.lrc"));
                if let Some(text) = &lyric {
                    let _ = tokio::fs::write(lrc_path, text).await;
                }
            }
            json!({"status": "success"})
        }
        Err(err) => {
            let _ = tokio::fs::remove_file(&temp_file).await;
            let msg = err.to_string();
            if msg.to_lowercase().contains("cancelled") || msg.to_lowercase().contains("canceled") {
                json!({"status": "cancelled", "message": "下载已取消"})
            } else {
                json!({"status": "error", "message": msg})
            }
        }
    }
}

fn extract_artist_names(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|item| match item {
                Value::String(s) => Some(s.clone()),
                Value::Object(o) => o.get("name").and_then(|v| v.as_str()).map(|s| s.to_string()),
                _ => None,
            })
            .filter(|s| !s.trim().is_empty())
            .collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => vec![s.clone()],
        _ => vec![],
    }
}

async fn analyze_audio(
    app: &AppHandle,
    state: &Arc<AppState>,
    args: &[Value],
    is_head: bool,
) -> Result<Value, String> {
    let file_path = super::str_arg(args, 0);
    let options = args.get(1).cloned().unwrap_or_else(|| json!({}));
    let max_time = options
        .get("maxAnalyzeTimeSec")
        .and_then(|v| v.as_f64())
        .unwrap_or(60.0);
    let Ok(meta) = tokio::fs::metadata(&file_path).await else {
        return Ok(Value::Null);
    };
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0);
    let size = meta.len() as i64;
    let file_key = normalize_analysis_key(&file_path);
    const CURRENT_VERSION: i64 = 13;
    let head_key = format!("{file_key}|head|{max_time}");
    let _ = app;
    if is_head {
        if let Some((data, cached_mtime, cached_size)) = state.local_music.get_analysis(&head_key) {
            if (cached_mtime - mtime_ms).abs() < 0.001 && cached_size == size {
                if let Ok(v) = serde_json::from_str::<Value>(&data) {
                    if v.get("version").and_then(|x| x.as_i64()) == Some(CURRENT_VERSION)
                        && v.get("analyze_window").is_some()
                    {
                        logger::info("ipc", &format!("Head 命中缓存: {head_key}"));
                        return Ok(v);
                    }
                }
            }
        }
    } else {
        let mut candidate_keys = vec![file_key.clone(), file_path.clone()];
        if cfg!(target_os = "windows") {
            candidate_keys.push(file_path.replace('/', "\\").to_lowercase());
            candidate_keys.push(file_path.replace('\\', "/").to_lowercase());
        }
        for key in candidate_keys {
            if let Some((data, cached_mtime, cached_size)) = state.local_music.get_analysis(&key) {
                if (cached_mtime - mtime_ms).abs() < 0.001 && cached_size == size {
                    if let Ok(v) = serde_json::from_str::<Value>(&data) {
                        if v.get("version").and_then(|x| x.as_i64()) == Some(CURRENT_VERSION)
                            && v.get("analyze_window").and_then(|x| x.as_f64()).map(|w| (w - max_time).abs() < 1.0).unwrap_or(false)
                        {
                            if key != file_key {
                                state.local_music.save_analysis(&file_key, &data, mtime_ms, size);
                            }
                            return Ok(v);
                        }
                    }
                }
            }
        }
    }
    let request_key = if is_head {
        head_key.clone()
    } else {
        format!("{file_key}|{max_time}")
    };
    // 同请求去重
    let cell = {
        let mut map = state.analysis_inflight.lock().unwrap();
        map.entry(request_key.clone())
            .or_insert_with(|| Arc::new(tokio::sync::OnceCell::new()))
            .clone()
    };
    let state_clone = state.clone();
    let file_path_clone = file_path.clone();
    let cache_key = if is_head { head_key.clone() } else { file_key.clone() };
    let result = cell
        .get_or_init(|| async move {
            let result = tokio::task::spawn_blocking(move || {
                if is_head {
                    native_tools::analyze_audio_file_head(file_path_clone, Some(max_time))
                } else {
                    native_tools::analyze_audio_file(file_path_clone, Some(max_time))
                }
            })
            .await
            .ok()
            .flatten();
            if let Some(data) = result {
                if let Ok(v) = serde_json::to_value(&data) {
                    if let Ok(text) = serde_json::to_string(&v) {
                        state_clone.local_music.save_analysis(&cache_key, &text, mtime_ms, size);
                    }
                    return v;
                }
            }
            Value::Null
        })
        .await
        .clone();
    state.analysis_inflight.lock().unwrap().remove(&request_key);
    Ok(result)
}

fn normalize_analysis_key(path: &str) -> String {
    let resolved = std::path::Path::new(path)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(path));
    let normalized = crate::paths::normalize_lexical(&resolved);
    let s = normalized.to_string_lossy().to_string();
    if cfg!(target_os = "windows") {
        s.to_lowercase()
    } else {
        s
    }
}

#[allow(dead_code)]
fn decode_marker_bytes(v: &Value) -> Option<Vec<u8>> {
    v.get("__splayer_bytes__")
        .and_then(|x| x.as_str())
        .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
}

#[allow(dead_code)]
fn unused_now() -> i64 {
    now_ms()
}
