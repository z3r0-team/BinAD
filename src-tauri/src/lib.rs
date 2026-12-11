mod artwork;
mod audio;
mod bandcamp;
mod detector;
mod downloader;
mod dsp;
mod models;
mod net;
mod platform;
mod soundcloud;
mod storage;
mod youtube;

use base64::Engine as _;
use chrono::Local;
use id3::TagLike;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use tauri::menu::{Menu, MenuItem};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use tauri::WindowEvent;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::audio::{transcode_input_streaming, AudioInput, TrackMetadata, TranscodeOptions};
use crate::detector::{clean_url, detect_platform, fetch_link_preview, parse_batch_input};
use crate::downloader::{spawn_download_job, sync_taskbar_progress, AppState};
use crate::models::{
    AppSettings, ClipExportRequest, DetectedLink, DownloadJob, DuplicateMode, GlassMode, JobStatus,
    LinkPreview, Platform, QueueRequest, ReconvertRequest, SampleRateMode,
};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::models::ThemeMode;
use crate::storage::{
    init_app_paths, load_settings, resolve_output_file, save_history, save_settings,
    sweep_stale_temp_and_part_files,
};

#[tauri::command]
async fn detect_links(state: State<'_, AppState>, input: String) -> Result<Vec<DetectedLink>, String> {
    let jobs = state.jobs.lock().await;
    Ok(parse_batch_input(&input, &jobs))
}

#[tauri::command]
async fn preview_link(state: State<'_, AppState>, url: String) -> Result<LinkPreview, String> {
    fetch_link_preview(&state.http_client, &url)
        .await
        .ok_or_else(|| "Preview unavailable".to_string())
}

#[tauri::command]
fn get_settings() -> AppSettings {
    load_settings()
}

#[tauri::command]
async fn update_settings(
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    let mut normalized = settings;
    normalized.concurrency = normalized.concurrency.clamp(1, 4);
    save_settings(&normalized)?;
    state.set_concurrency(normalized.concurrency).await;
    Ok(normalized)
}

#[tauri::command]
async fn get_jobs(state: State<'_, AppState>) -> Result<Vec<DownloadJob>, String> {
    let list = state.jobs.lock().await;
    Ok(list.clone())
}

#[tauri::command]
async fn enqueue_downloads(
    app: AppHandle,
    state: State<'_, AppState>,
    request: QueueRequest,
) -> Result<Vec<DownloadJob>, String> {
    let settings = load_settings();
    let net_sem = state.net_sem.lock().await.clone();
    let mut created = Vec::new();
    let now_str = Local::now().format("%H:%M").to_string();

    for raw_url in request.urls {
        let cleaned = clean_url(&raw_url);
        if cleaned.is_empty() {
            continue;
        }
        let platform = detect_platform(&cleaned);
        let job = DownloadJob {
            id: Uuid::new_v4().to_string(),
            url: cleaned,
            platform,
            format: request.format,
            status: JobStatus::Queued,
            progress: 0.0,
            title: None,
            detail: "Queued".to_string(),
            engine: None,
            source_info: None,
            artwork_url: None,
            ambient_rgb: None,
            waveform: None,
            duration_secs: None,
            file_size_bytes: None,
            lufs: None,
            true_peak_db: None,
            downloaded_bytes: None,
            total_bytes: None,
            speed_bps: None,
            output_path: None,
            preview_path: None,
            tracks: None,
            error_log_path: None,
            error_summary: None,
            created_at: now_str.clone(),
        };
        created.push(job);
    }

    if created.is_empty() {
        return Ok(created);
    }

    let snapshot = {
        let mut list = state.jobs.lock().await;
        for j in created.iter().rev() {
            list.insert(0, j.clone());
        }
        list.clone()
    };
    sync_taskbar_progress(&app, &snapshot).await;

    for job in &created {
        spawn_download_job(
            app.clone(),
            state.jobs.clone(),
            state.cancels.clone(),
            net_sem.clone(),
            state.encode_sem.clone(),
            state.http_client.clone(),
            job.clone(),
            settings.clone(),
        );
    }

    Ok(created)
}

#[tauri::command]
async fn reorder_job(
    state: State<'_, AppState>,
    job_id: String,
    target_index: usize,
) -> Result<Vec<DownloadJob>, String> {
    Ok(state.reorder_job(&job_id, target_index).await)
}

#[tauri::command]
async fn cancel_job(
    app: AppHandle,
    state: State<'_, AppState>,
    job_id: String,
) -> Result<(), String> {
    let token = {
        let map = state.cancels.lock().await;
        map.get(&job_id).cloned()
    };
    if let Some(t) = token {
        t.cancel();
    }
    let snapshot = state.jobs.lock().await.clone();
    sync_taskbar_progress(&app, &snapshot).await;
    Ok(())
}

#[tauri::command]
async fn cancel_all(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let tokens: Vec<_> = {
        let map = state.cancels.lock().await;
        map.values().cloned().collect()
    };
    for t in tokens {
        t.cancel();
    }
    let snapshot = state.jobs.lock().await.clone();
    sync_taskbar_progress(&app, &snapshot).await;
    Ok(())
}

