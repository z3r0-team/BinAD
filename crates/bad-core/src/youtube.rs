use futures_util::StreamExt;
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use tokio::sync::{Mutex, Semaphore};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::artwork::fetch_artwork;
use crate::audio::{transcode_input_streaming, TrackMetadata, TranscodeOptions};
use crate::bandcamp::NativeDownloadResult;
use crate::models::{AppSettings, AudioFormat, JobStatus, ProgressUpdate, TrackEntry};
use crate::net::download_smart_input;
use crate::storage::{
    clients_override_path, format_track_stem, get_cached_yt_visitor, resolve_output_file,
    sanitize_filename, save_cached_yt_visitor, write_m3u8_playlist,
};

static VISITOR_DATA_CACHE: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn visitor_cache() -> &'static Mutex<Option<String>> {
    VISITOR_DATA_CACHE.get_or_init(|| Mutex::new(None))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InnerTubeClient {
    pub name: String,
    pub client_name: String,
    pub client_version: String,
    pub client_id_header: String,
    pub user_agent: String,
    pub device_make: String,
    pub device_model: String,
    pub os_name: String,
    pub os_version: String,
    pub android_sdk: Option<u32>,
}

fn default_clients() -> Vec<InnerTubeClient> {
    vec![
        InnerTubeClient {
            name: "visionos".into(),
            client_name: "VISIONOS".into(),
            client_version: "1.02".into(),
            client_id_header: "101".into(),
            user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15".into(),
            device_make: "Apple".into(),
            device_model: "RealityDevice17,1".into(),
            os_name: "visionOS".into(),
            os_version: "26.0".into(),
            android_sdk: None,
        },
        InnerTubeClient {
            name: "ios_producer".into(),
            client_name: "IOS_PRODUCER".into(),
            client_version: "0.147.945".into(),
            client_id_header: "92".into(),
            user_agent: "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)".into(),
            device_make: "Apple".into(),
            device_model: "iPhone16,2".into(),
            os_name: "iPhone".into(),
            os_version: "18.3.2.22D82".into(),
            android_sdk: None,
        },
        InnerTubeClient {
            name: "android_vr".into(),
            client_name: "ANDROID_VR".into(),
            client_version: "1.65.10".into(),
            client_id_header: "28".into(),
            user_agent: "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip".into(),
            device_make: "Oculus".into(),
            device_model: "Quest 3".into(),
            os_name: "Android".into(),
            os_version: "12L".into(),
            android_sdk: Some(32),
        },
        InnerTubeClient {
            name: "ios".into(),
            client_name: "IOS".into(),
            client_version: "21.26.4".into(),
            client_id_header: "5".into(),
            user_agent: "com.google.ios.youtube/21.26.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)".into(),
            device_make: "Apple".into(),
            device_model: "iPhone16,2".into(),
            os_name: "iPhone".into(),
            os_version: "18.3.2.22D82".into(),
            android_sdk: None,
        },
    ]
}

/// Supports optional future-proof `%APPDATA%\com.binnn.binatch\clients.json` override, falling back to built-in clients.
fn active_clients() -> Vec<InnerTubeClient> {
    if let Ok(raw) = fs::read_to_string(clients_override_path()) {
        if let Ok(custom) = serde_json::from_str::<Vec<InnerTubeClient>>(&raw) {
            if !custom.is_empty() {
                return custom;
            }
        }
    }
    default_clients()
}

pub async fn warm_visitor_data(client: &Client) {
    let _ = fetch_visitor_data(client, false).await;
}

