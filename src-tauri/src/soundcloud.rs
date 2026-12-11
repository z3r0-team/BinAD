use futures_util::StreamExt;
use regex::Regex;
use reqwest::Client;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use tokio::sync::{Mutex, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::artwork::fetch_artwork;
use crate::audio::{transcode_input_streaming, AudioInput, TrackMetadata, TranscodeOptions};
use crate::bandcamp::NativeDownloadResult;
use crate::models::{AppSettings, AudioFormat, JobStatus, ProgressUpdate, TrackEntry};
use crate::net::download_smart_input;
use crate::storage::{
    format_track_stem, get_cached_sc_client_id, resolve_output_file, sanitize_filename,
    save_cached_sc_client_id, write_m3u8_playlist,
};

static CACHED_CLIENT_ID: OnceLock<Mutex<Option<String>>> = OnceLock::new();
const HLS_PARALLEL_SEGMENTS: usize = 6;
const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn client_id_cache() -> &'static Mutex<Option<String>> {
    CACHED_CLIENT_ID.get_or_init(|| Mutex::new(None))
}

pub async fn warm_client_id(client: &Client) {
    let _ = discover_client_id(client, false).await;
}

async fn discover_client_id(client: &Client, force_refresh: bool) -> Result<String, String> {
    if !force_refresh {
        {
            let guard = client_id_cache().lock().await;
            if let Some(id) = guard.as_ref() {
                return Ok(id.clone());
            }
        }
        if let Some(disk_id) = get_cached_sc_client_id() {
            let mut guard = client_id_cache().lock().await;
            *guard = Some(disk_id.clone());
            return Ok(disk_id);
        }
    }

    let html = client
        .get("https://soundcloud.com")
        .header(reqwest::header::USER_AGENT, BROWSER_UA)
        .send()
        .await
        .map_err(|e| format!("Failed fetching soundcloud.com: {}", e))?
        .text()
        .await
        .map_err(|e| format!("Failed reading soundcloud.com HTML: {}", e))?;

    let script_re = Regex::new(r#"src="(https://a-v2\.sndcdn\.com/assets/[^"]+\.js)""#).unwrap();
    let cid_re = Regex::new(r#"client_id\s*:\s*"([a-zA-Z0-9]{20,40})""#).unwrap();

    let scripts: Vec<String> = script_re
        .captures_iter(&html)
        .map(|c| c[1].to_string())
        .collect();

    for script_url in scripts.into_iter().rev().take(10) {
        if let Ok(resp) = client.get(&script_url).send().await {
            if let Ok(js) = resp.text().await {
                if let Some(caps) = cid_re.captures(&js) {
                    let cid = caps[1].to_string();
                    {
                        let mut guard = client_id_cache().lock().await;
                        *guard = Some(cid.clone());
                    }
                    save_cached_sc_client_id(&cid);
                    return Ok(cid);
                }
            }
        }
    }

    Err("Could not discover SoundCloud client_id".to_string())
}

/// Downloads HLS segments in parallel (6 workers) directly into RAM (`AudioInput::InMemory`),
/// zero `%TEMP%` writes and zero Windows Defender scan delay!
async fn download_hls_in_memory<F>(
    client: &Client,
    m3u8_url: &str,
    ext: &str,
    cancel: &CancellationToken,
    on_progress: F,
) -> Result<AudioInput, String>
where
    F: Fn(usize, usize, u64, u64) + Send + Sync + 'static,
{
    if cancel.is_cancelled() {
        return Err("Cancelled by user".to_string());
    }

    let playlist = tokio::select! {
        _ = cancel.cancelled() => return Err("Cancelled by user".to_string()),
        r = client.get(m3u8_url).header(reqwest::header::USER_AGENT, BROWSER_UA).send() => {
            r.map_err(|e| format!("Failed fetching SoundCloud HLS playlist: {}", e))?
             .error_for_status()
             .map_err(|e| format!("SoundCloud HLS HTTP error: {}", e))?
             .text()
             .await
             .map_err(|e| format!("Failed reading HLS playlist: {}", e))?
        }
    };

    let base_url = url::Url::parse(m3u8_url).ok();
    let map_re = Regex::new(r#"#EXT-X-MAP:[^\r\n]*URI="([^"]+)""#).unwrap();

    let mut segment_urls: Vec<String> = Vec::new();
    for cap in map_re.captures_iter(&playlist) {
        let uri = cap[1].trim();
        if uri.starts_with("http://") || uri.starts_with("https://") {
            segment_urls.push(uri.to_string());
        } else if let Some(joined) = base_url.as_ref().and_then(|b| b.join(uri).ok()) {
            segment_urls.push(joined.to_string());
        }
    }
    for line in playlist
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        if line.starts_with("http://") || line.starts_with("https://") {
            segment_urls.push(line.to_string());
        } else if let Some(joined) = base_url.as_ref().and_then(|b| b.join(line).ok()) {
            segment_urls.push(joined.to_string());
        }
    }

    let total_segs = segment_urls.len();
    if total_segs == 0 {
        return Err("SoundCloud HLS playlist contained no audio segments".to_string());
    }

    let done_count = Arc::new(AtomicUsize::new(0));
    let byte_count = Arc::new(AtomicU64::new(0));
    let started = Instant::now();
    let cb = Arc::new(on_progress);

    let indexed_jobs: Vec<(usize, String)> = segment_urls.into_iter().enumerate().collect();
    let mut results: Vec<Option<Vec<u8>>> = vec![None; total_segs];

    let mut stream = futures_util::stream::iter(indexed_jobs)
        .map(|(idx, seg_url)| {
            let client = client.clone();
            let cancel = cancel.clone();
            let done = done_count.clone();
            let bytes_acc = byte_count.clone();
            let cb_inner = cb.clone();
            async move {
                let mut last_err = String::new();
                for attempt in 0..3u32 {
                    if cancel.is_cancelled() {
                        return Err("Cancelled by user".to_string());
                    }
                    if attempt > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(250 * (1 << attempt)))
                            .await;
                    }
                    let req = client
                        .get(&seg_url)
                        .header(reqwest::header::USER_AGENT, BROWSER_UA);
                    let resp = match tokio::select! {
                        _ = cancel.cancelled() => return Err("Cancelled by user".to_string()),
                        r = req.send() => r,
                    } {
                        Ok(r) => r,
                        Err(e) => {
                            last_err = format!("HLS segment {} error: {}", idx, e);
                            continue;
                        }
                    };

                    if !resp.status().is_success() {
                        last_err = format!("HLS segment {} HTTP {}", idx, resp.status());
                        continue;
                    }

                    match tokio::select! {
                        _ = cancel.cancelled() => return Err("Cancelled by user".to_string()),
                        b = resp.bytes() => b,
                    } {
                        Ok(data) => {
                            let len = data.len() as u64;
                            let d = done.fetch_add(1, Ordering::Relaxed) + 1;
                            let total_b = bytes_acc.fetch_add(len, Ordering::Relaxed) + len;
                            let elapsed = started.elapsed().as_secs_f64().max(0.05);
                            let speed = (total_b as f64 / elapsed) as u64;
                            cb_inner(d, total_segs, total_b, speed);
                            return Ok((idx, data.to_vec()));
                        }
                        Err(e) => {
                            last_err = format!("HLS segment {} body error: {}", idx, e);
                        }
                    }
                }
                Err(last_err)
            }
        })
        .buffer_unordered(HLS_PARALLEL_SEGMENTS);

    while let Some(res) = stream.next().await {
        let (idx, data) = res?;
        results[idx] = Some(data);
    }

    let total_bytes: usize = results.iter().flatten().map(|v| v.len()).sum();
    if total_bytes == 0 {
        return Err("SoundCloud HLS stream returned zero bytes".to_string());
    }

    // Keep < 24 MiB directly in RAM; spill longer DJ mixes cleanly to disk
    if total_bytes < 24 * 1024 * 1024 {
        let mut combined = Vec::with_capacity(total_bytes);
        for chunk in results.into_iter().flatten() {
            combined.extend_from_slice(&chunk);
        }
        return Ok(AudioInput::InMemory {
            bytes: combined,
            ext: ext.to_string(),
        });
    }

    let temp_path = crate::storage::temp_dir_path().join(format!(
        "bad_sc_hls_{}.{}",
        uuid::Uuid::new_v4(),
        ext
    ));
    let mut out_file = tokio::fs::File::create(&temp_path)
        .await
        .map_err(|e| format!("Failed creating HLS temp file: {}", e))?;
    use tokio::io::AsyncWriteExt;
    for chunk in results.into_iter().flatten() {
        out_file
            .write_all(&chunk)
            .await
            .map_err(|e| format!("Failed writing HLS temp file: {}", e))?;
    }
    out_file.flush().await.ok();

    Ok(AudioInput::TempFile {
        path: temp_path,
        ext: ext.to_string(),
    })
}