#[tauri::command]
async fn retry_job(
    app: AppHandle,
    state: State<'_, AppState>,
    job_id: String,
) -> Result<Option<DownloadJob>, String> {
    let settings = load_settings();
    let net_sem = state.net_sem.lock().await.clone();

    let reset_job = {
        let mut list = state.jobs.lock().await;
        if let Some(item) = list.iter_mut().find(|j| j.id == job_id) {
            item.status = JobStatus::Queued;
            item.progress = 0.0;
            item.detail = "Queued (retrying)".to_string();
            item.error_summary = None;
            item.error_log_path = None;
            item.speed_bps = None;
            Some(item.clone())
        } else {
            None
        }
    };

    if let Some(job) = reset_job.clone() {
        spawn_download_job(
            app,
            state.jobs.clone(),
            state.cancels.clone(),
            net_sem,
            state.encode_sem.clone(),
            state.http_client.clone(),
            job,
            settings,
        );
    }

    Ok(reset_job)
}

#[tauri::command]
async fn retry_all_failed(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<DownloadJob>, String> {
    let settings = load_settings();
    let net_sem = state.net_sem.lock().await.clone();

    let to_retry: Vec<DownloadJob> = {
        let mut list = state.jobs.lock().await;
        let mut res = Vec::new();
        for item in list.iter_mut() {
            if item.status == JobStatus::Failed || item.status == JobStatus::Cancelled {
                item.status = JobStatus::Queued;
                item.progress = 0.0;
                item.detail = "Queued (retrying)".to_string();
                item.error_summary = None;
                item.error_log_path = None;
                item.speed_bps = None;
                res.push(item.clone());
            }
        }
        res
    };

    for job in &to_retry {
        spawn_download_job(
            app.clone(),
            state.jobs.clone(),
            state.cancels.clone(),
            net_sem.clone(),
            state.encode_sem.clone(),
            state.http_client.clone(),
            job.clone(),
            settings.clone(),
        );
    }

    Ok(to_retry)
}

#[tauri::command]
async fn remove_job(state: State<'_, AppState>, job_id: String) -> Result<(), String> {
    let mut list = state.jobs.lock().await;
    list.retain(|j| j.id != job_id);
    save_history(&list);
    Ok(())
}

#[tauri::command]
async fn clear_finished(state: State<'_, AppState>) -> Result<Vec<DownloadJob>, String> {
    let mut list = state.jobs.lock().await;
    list.retain(|j| {
        !matches!(
            j.status,
            JobStatus::Done | JobStatus::Failed | JobStatus::Cancelled
        )
    });
    save_history(&list);
    Ok(list.clone())
}

fn read_local_metadata(source_path: &Path, fallback_title: Option<&str>) -> TrackMetadata {
    let mut meta = TrackMetadata {
        title: fallback_title.map(|s| s.to_string()).or_else(|| {
            source_path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
        }),
        artist: None,
        album: None,
        year: None,
        artwork: None,
    };

    if let Ok(tag) = id3::Tag::read_from_path(source_path) {
        if let Some(t) = tag.title() {
            meta.title = Some(t.to_string());
        }
        if let Some(a) = tag.artist() {
            meta.artist = Some(a.to_string());
        }
        if let Some(al) = tag.album() {
            meta.album = Some(al.to_string());
        }
        if let Some(y) = tag.year() {
            meta.year = Some(y.to_string());
        }
        if let Some(pic) = tag.pictures().next() {
            if let Ok(img) = image::load_from_memory(&pic.data) {
                let mut jpeg_bytes = Vec::new();
                if img
                    .write_to(
                        &mut std::io::Cursor::new(&mut jpeg_bytes),
                        image::ImageFormat::Jpeg,
                    )
                    .is_ok()
                {
                    meta.artwork = Some(crate::artwork::ProcessedArtwork {
                        jpeg_bytes,
                        width: img.width(),
                        height: img.height(),
                        ambient_rgb: [120, 128, 140],
                    });
                }
            }
        }
    }

    meta
}

fn infer_platform_from_path(path: &Path) -> Platform {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    if lower.contains("soundcloud") {
        Platform::Soundcloud
    } else if lower.contains("bandcamp") {
        Platform::Bandcamp
    } else if lower.contains("youtube") {
        Platform::Youtube
    } else {
        Platform::Unknown
    }
}

fn format_mmss_tag(secs: f32) -> String {
    let s = secs.max(0.0).round() as u32;
    format!("{:02}-{:02}", s / 60, s % 60)
}

#[tauri::command]
async fn reconvert_local_file(
    app: AppHandle,
    state: State<'_, AppState>,
    request: ReconvertRequest,
) -> Result<DownloadJob, String> {
    let src = PathBuf::from(&request.source_path);
    if !src.is_file() {
        return Err(format!("Source file not found: {}", request.source_path));
    }

    let settings = load_settings();
    let parent = src
        .parent()
        .ok_or_else(|| "Invalid source directory".to_string())?;
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "audio".to_string());
    let src_ext = src
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let (output_path, _) = resolve_output_file(
        parent,
        &stem,
        request.format.extension(),
        DuplicateMode::Rename,
    );

    let meta = read_local_metadata(&src, request.title.as_deref());
    let input = AudioInput::ReadOnlyFile {
        path: src.clone(),
        ext: src_ext,
    };

    let _permit = state
        .encode_sem
        .acquire()
        .await
        .map_err(|_| "Encoder pool unavailable".to_string())?;

    let opts = TranscodeOptions {
        format: request.format,
        normalize_volume: settings.normalize_volume,
        trim_silence: false,
        sample_rate: settings.sample_rate,
        clip_range: None,
    };

    let res = transcode_input_streaming(
        input,
        &output_path,
        opts,
        Some(meta),
        CancellationToken::new(),
        |_| {},
    )
    .await?;

    let (src_artwork, src_ambient, src_url, src_platform) = {
        let list = state.jobs.lock().await;
        let found = list.iter().find(|j| {
            j.output_path.as_deref() == Some(request.source_path.as_str())
                || j.preview_path.as_deref() == Some(request.source_path.as_str())
        });
        (
            found.and_then(|j| j.artwork_url.clone()),
            found.and_then(|j| j.ambient_rgb),
            found
                .map(|j| j.url.clone())
                .unwrap_or_else(|| request.source_path.clone()),
            found
                .map(|j| j.platform)
                .unwrap_or_else(|| infer_platform_from_path(&src)),
        )
    };

    let display_title = request
        .title
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| stem.clone());

    let new_job = DownloadJob {
        id: Uuid::new_v4().to_string(),
        url: src_url,
        platform: src_platform,
        format: request.format,
        status: JobStatus::Done,
        progress: 100.0,
        title: Some(display_title),
        detail: format!("Converted locally to {}", request.format.display_label()),
        engine: Some("local".to_string()),
        source_info: Some(format!(
            "Local · {:.1}kHz",
            res.sample_rate as f32 / 1000.0
        )),
        artwork_url: src_artwork,
        ambient_rgb: src_ambient,
        waveform: Some(res.waveform),
        duration_secs: Some(res.duration_secs),
        file_size_bytes: Some(res.file_size_bytes),
        lufs: Some(res.lufs),
        true_peak_db: Some(res.true_peak_db),
        downloaded_bytes: None,
        total_bytes: None,
        speed_bps: None,
        output_path: Some(output_path.to_string_lossy().to_string()),
        preview_path: Some(output_path.to_string_lossy().to_string()),
        tracks: None,
        error_log_path: None,
        error_summary: None,
        created_at: Local::now().format("%H:%M").to_string(),
    };

    {
        let mut list = state.jobs.lock().await;
        list.insert(0, new_job.clone());
        save_history(&list);
    }
    let _ = app.emit("job-updated", new_job.clone());

    Ok(new_job)
}