pub fn extract_video_id(raw_url: &str) -> Option<String> {
    let parsed = Url::parse(raw_url.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();

    if host == "youtu.be" {
        let seg = parsed.path_segments()?.next()?;
        if seg.len() == 11 {
            return Some(seg.to_string());
        }
    }

    for (k, v) in parsed.query_pairs() {
        if k == "v" && v.len() == 11 {
            return Some(v.to_string());
        }
    }

    let segments: Vec<&str> = parsed.path_segments()?.collect();
    if segments.len() >= 2 && matches!(segments[0], "shorts" | "embed" | "live" | "v") {
        let candidate = segments[1];
        if candidate.len() == 11 {
            return Some(candidate.to_string());
        }
    }

    None
}

fn extract_playlist_id(raw_url: &str) -> Option<String> {
    let parsed = Url::parse(raw_url.trim()).ok()?;
    let path = parsed.path();
    let has_video = extract_video_id(raw_url).is_some();
    for (k, v) in parsed.query_pairs() {
        if k == "list" && !v.is_empty() && (path.starts_with("/playlist") || !has_video) {
            return Some(v.to_string());
        }
    }
    None
}

async fn fetch_visitor_data(client: &Client, force_refresh: bool) -> Option<String> {
    if !force_refresh {
        {
            let guard = visitor_cache().lock().await;
            if let Some(v) = guard.as_ref() {
                return Some(v.clone());
            }
        }
        if let Some(disk_v) = get_cached_yt_visitor() {
            let mut guard = visitor_cache().lock().await;
            *guard = Some(disk_v.clone());
            return Some(disk_v);
        }
    }

    let resp = client
        .get("https://www.youtube.com/sw.js_data")
        .header(
            reqwest::header::USER_AGENT,
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        )
        .send()
        .await
        .ok()?;
    let text = resp.text().await.ok()?;
    let re = Regex::new(r#""(Cg[a-zA-Z0-9_%-]{20,})""#).ok()?;
    let found = re.captures(&text).map(|c| c[1].to_string());

    if let Some(ref v) = found {
        {
            let mut guard = visitor_cache().lock().await;
            *guard = Some(v.clone());
        }
        save_cached_yt_visitor(v);
    }
    found
}

async fn fetch_playlist_video_ids(
    client: &Client,
    playlist_id: &str,
) -> Result<(String, Vec<String>), String> {
    let url = format!("https://www.youtube.com/playlist?list={}", playlist_id);
    let html = client
        .get(&url)
        .header(
            reqwest::header::USER_AGENT,
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        )
        .send()
        .await
        .map_err(|e| format!("Failed fetching YouTube playlist page: {}", e))?
        .error_for_status()
        .map_err(|e| format!("YouTube playlist HTTP error: {}", e))?
        .text()
        .await
        .map_err(|e| format!("Failed reading playlist HTML: {}", e))?;

    let title_re = Regex::new(r#"<title>([^<]+)</title>"#).unwrap();
    let pl_title = title_re
        .captures(&html)
        .map(|c| {
            html_escape::decode_html_entities(&c[1])
                .replace(" - YouTube", "")
                .trim()
                .to_string()
        })
        .unwrap_or_else(|| format!("Playlist {}", playlist_id));

    let vid_re = Regex::new(r#""videoId":"([a-zA-Z0-9_-]{11})""#).unwrap();
    let mut ids = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for cap in vid_re.captures_iter(&html) {
        let id = cap[1].to_string();
        if seen.insert(id.clone()) {
            ids.push(id);
        }
    }

    if ids.is_empty() {
        return Err("No videos found in playlist (private or empty)".to_string());
    }

    Ok((pl_title, ids))
}

#[derive(Clone)]
struct StreamCandidate {
    stream_url: String,
    user_agent: String,
    ext: String,
    source_label: String,
    content_length: Option<u64>,
    client_name: String,
}

struct ResolvedVideo {
    title: String,
    author: String,
    artwork_url: String,
    candidates: Vec<StreamCandidate>,
}

async fn resolve_client_streams(
    client: &Client,
    cfg: &InnerTubeClient,
    video_id: &str,
    visitor_data: Option<&str>,
    prefer_opus: bool,
) -> Result<ResolvedVideo, String> {
    let mut client_obj = json!({
        "clientName": cfg.client_name,
        "clientVersion": cfg.client_version,
        "deviceMake": cfg.device_make,
        "deviceModel": cfg.device_model,
        "userAgent": cfg.user_agent,
        "osName": cfg.os_name,
        "osVersion": cfg.os_version,
        "hl": "en",
        "gl": "US"
    });

    if let Some(sdk) = cfg.android_sdk {
        client_obj["androidSdkVersion"] = json!(sdk);
    }
    if let Some(vd) = visitor_data {
        client_obj["visitorData"] = json!(vd);
    }

    let body = json!({
        "videoId": video_id,
        "context": { "client": client_obj },
        "contentCheckOk": true,
        "racyCheckOk": true
    });

    let mut req = client
        .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
        .header(reqwest::header::USER_AGENT, &cfg.user_agent)
        .header("Content-Type", "application/json")
        .header("X-YouTube-Client-Name", &cfg.client_id_header)
        .header("X-YouTube-Client-Version", &cfg.client_version)
        .header("Origin", "https://www.youtube.com");

    if let Some(vd) = visitor_data {
        req = req.header("X-Goog-Visitor-Id", vd);
    }

    let resp = req
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("{}: network error ({})", cfg.name, e))?;

    if !resp.status().is_success() {
        return Err(format!("{}: HTTP {}", cfg.name, resp.status()));
    }

    let payload: Value = resp
        .json()
        .await
        .map_err(|e| format!("{}: invalid JSON ({})", cfg.name, e))?;

    let status = payload
        .pointer("/playabilityStatus/status")
        .and_then(|v| v.as_str())
        .unwrap_or("UNKNOWN");
    if status != "OK" {
        let reason = payload
            .pointer("/playabilityStatus/reason")
            .and_then(|v| v.as_str())
            .unwrap_or("Unavailable");
        return Err(format!("{}: {} ({})", cfg.name, status, reason));
    }

    let title = payload
        .pointer("/videoDetails/title")
        .and_then(|v| v.as_str())
        .unwrap_or("YouTube Audio")
        .trim()
        .to_string();
    let author = payload
        .pointer("/videoDetails/author")
        .and_then(|v| v.as_str())
        .unwrap_or("YouTube")
        .trim()
        .to_string();

    let artwork_url = payload
        .pointer("/videoDetails/thumbnail/thumbnails")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", video_id));

    let adaptive = payload
        .pointer("/streamingData/adaptiveFormats")
        .and_then(|v| v.as_array());
    let combined = payload
        .pointer("/streamingData/formats")
        .and_then(|v| v.as_array());

    let mut ranked: Vec<(u64, StreamCandidate)> = Vec::new();
    if let Some(list) = adaptive {
        for fmt in list {
            let mime = fmt.get("mimeType").and_then(|v| v.as_str()).unwrap_or("");
            let url = match fmt.get("url").and_then(|v| v.as_str()) {
                Some(u) if !u.is_empty() => u,
                _ => continue,
            };
            let bitrate = fmt.get("bitrate").and_then(|v| v.as_u64()).unwrap_or(0);
            let kbps = (bitrate / 1000).max(1);
            let cl = fmt
                .get("contentLength")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<u64>().ok())
                .or_else(|| fmt.get("contentLength").and_then(|v| v.as_u64()));

            if mime.starts_with("audio/webm") && mime.contains("opus") {
                let bonus = if prefer_opus { 25_000_000 } else { 8_000_000 };
                ranked.push((
                    bitrate + bonus,
                    StreamCandidate {
                        stream_url: url.to_string(),
                        user_agent: cfg.user_agent.clone(),
                        ext: "webm".to_string(),
                        source_label: format!("Opus {}k", kbps),
                        content_length: cl,
                        client_name: cfg.name.clone(),
                    },
                ));
            } else if mime.starts_with("audio/mp4") {
                let bonus = if prefer_opus { 15_000_000 } else { 25_000_000 };
                ranked.push((
                    bitrate + bonus,
                    StreamCandidate {
                        stream_url: url.to_string(),
                        user_agent: cfg.user_agent.clone(),
                        ext: "m4a".to_string(),
                        source_label: format!("AAC {}k", kbps),
                        content_length: cl,
                        client_name: cfg.name.clone(),
                    },
                ));
            }
        }
    }

    if let Some(list) = combined {
        for fmt in list {
            let mime = fmt.get("mimeType").and_then(|v| v.as_str()).unwrap_or("");
            let url = match fmt.get("url").and_then(|v| v.as_str()) {
                Some(u) if !u.is_empty() => u,
                _ => continue,
            };
            if mime.starts_with("video/mp4") {
                let bitrate = fmt.get("bitrate").and_then(|v| v.as_u64()).unwrap_or(0);
                let cl = fmt
                    .get("contentLength")
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<u64>().ok());
                ranked.push((
                    bitrate,
                    StreamCandidate {
                        stream_url: url.to_string(),
                        user_agent: cfg.user_agent.clone(),
                        ext: "mp4".to_string(),
                        source_label: "MP4 AAC".to_string(),
                        content_length: cl,
                        client_name: cfg.name.clone(),
                    },
                ));
            }
        }
    }

    ranked.sort_by(|a, b| b.0.cmp(&a.0));
    let candidates: Vec<StreamCandidate> = ranked.into_iter().map(|(_, c)| c).take(3).collect();
    if candidates.is_empty() {
        return Err(format!("{}: no downloadable audio streams found", cfg.name));
    }

    Ok(ResolvedVideo {
        title,
        author,
        artwork_url,
        candidates,
    })
}

#[allow(clippy::too_many_arguments)]
async fn download_single_video<F>(
    client: &Client,
    video_id: &str,
    output_dir: &Path,
    format: AudioFormat,
    settings: &AppSettings,
    encode_sem: &Arc<Semaphore>,
    cancel: &CancellationToken,
    base_pct: f32,
    pct_span: f32,
    display_override: Option<&str>,
    on_progress: &F,
) -> Result<NativeDownloadResult, String>
where
    F: Fn(ProgressUpdate) + Send + Sync + Clone + 'static,
{
    if cancel.is_cancelled() {
        return Err("Cancelled by user".to_string());
    }

    on_progress(ProgressUpdate::simple(
        JobStatus::Detecting,
        (base_pct + pct_span * 0.05).min(95.0),
        display_override.map(|s| s.to_string()),
        "Resolving stream...".to_string(),
    ));

    let clients = active_clients();
    let mut visitor_data = fetch_visitor_data(client, false).await;
    let mut attempt_errors: Vec<String> = Vec::new();
    let mut artwork_handle: Option<tokio::task::JoinHandle<Option<crate::artwork::ProcessedArtwork>>> = None;
    let mut resolved_artwork: Option<crate::artwork::ProcessedArtwork> = None;

    for (c_idx, cfg) in clients.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err("Cancelled by user".to_string());
        }
        if c_idx == 1 && visitor_data.is_none() {
            visitor_data = fetch_visitor_data(client, true).await;
        }

        let resolved = match resolve_client_streams(
            client,
            cfg,
            video_id,
            visitor_data.as_deref(),
            settings.prefer_opus,
        )
        .await
        {
            Ok(r) => r,
            Err(e) => {
                attempt_errors.push(e);
                continue;
            }
        };

        let shown_title = display_override
            .map(|s| s.to_string())
            .unwrap_or_else(|| resolved.title.clone());

        // Fetch cover art in background concurrently with audio stream download!
        if artwork_handle.is_none() && resolved_artwork.is_none() {
            let ac = client.clone();
            let au = resolved.artwork_url.clone();
            artwork_handle = Some(tokio::spawn(async move { fetch_artwork(&ac, &au).await }));
        }

        let stem = format_track_stem(&resolved.author, &resolved.title, settings.filename_template);
        let (final_path, skipped) =
            resolve_output_file(output_dir, &stem, format.extension(), settings.duplicate_mode);

        if skipped {
            if let Some(h) = artwork_handle.take() {
                resolved_artwork = h.await.ok().flatten();
            }
            let ambient_rgb = resolved_artwork.as_ref().map(|a| a.ambient_rgb);
            let size = fs::metadata(&final_path).map(|m| m.len()).ok();
            return Ok(NativeDownloadResult {
                title: resolved.title,
                output_path: final_path.clone(),
                preview_path: Some(final_path),
                engine: "youtube".to_string(),
                source_info: Some("Existing file".to_string()),
                artwork_url: Some(resolved.artwork_url),
                ambient_rgb,
                waveform: None,
                duration_secs: None,
                file_size_bytes: size,
                lufs: None,
                true_peak_db: None,
                tracks: None,
                skipped: true,
            });
        }

        for cand in &resolved.candidates {
            if cancel.is_cancelled() {
                return Err("Cancelled by user".to_string());
            }

            let cb_dl = on_progress.clone();
            let title_dl = shown_title.clone();
            let art_dl = Some(resolved.artwork_url.clone());
            let src_dl = Some(cand.source_label.clone());

            let dl_res = download_smart_input(
                client,
                &cand.stream_url,
                &cand.user_agent,
                &cand.ext,
                cand.content_length,
                cancel,
                move |got, total_b, speed| {
                    let frac = total_b
                        .map(|t| (got as f32 / t.max(1) as f32).clamp(0.0, 1.0))
                        .unwrap_or(0.5);
                    let pct = (base_pct + pct_span * (0.08 + frac * 0.56)).min(95.0);
                    cb_dl(ProgressUpdate {
                        status: JobStatus::Downloading,
                        progress: pct,
                        title: Some(title_dl.clone()),
                        detail: format!("Downloading ({:.0}%)", frac * 100.0),
                        artwork_url: art_dl.clone(),
                        ambient_rgb: None,
                        source_info: src_dl.clone(),
                        downloaded_bytes: Some(got),
                        total_bytes: total_b,
                        speed_bps: Some(speed),
                    });
                },
            )
            .await;

            let audio_input = match dl_res {
                Ok(inp) => inp,
                Err(e) => {
                    if cancel.is_cancelled() {
                        return Err("Cancelled by user".to_string());
                    }
                    attempt_errors.push(format!("{} ({}): {}", cand.client_name, cand.source_label, e));
                    continue;
                }
            };

            if let Some(h) = artwork_handle.take() {
                resolved_artwork = h.await.ok().flatten();
            }
            let ambient_rgb = resolved_artwork.as_ref().map(|a| a.ambient_rgb);

            let _enc_permit = encode_sem
                .acquire()
                .await
                .map_err(|_| "Encoder pool closed".to_string())?;

            let meta = TrackMetadata {
                title: Some(resolved.title.clone()),
                artist: Some(resolved.author.clone()),
                album: None,
                year: None,
                artwork: resolved_artwork.clone(),
            };

            let cb_enc = on_progress.clone();
            let title_enc = shown_title.clone();
            let art_enc = Some(resolved.artwork_url.clone());
            let src_enc = Some(cand.source_label.clone());
            let fmt_label = format.display_label();

            let opts = TranscodeOptions {
                format,
                normalize_volume: settings.normalize_volume,
                trim_silence: settings.trim_silence,
                sample_rate: settings.sample_rate,
                clip_range: None,
            };

            let enc_res = transcode_input_streaming(
                audio_input,
                &final_path,
                opts,
                Some(meta),
                cancel.clone(),
                move |frac| {
                    let pct = (base_pct + pct_span * (0.64 + frac * 0.35)).min(99.0);
                    cb_enc(ProgressUpdate {
                        status: JobStatus::Converting,
                        progress: pct,
                        title: Some(title_enc.clone()),
                        detail: format!("Encoding {} ({:.0}%)", fmt_label, frac * 100.0),
                        artwork_url: art_enc.clone(),
                        ambient_rgb,
                        source_info: src_enc.clone(),
                        downloaded_bytes: None,
                        total_bytes: None,
                        speed_bps: None,
                    });
                },
            )
            .await;

            match enc_res {
                Ok(info) => {
                    return Ok(NativeDownloadResult {
                        title: resolved.title,
                        output_path: final_path.clone(),
                        preview_path: Some(final_path),
                        engine: "youtube".to_string(),
                        source_info: Some(format!(
                            "{} · {:.1}kHz",
                            cand.source_label,
                            info.sample_rate as f32 / 1000.0
                        )),
                        artwork_url: Some(resolved.artwork_url),
                        ambient_rgb,
                        waveform: Some(info.waveform),
                        duration_secs: Some(info.duration_secs),
                        file_size_bytes: Some(info.file_size_bytes),
                        lufs: Some(info.lufs),
                        true_peak_db: Some(info.true_peak_db),
                        tracks: None,
                        skipped: false,
                    });
                }
                Err(e) => {
                    if cancel.is_cancelled() {
                        return Err("Cancelled by user".to_string());
                    }
                    attempt_errors.push(format!("{} encode ({}): {}", cand.client_name, cand.ext, e));
                }
            }
        }
    }

    Err(attempt_errors.join("\n"))
}