#[allow(clippy::too_many_arguments)]
async fn download_single_track<F>(
    client: &Client,
    client_id: &str,
    track: &Value,
    output_dir: &Path,
    format: AudioFormat,
    settings: &AppSettings,
    encode_sem: &Arc<Semaphore>,
    cancel: &CancellationToken,
    album_name: Option<&str>,
    base_pct: f32,
    pct_span: f32,
    on_progress: &F,
) -> Result<NativeDownloadResult, String>
where
    F: Fn(ProgressUpdate) + Send + Sync + Clone + 'static,
{
    if cancel.is_cancelled() {
        return Err("Cancelled by user".to_string());
    }

    if track
        .get("policy")
        .and_then(|v| v.as_str())
        .map(|p| p.eq_ignore_ascii_case("SNIP"))
        .unwrap_or(false)
    {
        return Err("Preview-only track (SoundCloud Go+ SNIP)".to_string());
    }

    let title = track
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("SoundCloud Track")
        .trim()
        .to_string();
    let artist = track
        .get("user")
        .and_then(|u| u.get("username"))
        .and_then(|v| v.as_str())
        .unwrap_or("SoundCloud")
        .trim()
        .to_string();
    let year = track
        .get("created_at")
        .and_then(|v| v.as_str())
        .and_then(|s| s.get(0..4))
        .map(|s| s.to_string());
    let art_url = track
        .get("artwork_url")
        .and_then(|v| v.as_str())
        .or_else(|| track.pointer("/user/avatar_url").and_then(|v| v.as_str()))
        .map(|u| u.replace("-large.", "-t500x500."));

    let display_title = format!("{} - {}", artist, title);
    let stem = format_track_stem(&artist, &title, settings.filename_template);
    let (final_path, skipped) =
        resolve_output_file(output_dir, &stem, format.extension(), settings.duplicate_mode);

    // Fetch cover art concurrently with stream download (zero startup delay!)
    let art_client = client.clone();
    let art_url_bg = art_url.clone();
    let artwork_task = tokio::spawn(async move {
        match art_url_bg {
            Some(u) => fetch_artwork(&art_client, &u).await,
            None => None,
        }
    });

    if skipped {
        let artwork = artwork_task.await.ok().flatten();
        let ambient_rgb = artwork.as_ref().map(|a| a.ambient_rgb);
        let size = fs::metadata(&final_path).map(|m| m.len()).ok();
        return Ok(NativeDownloadResult {
            title: display_title,
            output_path: final_path.clone(),
            preview_path: Some(final_path),
            engine: "soundcloud".to_string(),
            source_info: Some("Existing file".to_string()),
            artwork_url: art_url,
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

    let track_auth = track
        .get("track_authorization")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let transcodings = track
        .get("media")
        .and_then(|m| m.get("transcodings"))
        .and_then(|t| t.as_array())
        .ok_or_else(|| "SoundCloud track has no media transcodings".to_string())?;

    let is_mp3_mime = |mime: &str| mime == "audio/mpeg" || mime.starts_with("audio/mpeg;");
    let is_mp4_mime = |mime: &str| mime.starts_with("audio/mp4") || mime.contains("mp4a");

    let mut ranked: Vec<(&Value, &'static str, &'static str, &'static str)> = Vec::new();
    for t in transcodings {
        let proto = t.pointer("/format/protocol").and_then(|v| v.as_str()).unwrap_or("");
        let mime = t.pointer("/format/mime_type").and_then(|v| v.as_str()).unwrap_or("");
        let quality = t.get("quality").and_then(|v| v.as_str()).unwrap_or("");
        if proto == "hls" && is_mp4_mime(mime) && quality == "sq" {
            ranked.push((t, "hls", "m4a", "AAC 160k HLS"));
        }
    }
    for t in transcodings {
        let proto = t.pointer("/format/protocol").and_then(|v| v.as_str()).unwrap_or("");
        let mime = t.pointer("/format/mime_type").and_then(|v| v.as_str()).unwrap_or("");
        if proto == "progressive" && is_mp3_mime(mime) {
            ranked.push((t, "progressive", "mp3", "MP3 128k"));
        }
    }
    for t in transcodings {
        let proto = t.pointer("/format/protocol").and_then(|v| v.as_str()).unwrap_or("");
        let mime = t.pointer("/format/mime_type").and_then(|v| v.as_str()).unwrap_or("");
        let quality = t.get("quality").and_then(|v| v.as_str()).unwrap_or("");
        if proto == "hls" && is_mp4_mime(mime) && quality != "sq" {
            ranked.push((t, "hls", "m4a", "AAC 96k HLS"));
        }
    }
    for t in transcodings {
        let proto = t.pointer("/format/protocol").and_then(|v| v.as_str()).unwrap_or("");
        let mime = t.pointer("/format/mime_type").and_then(|v| v.as_str()).unwrap_or("");
        if proto == "hls" && is_mp3_mime(mime) {
            ranked.push((t, "hls", "mp3", "MP3 128k HLS"));
        }
    }

    if ranked.is_empty() {
        return Err("No supported MP3 or AAC transcoding found".to_string());
    }

    let mut chosen_stream: Option<(String, &'static str, &'static str, &'static str)> = None;
    let mut last_auth_err = String::new();

    for (cand, proto, ext, label) in ranked {
        let transcode_api = match cand.get("url").and_then(|v| v.as_str()) {
            Some(u) => u,
            None => continue,
        };
        let sep = if transcode_api.contains('?') { "&" } else { "?" };
        let auth_url = if !track_auth.is_empty() {
            format!(
                "{}{}client_id={}&track_authorization={}",
                transcode_api,
                sep,
                client_id,
                urlencoding_minimal(track_auth)
            )
        } else {
            format!("{}{}client_id={}", transcode_api, sep, client_id)
        };

        match client
            .get(&auth_url)
            .header(reqwest::header::USER_AGENT, BROWSER_UA)
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(stream_json) = resp.json::<Value>().await {
                    if let Some(u) = stream_json.get("url").and_then(|v| v.as_str()) {
                        chosen_stream = Some((u.to_string(), proto, ext, label));
                        break;
                    }
                }
            }
            Ok(resp) => last_auth_err = format!("HTTP {}", resp.status()),
            Err(e) => last_auth_err = format!("{}", e),
        }
    }

    let (direct_stream_url, protocol, src_ext, src_label) = chosen_stream.ok_or_else(|| {
        format!("Failed authorizing SoundCloud stream ({})", last_auth_err)
    })?;

    let cb_dl = on_progress.clone();
    let dt_dl = display_title.clone();
    let art_dl = art_url.clone();

    let audio_input = if protocol == "hls" {
        download_hls_in_memory(
            client,
            &direct_stream_url,
            src_ext,
            cancel,
            move |done, total, bytes, speed| {
                let frac = (done as f32 / total.max(1) as f32).clamp(0.0, 1.0);
                let pct = (base_pct + pct_span * (0.08 + frac * 0.56)).min(95.0);
                cb_dl(ProgressUpdate {
                    status: JobStatus::Downloading,
                    progress: pct,
                    title: Some(dt_dl.clone()),
                    detail: format!("HLS {}/{} segments", done, total),
                    artwork_url: art_dl.clone(),
                    ambient_rgb: None,
                    source_info: Some(src_label.to_string()),
                    downloaded_bytes: Some(bytes),
                    total_bytes: None,
                    speed_bps: Some(speed),
                });
            },
        )
        .await?
    } else {
        download_smart_input(
            client,
            &direct_stream_url,
            BROWSER_UA,
            src_ext,
            None,
            cancel,
            move |got, total_b, speed| {
                let frac = total_b
                    .map(|t| (got as f32 / t.max(1) as f32).clamp(0.0, 1.0))
                    .unwrap_or(0.5);
                let pct = (base_pct + pct_span * (0.08 + frac * 0.56)).min(95.0);
                cb_dl(ProgressUpdate {
                    status: JobStatus::Downloading,
                    progress: pct,
                    title: Some(dt_dl.clone()),
                    detail: format!("Downloading ({:.0}%)", frac * 100.0),
                    artwork_url: art_dl.clone(),
                    ambient_rgb: None,
                    source_info: Some(src_label.to_string()),
                    downloaded_bytes: Some(got),
                    total_bytes: total_b,
                    speed_bps: Some(speed),
                });
            },
        )
        .await?
    };

    let artwork = artwork_task.await.ok().flatten();
    let ambient_rgb = artwork.as_ref().map(|a| a.ambient_rgb);

    let _enc_permit = encode_sem
        .acquire()
        .await
        .map_err(|_| "Encoder pool closed".to_string())?;

    let meta = TrackMetadata {
        title: Some(title),
        artist: Some(artist),
        album: album_name.map(|s| s.to_string()),
        year,
        artwork,
    };

    let cb_enc = on_progress.clone();
    let dt_enc = display_title.clone();
    let art_enc = art_url.clone();
    let fmt_label = format.display_label();

    let opts = TranscodeOptions {
        format,
        normalize_volume: settings.normalize_volume,
        trim_silence: settings.trim_silence,
        sample_rate: settings.sample_rate,
        clip_range: None,
    };

    let info = transcode_input_streaming(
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
                title: Some(dt_enc.clone()),
                detail: format!("Encoding {} ({:.0}%)", fmt_label, frac * 100.0),
                artwork_url: art_enc.clone(),
                ambient_rgb,
                source_info: Some(src_label.to_string()),
                downloaded_bytes: None,
                total_bytes: None,
                speed_bps: None,
            });
        },
    )
    .await?;

    Ok(NativeDownloadResult {
        title: display_title,
        output_path: final_path.clone(),
        preview_path: Some(final_path),
        engine: "soundcloud".to_string(),
        source_info: Some(format!(
            "{} · {:.1}kHz",
            if info.pass_through { "MP3 128k · Direct" } else { src_label },
            info.sample_rate as f32 / 1000.0
        )),
        artwork_url: art_url,
        ambient_rgb,
        waveform: Some(info.waveform),
        duration_secs: Some(info.duration_secs),
        file_size_bytes: Some(info.file_size_bytes),
        lufs: Some(info.lufs),
        true_peak_db: Some(info.true_peak_db),
        tracks: None,
        skipped: false,
    })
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
    if cancel.is_cancelled() {
        return Err("Cancelled by user".to_string());
    }

    on_progress(ProgressUpdate::simple(
        JobStatus::Detecting,
        5.0,
        None,
        "Resolving SoundCloud link...".to_string(),
    ));

    let resolved_page_url = if url.contains("on.soundcloud.com") || url.contains("snd.sc") {
        let resp = client
            .get(url)
            .header(reqwest::header::USER_AGENT, BROWSER_UA)
            .send()
            .await
            .map_err(|e| format!("Failed resolving short URL: {}", e))?;
        resp.url().to_string()
    } else {
        url.to_string()
    };

    let mut client_id = discover_client_id(client, false).await?;
    let mut resolved_opt: Option<Value> = None;

    for attempt in 0..2 {
        let api_url = format!(
            "https://api-v2.soundcloud.com/resolve?url={}&client_id={}",
            urlencoding_minimal(&resolved_page_url),
            client_id
        );
        let resp = client
            .get(&api_url)
            .header(reqwest::header::USER_AGENT, BROWSER_UA)
            .send()
            .await
            .map_err(|e| format!("SoundCloud resolve failed: {}", e))?;

        if (resp.status().as_u16() == 401 || resp.status().as_u16() == 403) && attempt == 0 {
            client_id = discover_client_id(client, true).await?;
            continue;
        }

        let val: Value = resp
            .error_for_status()
            .map_err(|e| format!("SoundCloud API error: {}", e))?
            .json()
            .await
            .map_err(|e| format!("Failed parsing SoundCloud JSON: {}", e))?;
        resolved_opt = Some(val);
        break;
    }

    let resolved = resolved_opt.ok_or_else(|| "SoundCloud resolve failed".to_string())?;
    let kind = resolved.get("kind").and_then(|v| v.as_str()).unwrap_or("");

    if kind == "playlist" {
        let pl_title = resolved
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("SoundCloud Playlist")
            .trim()
            .to_string();
        let pl_art = resolved
            .get("artwork_url")
            .and_then(|v| v.as_str())
            .map(|u| u.replace("-large.", "-t500x500."));
        let tracks = resolved
            .get("tracks")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "SoundCloud playlist contains no tracks".to_string())?;

        let mut hydrated_tracks: Vec<Value> = Vec::new();
        let mut missing_ids: Vec<String> = Vec::new();
        for t in tracks {
            if t.get("media").is_some() {
                hydrated_tracks.push(t.clone());
            } else if let Some(id) = t.get("id").and_then(|v| v.as_u64()) {
                missing_ids.push(id.to_string());
            }
        }
        for chunk in missing_ids.chunks(20) {
            let batch_url = format!(
                "https://api-v2.soundcloud.com/tracks?ids={}&client_id={}",
                chunk.join(","),
                client_id
            );
            if let Ok(r) = client.get(&batch_url).send().await {
                if let Ok(arr) = r.json::<Vec<Value>>().await {
                    hydrated_tracks.extend(arr);
                }
            }
        }

        if hydrated_tracks.is_empty() {
            return Err("No downloadable tracks found in playlist".to_string());
        }

        let folder = output_dir.join(sanitize_filename(&pl_title));
        fs::create_dir_all(&folder)
            .map_err(|e| format!("Failed creating playlist folder: {}", e))?;

        let total_n = hydrated_tracks.len();
        let done_n = Arc::new(AtomicUsize::new(0));
        let mut slots: Vec<Option<(TrackEntry, Option<[u8; 3]>, Option<String>)>> =
            vec![None; total_n];
        let mut last_err = String::new();
        let parallel_n = settings.concurrency.clamp(2, 3);

        let mut stream = futures_util::stream::iter(hydrated_tracks.into_iter().enumerate())
            .map(|(idx, tr)| {
                let client = client.clone();
                let cid = client_id.clone();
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
                    let res = download_single_track(
                        &client,
                        &cid,
                        &tr,
                        &folder,
                        format,
                        &settings,
                        &encode_sem,
                        &cancel,
                        Some(&pl_title),
                        base,
                        span,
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
                    Ok::<_, String>((idx, entry, res.ambient_rgb, res.artwork_url))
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
        let mut first_art: Option<String> = pl_art;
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
            engine: "soundcloud".to_string(),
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

    if kind != "track" {
        return Err(format!("Unsupported SoundCloud resource type: '{}'", kind));
    }

    download_single_track(
        client,
        &client_id,
        &resolved,
        output_dir,
        format,
        settings,
        encode_sem,
        cancel,
        None,
        0.0,
        100.0,
        &on_progress,
    )
    .await
}

fn urlencoding_minimal(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}