#[tauri::command]
async fn export_audio_clip(
    app: AppHandle,
    state: State<'_, AppState>,
    request: ClipExportRequest,
) -> Result<DownloadJob, String> {
    let src = PathBuf::from(&request.source_path);
    if !src.is_file() {
        return Err(format!("Source file not found: {}", request.source_path));
    }
    if request.end_secs <= request.start_secs + 0.1 {
        return Err("Clip range must be at least 0.1 seconds".to_string());
    }

    let parent = src
        .parent()
        .ok_or_else(|| "Invalid source directory".to_string())?;
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "audio".to_string());
    let src_ext = src
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let clip_label = format!(
        "{} (clip {}_{})",
        stem,
        format_mmss_tag(request.start_secs),
        format_mmss_tag(request.end_secs)
    );
    let (output_path, _) = resolve_output_file(
        parent,
        &clip_label,
        request.format.extension(),
        DuplicateMode::Rename,
    );

    let mut meta = read_local_metadata(&src, request.title.as_deref());
    if let Some(ref t) = meta.title {
        meta.title = Some(format!("{} (Clip)", t));
    }

    let input = AudioInput::ReadOnlyFile {
        path: src.clone(),
        ext: src_ext,
    };

    let _permit = state
        .encode_sem
        .acquire()
        .await
        .map_err(|_| "Encoder pool unavailable".to_string())?;

    let opts = TranscodeOptions {
        format: request.format,
        normalize_volume: false,
        trim_silence: false,
        sample_rate: SampleRateMode::Original,
        clip_range: Some((request.start_secs, request.end_secs)),
    };

    let res = transcode_input_streaming(
        input,
        &output_path,
        opts,
        Some(meta),
        CancellationToken::new(),
        |_| {},
    )
    .await?;

    let (src_artwork, src_ambient, src_url, src_platform) = {
        let list = state.jobs.lock().await;
        let found = list.iter().find(|j| {
            j.output_path.as_deref() == Some(request.source_path.as_str())
                || j.preview_path.as_deref() == Some(request.source_path.as_str())
        });
        (
            found.and_then(|j| j.artwork_url.clone()),
            found.and_then(|j| j.ambient_rgb),
            found
                .map(|j| j.url.clone())
                .unwrap_or_else(|| request.source_path.clone()),
            found
                .map(|j| j.platform)
                .unwrap_or_else(|| infer_platform_from_path(&src)),
        )
    };

    let display_title = format!(
        "{} (Clip)",
        request
            .title
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(stem)
    );

    let new_job = DownloadJob {
        id: Uuid::new_v4().to_string(),
        url: src_url,
        platform: src_platform,
        format: request.format,
        status: JobStatus::Done,
        progress: 100.0,
        title: Some(display_title),
        detail: format!("Clip exported ({:.1}s)", res.duration_secs),
        engine: Some("clip".to_string()),
        source_info: Some(format!(
            "Clip · {:.1}kHz",
            res.sample_rate as f32 / 1000.0
        )),
        artwork_url: src_artwork,
        ambient_rgb: src_ambient,
        waveform: Some(res.waveform),
        duration_secs: Some(res.duration_secs),
        file_size_bytes: Some(res.file_size_bytes),
        lufs: Some(res.lufs),
        true_peak_db: Some(res.true_peak_db),
        downloaded_bytes: None,
        total_bytes: None,
        speed_bps: None,
        output_path: Some(output_path.to_string_lossy().to_string()),
        preview_path: Some(output_path.to_string_lossy().to_string()),
        tracks: None,
        error_log_path: None,
        error_summary: None,
        created_at: Local::now().format("%H:%M").to_string(),
    };

    {
        let mut list = state.jobs.lock().await;
        list.insert(0, new_job.clone());
        save_history(&list);
    }
    let _ = app.emit("job-updated", new_job.clone());

    Ok(new_job)
}