#[allow(clippy::too_many_arguments)]
pub async fn download_native<F>(
    client: &Client,
    url: &str,
    output_dir: &Path,
    format: AudioFormat,
    settings: &AppSettings,
    encode_sem: &Arc<Semaphore>,
    cancel: &CancellationToken,
    on_progress: F,
) -> Result<NativeDownloadResult, String>
where
    F: Fn(ProgressUpdate) + Send + Sync + Clone + 'static,
{
    if let Some(playlist_id) = extract_playlist_id(url) {
        on_progress(ProgressUpdate::simple(
            JobStatus::Detecting,
            4.0,
            None,
            "Fetching playlist...".to_string(),
        ));
        let (pl_title, video_ids) = fetch_playlist_video_ids(client, &playlist_id).await?;
        let folder = output_dir.join(sanitize_filename(&pl_title));
        fs::create_dir_all(&folder)
            .map_err(|e| format!("Failed creating playlist folder: {}", e))?;

        let total_n = video_ids.len();
        let done_n = Arc::new(AtomicUsize::new(0));
        let mut slots: Vec<Option<(TrackEntry, Option<[u8; 3]>, Option<String>)>> =
            vec![None; total_n];
        let mut last_err = String::new();
        let parallel_n = settings.concurrency.clamp(2, 3);

        let mut stream = futures_util::stream::iter(video_ids.into_iter().enumerate())
            .map(|(i, vid)| {
                let client = client.clone();
                let folder = folder.clone();
                let settings = settings.clone();
                let encode_sem = encode_sem.clone();
                let cancel = cancel.clone();
                let pl_title = pl_title.clone();
                let on_progress = on_progress.clone();
                let done_ref = done_n.clone();
                async move {
                    let base = (done_ref.load(Ordering::Relaxed) as f32 / total_n as f32) * 100.0;
                    let span = 100.0 / total_n as f32;
                    let res = download_single_video(
                        &client,
                        &vid,
                        &folder,
                        format,
                        &settings,
                        &encode_sem,
                        &cancel,
                        base,
                        span,
                        Some(&format!("{} [{}/{}]", pl_title, i + 1, total_n)),
                        &on_progress,
                    )
                    .await?;
                    done_ref.fetch_add(1, Ordering::Relaxed);
                    let entry = TrackEntry {
                        title: res.title,
                        output_path: res.output_path.to_string_lossy().to_string(),
                        duration_secs: res.duration_secs,
                        file_size_bytes: res.file_size_bytes,
                        waveform: res.waveform,
                        lufs: res.lufs,
                        true_peak_db: res.true_peak_db,
                    };
                    Ok::<_, String>((i, entry, res.ambient_rgb, res.artwork_url))
                }
            })
            .buffer_unordered(parallel_n);

        while let Some(item) = stream.next().await {
            match item {
                Ok((idx, entry, rgb, art)) => slots[idx] = Some((entry, rgb, art)),
                Err(e) => {
                    if cancel.is_cancelled() {
                        return Err("Cancelled by user".to_string());
                    }
                    last_err = e;
                }
            }
        }
        drop(stream);

        let mut ordered: Vec<TrackEntry> = Vec::new();
        let mut first_rgb: Option<[u8; 3]> = None;
        let mut first_art: Option<String> = None;
        let mut total_size = 0u64;
        let mut total_dur = 0.0f32;
        for s in slots.into_iter().flatten() {
            if first_rgb.is_none() {
                first_rgb = s.1;
            }
            if first_art.is_none() {
                first_art = s.2;
            }
            total_size += s.0.file_size_bytes.unwrap_or(0);
            total_dur += s.0.duration_secs.unwrap_or(0.0);
            ordered.push(s.0);
        }

        if ordered.is_empty() {
            return Err(format!("All tracks in playlist failed:\n{}", last_err));
        }

        write_m3u8_playlist(&folder, &pl_title, &ordered);
        let first = &ordered[0];

        return Ok(NativeDownloadResult {
            title: format!("{} ({} tracks)", pl_title, ordered.len()),
            output_path: PathBuf::from(folder),
            preview_path: Some(PathBuf::from(&first.output_path)),
            engine: "youtube".to_string(),
            source_info: Some(format!("{}/{} tracks", ordered.len(), total_n)),
            artwork_url: first_art,
            ambient_rgb: first_rgb,
            waveform: first.waveform.clone(),
            duration_secs: (total_dur > 0.0).then_some(total_dur),
            file_size_bytes: (total_size > 0).then_some(total_size),
            lufs: first.lufs,
            true_peak_db: first.true_peak_db,
            tracks: Some(ordered),
            skipped: false,
        });
    }

    let video_id = extract_video_id(url)
        .ok_or_else(|| format!("Invalid YouTube URL (no 11-char video ID): {}", url))?;

    download_single_video(
        client,
        &video_id,
        output_dir,
        format,
        settings,
        encode_sem,
        cancel,
        0.0,
        100.0,
        None,
        &on_progress,
    )
    .await
}