#[tauri::command]
fn copy_file_to_clipboard(path: String) -> Result<(), String> {
    platform::copy_file_to_clipboard(Path::new(&path))
}

#[tauri::command]
fn open_output_folder(subfolder: Option<String>) -> Result<(), String> {
    let settings = load_settings();
    let mut target = PathBuf::from(&settings.output_dir);
    if let Some(sub) = subfolder {
        if !sub.trim().is_empty() {
            target = target.join(sub);
        }
    }
    std::fs::create_dir_all(&target)
        .map_err(|e| format!("Failed creating folder {}: {}", target.display(), e))?;

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&target)
            .spawn()
            .map_err(|e| format!("Failed opening Explorer: {}", e))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&target)
            .spawn()
            .map_err(|e| format!("Failed opening Finder: {}", e))?;
    }
    Ok(())
}

#[tauri::command]
fn open_path_in_os(path: String) -> Result<(), String> {
    let p = PathBuf::from(&path);
    if !p.exists() {
        return Err(format!("Path does not exist: {}", path));
    }

    #[cfg(target_os = "windows")]
    {
        if p.is_file() {
            if p.extension().and_then(|e| e.to_str()) == Some("txt") {
                std::process::Command::new("notepad")
                    .arg(&p)
                    .spawn()
                    .map_err(|e| format!("Failed opening log file: {}", e))?;
            } else {
                std::process::Command::new("explorer")
                    .arg(format!("/select,{}", p.display()))
                    .spawn()
                    .map_err(|e| format!("Failed revealing file: {}", e))?;
            }
        } else {
            std::process::Command::new("explorer")
                .arg(&p)
                .spawn()
                .map_err(|e| format!("Failed opening folder: {}", e))?;
        }
    }
    #[cfg(target_os = "macos")]
    {
        if p.is_file() {
            if p.extension().and_then(|e| e.to_str()) == Some("txt") {
                std::process::Command::new("open")
                    .arg(&p)
                    .spawn()
                    .map_err(|e| format!("Failed opening log file: {}", e))?;
            } else {
                std::process::Command::new("open")
                    .args(["-R", &p.to_string_lossy()])
                    .spawn()
                    .map_err(|e| format!("Failed revealing file: {}", e))?;
            }
        } else {
            std::process::Command::new("open")
                .arg(&p)
                .spawn()
                .map_err(|e| format!("Failed opening folder: {}", e))?;
        }
    }
    Ok(())
}

#[tauri::command]
fn read_links_file(path: String) -> Result<String, String> {
    std::fs::read_to_string(&path).map_err(|e| format!("Failed reading file {}: {}", path, e))
}

#[tauri::command]
fn format_bug_report(job: DownloadJob) -> String {
    let error_text = job
        .error_log_path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_else(|| {
            job.error_summary
                .clone()
                .unwrap_or_else(|| "unknown error".into())
        });

    let trimmed_err: String = error_text.chars().take(900).collect();
    format!(
        "BaD v2.3.0\nplatform: {}\nformat: {}\nurl: {}\n```\n{}\n```",
        job.platform.folder_name(),
        job.format.display_label().to_ascii_lowercase(),
        job.url,
        trimmed_err.trim()
    )
}

#[tauri::command]
fn show_window_ready(app: AppHandle) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some(w) = app.get_webview_window("main") {
        platform::apply_rounded_corners(&w);
        let _ = w.show();
        let _ = w.set_focus();
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = app;
}

#[tauri::command]
fn window_minimize(app: AppHandle) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some(w) = app.get_webview_window("main") {
        let settings = load_settings();
        if settings.minimize_to_tray {
            let _ = w.hide();
        } else {
            let _ = w.minimize();
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = app;
}

#[tauri::command]
fn window_toggle_maximize(app: AppHandle) -> bool {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some(w) = app.get_webview_window("main") {
        let is_max = w.is_maximized().unwrap_or(false);
        if is_max {
            let _ = w.unmaximize();
            return false;
        } else {
            let _ = w.maximize();
            return true;
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = app;
    false
}

#[tauri::command]
async fn graceful_close(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let settings = load_settings();
    state
        .graceful_shutdown(&PathBuf::from(&settings.output_dir))
        .await;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.destroy();
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = app;
    Ok(())
}

#[tauri::command]
fn apply_window_appearance(app: AppHandle, dark: bool, glass_mode: GlassMode) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some(win) = app.get_webview_window("main") {
        platform::apply_window_appearance(&win, dark, glass_mode);
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = (app, dark, glass_mode);
}

/// Custom URI scheme `bad-audio://localhost/<base64url-path>` with HTTP Range support
/// for instant zero-copy playback and scrubbing in the UI waveform player.
fn handle_audio_protocol(
    req: tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    let encoded = req.uri().path().trim_start_matches('/');
    let decoded_bytes = match base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(encoded) {
        Ok(b) => b,
        Err(_) => {
            return tauri::http::Response::builder()
                .status(400)
                .body(b"Invalid audio path".to_vec())
                .unwrap();
        }
    };
    let path_str = match String::from_utf8(decoded_bytes) {
        Ok(s) => s,
        Err(_) => {
            return tauri::http::Response::builder()
                .status(400)
                .body(b"Invalid UTF-8 path".to_vec())
                .unwrap();
        }
    };
    let path = PathBuf::from(&path_str);
    let mut file = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(_) => {
            return tauri::http::Response::builder()
                .status(404)
                .body(b"Audio file not found".to_vec())
                .unwrap();
        }
    };

    let file_len = match file.metadata() {
        Ok(m) => m.len(),
        Err(_) => 0,
    };
    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("wav") => "audio/wav",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        _ => "application/octet-stream",
    };

    if let Some(range_val) = req.headers().get("range").and_then(|v| v.to_str().ok()) {
        if let Some(spec) = range_val.strip_prefix("bytes=") {
            let mut parts = spec.split('-');
            let start = parts
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
                .min(file_len.saturating_sub(1));
            let end = parts
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or_else(|| file_len.saturating_sub(1))
                .min(file_len.saturating_sub(1));

            if end >= start && file_len > 0 {
                let chunk_len = (end - start + 1).min(4 * 1024 * 1024);
                let actual_end = start + chunk_len - 1;
                let mut buf = vec![0u8; chunk_len as usize];
                if file.seek(SeekFrom::Start(start)).is_ok() && file.read_exact(&mut buf).is_ok() {
                    return tauri::http::Response::builder()
                        .status(206)
                        .header("Content-Type", mime)
                        .header("Accept-Ranges", "bytes")
                        .header("Cache-Control", "no-store")
                        .header("Content-Length", chunk_len.to_string())
                        .header(
                            "Content-Range",
                            format!("bytes {}-{}/{}", start, actual_end, file_len),
                        )
                        .header("Access-Control-Allow-Origin", "*")
                        .body(buf)
                        .unwrap();
                }
            }
        }
    }

    let mut all = Vec::with_capacity(file_len as usize);
    let _ = file.read_to_end(&mut all);
    tauri::http::Response::builder()
        .status(200)
        .header("Content-Type", mime)
        .header("Accept-Ranges", "bytes")
        .header("Cache-Control", "no-store")
        .header("Content-Length", all.len().to_string())
        .header("Access-Control-Allow-Origin", "*")
        .body(all)
        .unwrap()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut builder = tauri::Builder::default();

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        builder = builder
            .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.show();
                    let _ = win.unminimize();
                    let _ = win.set_focus();
                }
            }))
            .on_window_event(|window, event| {
                if let WindowEvent::CloseRequested { .. } = event {
                    let state = window.state::<AppState>();
                    let cancels = state.cancels.clone();
                    let out_dir = PathBuf::from(load_settings().output_dir);
                    tauri::async_runtime::spawn(async move {
                        let tokens: Vec<_> = cancels.lock().await.values().cloned().collect();
                        for t in tokens {
                            t.cancel();
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                        sweep_stale_temp_and_part_files(Some(&out_dir));
                    });
                }
            });
    }

    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .register_uri_scheme_protocol("bad-audio", |_ctx, req| handle_audio_protocol(req))
        .setup(|app| {
            // Initialize platform-safe writable paths FIRST (essential on Android!)
            init_app_paths(
                app.path().app_config_dir().ok(),
                app.path().app_cache_dir().ok(),
                app.path().download_dir().ok(),
            );

            let settings = load_settings();
            sweep_stale_temp_and_part_files(Some(&PathBuf::from(&settings.output_dir)));

            let app_state = AppState::new();
            let warm_client = app_state.http_client.clone();
            app.manage(app_state);

            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                if let Some(win) = app.get_webview_window("main") {
                    let dark = matches!(settings.theme_mode, ThemeMode::Dark);
                    platform::apply_window_appearance(&win, dark, settings.glass_mode);

                    let win_fallback = win.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(1800)).await;
                        if !win_fallback.is_visible().unwrap_or(true) {
                            let _ = win_fallback.show();
                        }
                    });
                }

                // Build native system tray menu
                if let Ok(show_item) =
                    MenuItem::with_id(app, "show", "Open BaD", true, None::<&str>)
                {
                    if let (Ok(open_dl), Ok(quit_item)) = (
                        MenuItem::with_id(app, "open_dir", "Open Output Folder", true, None::<&str>),
                        MenuItem::with_id(app, "quit", "Quit", true, None::<&str>),
                    ) {
                        if let Ok(menu) = Menu::with_items(app, &[&show_item, &open_dl, &quit_item])
                        {
                            let mut tray_builder = TrayIconBuilder::new()
                                .menu(&menu)
                                .tooltip("BaD — Batch Audio Downloader")
                                .on_menu_event(|app, event| match event.id.as_ref() {
                                    "show" => {
                                        if let Some(w) = app.get_webview_window("main") {
                                            let _ = w.show();
                                            let _ = w.unminimize();
                                            let _ = w.set_focus();
                                        }
                                    }
                                    "open_dir" => {
                                        let _ = open_output_folder(Some("downloaded".to_string()));
                                    }
                                    "quit" => {
                                        app.exit(0);
                                    }
                                    _ => {}
                                })
                                .on_tray_icon_event(|tray, event| {
                                    if let TrayIconEvent::Click {
                                        button: MouseButton::Left,
                                        button_state: MouseButtonState::Up,
                                        ..
                                    } = event
                                    {
                                        if let Some(w) =
                                            tray.app_handle().get_webview_window("main")
                                        {
                                            let _ = w.show();
                                            let _ = w.unminimize();
                                            let _ = w.set_focus();
                                        }
                                    }
                                });
                            if let Some(icon) = app.default_window_icon() {
                                tray_builder = tray_builder.icon(icon.clone());
                            }
                            let _ = tray_builder.build(app);
                        }
                    }
                }
            }

            // Non-blocking background pre-warm for YouTube visitorData & SoundCloud client_id
            tauri::async_runtime::spawn(async move {
                tokio::join!(
                    youtube::warm_visitor_data(&warm_client),
                    soundcloud::warm_client_id(&warm_client)
                );
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            detect_links,
            preview_link,
            get_settings,
            update_settings,
            get_jobs,
            enqueue_downloads,
            reorder_job,
            cancel_job,
            cancel_all,
            retry_job,
            retry_all_failed,
            remove_job,
            clear_finished,
            reconvert_local_file,
            export_audio_clip,
            copy_file_to_clipboard,
            open_output_folder,
            open_path_in_os,
            read_links_file,
            format_bug_report,
            show_window_ready,
            window_minimize,
            window_toggle_maximize,
            graceful_close,
            apply_window_appearance
        ])
        .run(tauri::generate_context!())
        .expect("error while running BaD (Batch Audio Downloader)");
}

#[cfg(test)]
mod e2e_tests {
    use super::*;
    use crate::models::{AudioFormat, DuplicateMode, FilenameTemplate, Platform, ProgressUpdate};
    use crate::storage::{downloaded_dir_for, write_error_log};
    use std::sync::Arc;
    use tokio::sync::Semaphore;
    use tokio_util::sync::CancellationToken;

    #[test]
    fn audio_format_serde_accepts_ui_and_legacy_variants() {
        for (raw, expected) in [
            ("\"wav\"", AudioFormat::Wav),
            ("\"mp3_128\"", AudioFormat::Mp3128),
            ("\"mp3128\"", AudioFormat::Mp3128),
            ("\"mp3_320\"", AudioFormat::Mp3320),
            ("\"mp3320\"", AudioFormat::Mp3320),
            ("\"ogg\"", AudioFormat::Ogg),
        ] {
            let parsed: AudioFormat = serde_json::from_str(raw).unwrap();
            assert_eq!(parsed, expected);
        }
        assert_eq!(
            serde_json::to_string(&AudioFormat::Mp3128).unwrap(),
            "\"mp3_128\""
        );
        assert_eq!(
            serde_json::to_string(&AudioFormat::Mp3320).unwrap(),
            "\"mp3_320\""
        );
    }

    #[test]
    fn v210_settings_enums_serde_cleanly() {
        assert_eq!(
            serde_json::from_str::<GlassMode>("\"clear\"").unwrap(),
            GlassMode::Clear
        );
        assert_eq!(
            serde_json::from_str::<GlassMode>("\"balanced\"").unwrap(),
            GlassMode::Balanced
        );
        assert_eq!(
            serde_json::from_str::<GlassMode>("\"solid\"").unwrap(),
            GlassMode::Solid
        );
        assert_eq!(
            serde_json::from_str::<ThemeMode>("\"auto\"").unwrap(),
            ThemeMode::Auto
        );
        assert_eq!(
            serde_json::from_str::<SampleRateMode>("\"hz_44100\"").unwrap(),
            SampleRateMode::Hz44100
        );
        assert_eq!(
            serde_json::from_str::<SampleRateMode>("\"hz_48000\"").unwrap(),
            SampleRateMode::Hz48000
        );
    }

    #[tokio::test]
    #[ignore]
    async fn live_end_to_end_all_platforms_all_formats() {
        let base = std::env::temp_dir().join(format!("binatch_v210_e2e_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();

        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(90))
            .build()
            .unwrap();
        let enc_sem = Arc::new(Semaphore::new(2));
        let cancel = CancellationToken::new();
        let settings = AppSettings {
            output_dir: base.to_string_lossy().to_string(),
            default_format: AudioFormat::Mp3320,
            concurrency: 2,
            normalize_volume: false,
            trim_silence: false,
            sample_rate: SampleRateMode::Original,
            duplicate_mode: DuplicateMode::Rename,
            filename_template: FilenameTemplate::ArtistTitle,
            glass_mode: GlassMode::Clear,
            theme_mode: ThemeMode::Auto,
            clipboard_watch: false,
            minimize_to_tray: false,
            prefer_opus: false,
        };
        let noop = |_u: ProgressUpdate| {};

        // 1. YouTube music video (9vqkVfvhl1k) -> WAV + 96-bar waveform + LUFS + Range 206 check
        let yt_dir = downloaded_dir_for(&base, Platform::Youtube).unwrap();
        let yt_music_url =
            "https://www.youtube.com/watch?v=9vqkVfvhl1k&list=RD9vqkVfvhl1k&start_radio=1";

        let yt_wav = youtube::download_native(
            &client,
            yt_music_url,
            &yt_dir,
            AudioFormat::Wav,
            &settings,
            &enc_sem,
            &cancel,
            noop,
        )
        .await
        .expect("YouTube 9vqkVfvhl1k WAV failed");
        let wav_bytes = std::fs::read(&yt_wav.output_path).unwrap();
        assert_eq!(&wav_bytes[0..4], b"RIFF");
        assert_eq!(&wav_bytes[8..12], b"WAVE");
        assert!(wav_bytes.windows(4).any(|w| w == b"INFO"));
        assert_eq!(yt_wav.waveform.as_ref().unwrap().len(), 96);
        assert!(yt_wav.lufs.is_some());
        assert!(yt_wav.true_peak_db.is_some());
        println!(
            "PASS YouTube [9vqkVfvhl1k] WAV: {} ({} bytes, LUFS={:.1}, peak={:.1} dBTP, src={:?})",
            yt_wav.output_path.display(),
            wav_bytes.len(),
            yt_wav.lufs.unwrap(),
            yt_wav.true_peak_db.unwrap(),
            yt_wav.source_info
        );

        let encoded_path = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(yt_wav.output_path.to_string_lossy().as_bytes());
        let range_req = tauri::http::Request::builder()
            .uri(format!("http://bad-audio.localhost/{}", encoded_path))
            .header("range", "bytes=0-4095")
            .body(Vec::new())
            .unwrap();
        let range_resp = handle_audio_protocol(range_req);
        assert_eq!(range_resp.status(), 206);
        assert_eq!(range_resp.body().len(), 4096);
        println!("PASS Audio Protocol HTTP 206 Range on WAV (4096 bytes)");

        // 2. Local Re-Convert (WAV -> OGG) + Interactive Clip Export (2.0s..8.0s -> MP3 320k),
        // ensuring original WAV is NEVER deleted!
        let reconv_path = yt_dir.join("reconverted_test.ogg");
        let reconv_res = transcode_input_streaming(
            AudioInput::ReadOnlyFile {
                path: yt_wav.output_path.clone(),
                ext: "wav".into(),
            },
            &reconv_path,
            TranscodeOptions {
                format: AudioFormat::Ogg,
                normalize_volume: true,
                trim_silence: false,
                sample_rate: SampleRateMode::Hz44100,
                clip_range: None,
            },
            None,
            cancel.clone(),
            |_| {},
        )
        .await
        .expect("Local reconvert WAV->OGG (44.1k + LUFS normalize) failed");
        assert!(yt_wav.output_path.exists(), "Original WAV must remain untouched!");
        let reconv_bytes = std::fs::read(&reconv_path).unwrap();
        assert_eq!(&reconv_bytes[0..4], b"OggS");
        assert_eq!(reconv_res.sample_rate, 44_100);
        println!(
            "PASS Local Re-Convert WAV->OGG (rubato 44.1kHz + ITU-R BS.1770-4): {} B, LUFS={:.1}",
            reconv_bytes.len(),
            reconv_res.lufs
        );

        let clip_path = yt_dir.join("clip_test.mp3");
        let clip_res = transcode_input_streaming(
            AudioInput::ReadOnlyFile {
                path: yt_wav.output_path.clone(),
                ext: "wav".into(),
            },
            &clip_path,
            TranscodeOptions {
                format: AudioFormat::Mp3320,
                normalize_volume: false,
                trim_silence: false,
                sample_rate: SampleRateMode::Original,
                clip_range: Some((2.0, 8.0)),
            },
            None,
            cancel.clone(),
            |_| {},
        )
        .await
        .expect("Clip export failed");
        assert!(yt_wav.output_path.exists(), "Original WAV must remain untouched after clip!");
        assert!(
            (clip_res.duration_secs - 6.0).abs() < 0.35,
            "Expected ~6.0s clip, got {:.2}s",
            clip_res.duration_secs
        );
        println!(
            "PASS Interactive Clip Export (2.0s..8.0s -> MP3 320k): {:.2}s, {} bytes",
            clip_res.duration_secs, clip_res.file_size_bytes
        );

        // 3. YouTube short -> MP3 128k, MP3 320k (+ silence trim + 48kHz rubato), OGG
        let yt_short = "https://www.youtube.com/watch?v=jNQXAC9IVRw";
        let yt_128 = youtube::download_native(
            &client,
            yt_short,
            &yt_dir,
            AudioFormat::Mp3128,
            &settings,
            &enc_sem,
            &cancel,
            noop,
        )
        .await
        .expect("YouTube MP3 128k failed");
        let b128 = std::fs::read(&yt_128.output_path).unwrap();
        assert_eq!(&b128[0..3], b"ID3");

        let mut dsp_settings = settings.clone();
        dsp_settings.normalize_volume = true;
        dsp_settings.trim_silence = true;
        dsp_settings.sample_rate = SampleRateMode::Hz48000;
        let yt_320 = youtube::download_native(
            &client,
            yt_short,
            &yt_dir,
            AudioFormat::Mp3320,
            &dsp_settings,
            &enc_sem,
            &cancel,
            noop,
        )
        .await
        .expect("YouTube MP3 320k (DSP) failed");
        let b320 = std::fs::read(&yt_320.output_path).unwrap();
        assert_eq!(&b320[0..3], b"ID3");

        let yt_ogg = youtube::download_native(
            &client,
            yt_short,
            &yt_dir,
            AudioFormat::Ogg,
            &settings,
            &enc_sem,
            &cancel,
            noop,
        )
        .await
        .expect("YouTube OGG failed");
        let bogg = std::fs::read(&yt_ogg.output_path).unwrap();
        assert_eq!(&bogg[0..4], b"OggS");
        println!(
            "PASS YouTube MP3 128k ({} B), MP3 320k DSP ({} B), OGG ({} B)",
            b128.len(),
            b320.len(),
            bogg.len()
        );

        // 4. SoundCloud -> MP3 320k (in-RAM parallel HLS)
        let sc_dir = downloaded_dir_for(&base, Platform::Soundcloud).unwrap();
        let sc_url = "https://soundcloud.com/rudeboy2025/late-night-melancholy";
        let sc_res = soundcloud::download_native(
            &client,
            sc_url,
            &sc_dir,
            AudioFormat::Mp3320,
            &settings,
            &enc_sem,
            &cancel,
            noop,
        )
        .await
        .expect("SoundCloud MP3 320k failed");
        let sc_bytes = std::fs::read(&sc_res.output_path).unwrap();
        assert_eq!(&sc_bytes[0..3], b"ID3");
        assert_eq!(sc_res.waveform.as_ref().unwrap().len(), 96);
        println!(
            "PASS SoundCloud MP3 320k: {} bytes, LUFS={:?}",
            sc_bytes.len(),
            sc_res.lufs
        );

        // 5. Bandcamp -> Smart MP3 128k Pass-Through (zero generational loss!) + OGG
        let bc_dir = downloaded_dir_for(&base, Platform::Bandcamp).unwrap();
        let bc_url = "https://c418.bandcamp.com/track/minecraft";
        let bc_pass = bandcamp::download_native(
            &client,
            bc_url,
            &bc_dir,
            AudioFormat::Mp3128,
            &settings,
            &enc_sem,
            &cancel,
            noop,
        )
        .await
        .expect("Bandcamp MP3 128k pass-through failed");
        assert!(
            bc_pass
                .source_info
                .as_deref()
                .unwrap_or("")
                .contains("Direct"),
            "Expected Bandcamp MP3 128k Direct Pass-Through, got {:?}",
            bc_pass.source_info
        );
        let bc_ogg = bandcamp::download_native(
            &client,
            bc_url,
            &bc_dir,
            AudioFormat::Ogg,
            &settings,
            &enc_sem,
            &cancel,
            noop,
        )
        .await
        .expect("Bandcamp OGG failed");
        let bc_bytes = std::fs::read(&bc_ogg.output_path).unwrap();
        assert_eq!(&bc_bytes[0..4], b"OggS");
        println!(
            "PASS Bandcamp MP3 128k Pass-Through ({:?}) & OGG ({} bytes)",
            bc_pass.source_info,
            bc_bytes.len()
        );

        // 6. Fast oEmbed Link Preview check
        let preview = fetch_link_preview(&client, yt_short)
            .await
            .expect("oEmbed link preview failed");
        assert!(!preview.title.is_empty());
        println!("PASS Link Preview: {} ({:?})", preview.title, preview.author);

        // 7. Clean Error Log check (zero AI slop)
        let bad_err = youtube::download_native(
            &client,
            "https://www.youtube.com/watch?v=00000000000",
            &yt_dir,
            AudioFormat::Wav,
            &settings,
            &enc_sem,
            &cancel,
            noop,
        )
        .await
        .expect_err("Expected invalid YouTube ID to fail");
        let log_path = write_error_log(
            &base,
            Platform::Youtube,
            "https://www.youtube.com/watch?v=00000000000",
            AudioFormat::Wav,
            &bad_err,
        )
        .unwrap();
        let log_text = std::fs::read_to_string(&log_path).unwrap();
        assert!(log_text.contains("platform: youtube"));
        assert!(!log_text.contains("Pure Rust"));
        assert!(!log_text.contains("===="));
        println!("PASS Clean Error Log:\n{}", log_text);

        let _ = std::fs::remove_dir_all(&base);
    }
}
