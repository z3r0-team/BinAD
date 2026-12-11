use chrono::Local;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::models::{
    AppSettings, AudioFormat, DownloadJob, DuplicateMode, FilenameTemplate, GlassMode, JobStatus,
    Platform, SampleRateMode, ThemeMode, TrackEntry,
};

const SESSION_CACHE_TTL_SECS: u64 = 6 * 3600;

static APP_CONFIG_DIR: OnceLock<PathBuf> = OnceLock::new();
static APP_CACHE_DIR: OnceLock<PathBuf> = OnceLock::new();
static APP_OUTPUT_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn init_app_paths(
    config_dir: Option<PathBuf>,
    cache_dir: Option<PathBuf>,
    download_dir: Option<PathBuf>,
) {
    if let Some(c) = config_dir {
        let _ = fs::create_dir_all(&c);
        let _ = APP_CONFIG_DIR.set(c);
    }
    if let Some(t) = cache_dir {
        let _ = fs::create_dir_all(&t);
        let _ = APP_CACHE_DIR.set(t);
    }
    #[cfg(target_os = "android")]
    {
        let out = download_dir
            .map(|d| d.join("BaD"))
            .or_else(|| APP_CONFIG_DIR.get().map(|c| c.join("BaD")));
        if let Some(o) = out {
            let _ = fs::create_dir_all(&o);
            let _ = APP_OUTPUT_DIR.set(o);
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = download_dir;
}

pub fn temp_dir_path() -> PathBuf {
    if let Some(dir) = APP_CACHE_DIR.get() {
        return dir.clone();
    }
    std::env::temp_dir()
}

pub fn default_output_dir() -> PathBuf {
    if let Some(dir) = APP_OUTPUT_DIR.get() {
        return dir.clone();
    }
    if let Some(docs) = dirs::document_dir() {
        return docs.join("BaD");
    }
    if let Some(home) = dirs::home_dir() {
        return home.join("Documents").join("BaD");
    }
    PathBuf::from("BaD")
}

pub fn config_dir_path() -> PathBuf {
    if let Some(dir) = APP_CONFIG_DIR.get() {
        return dir.clone();
    }
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("com.binnn.bad")
}

fn settings_file_path() -> PathBuf {
    config_dir_path().join("settings.json")
}

fn history_file_path() -> PathBuf {
    config_dir_path().join("history.json")
}

fn session_cache_path() -> PathBuf {
    config_dir_path().join("session_cache.json")
}

pub fn clients_override_path() -> PathBuf {
    config_dir_path().join("clients.json")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionCache {
    pub yt_visitor_data: Option<String>,
    pub yt_saved_at: u64,
    pub sc_client_id: Option<String>,
    pub sc_saved_at: u64,
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn load_session_cache() -> SessionCache {
    if let Ok(raw) = fs::read_to_string(session_cache_path()) {
        if let Ok(c) = serde_json::from_str::<SessionCache>(&raw) {
            return c;
        }
    }
    SessionCache::default()
}

pub fn get_cached_yt_visitor() -> Option<String> {
    let c = load_session_cache();
    if now_epoch_secs().saturating_sub(c.yt_saved_at) < SESSION_CACHE_TTL_SECS {
        return c.yt_visitor_data;
    }
    None
}

pub fn save_cached_yt_visitor(visitor: &str) {
    let mut c = load_session_cache();
    c.yt_visitor_data = Some(visitor.to_string());
    c.yt_saved_at = now_epoch_secs();
    let _ = fs::create_dir_all(config_dir_path());
    if let Ok(json) = serde_json::to_string_pretty(&c) {
        let _ = fs::write(session_cache_path(), json);
    }
}

pub fn get_cached_sc_client_id() -> Option<String> {
    let c = load_session_cache();
    if now_epoch_secs().saturating_sub(c.sc_saved_at) < SESSION_CACHE_TTL_SECS {
        return c.sc_client_id;
    }
    None
}

pub fn save_cached_sc_client_id(cid: &str) {
    let mut c = load_session_cache();
    c.sc_client_id = Some(cid.to_string());
    c.sc_saved_at = now_epoch_secs();
    let _ = fs::create_dir_all(config_dir_path());
    if let Ok(json) = serde_json::to_string_pretty(&c) {
        let _ = fs::write(session_cache_path(), json);
    }
}

pub fn load_settings() -> AppSettings {
    let path = settings_file_path();
    let legacy_defaults: Vec<String> = [
        dirs::download_dir().map(|d| d.join("B(IN)ATCH AUDIO DOWNLOADER")),
        dirs::document_dir().map(|d| d.join("B(IN)ATCH AUDIO DOWNLOADER")),
    ]
    .into_iter()
    .flatten()
    .map(|p| p.to_string_lossy().to_string())
    .collect();

    if let Ok(content) = fs::read_to_string(&path) {
        if let Ok(mut settings) = serde_json::from_str::<AppSettings>(&content) {
            if !settings.output_dir.trim().is_empty() {
                if legacy_defaults
                    .iter()
                    .any(|old| old.eq_ignore_ascii_case(settings.output_dir.trim()))
                {
                    settings.output_dir = default_output_dir().to_string_lossy().to_string();
                    let _ = save_settings(&settings);
                }
                settings.concurrency = settings.concurrency.clamp(1, 4);
                return settings;
            }
        }
    }

    AppSettings {
        output_dir: default_output_dir().to_string_lossy().to_string(),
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
    }
}

pub fn save_settings(settings: &AppSettings) -> Result<(), String> {
    let path = settings_file_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {}", e))?;
    }
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("Failed to serialize settings: {}", e))?;
    fs::write(&path, json).map_err(|e| format!("Failed to save settings: {}", e))?;
    Ok(())
}

pub fn load_history() -> Vec<DownloadJob> {
    let path = history_file_path();
    if let Ok(content) = fs::read_to_string(&path) {
        if let Ok(mut jobs) = serde_json::from_str::<Vec<DownloadJob>>(&content) {
            jobs.retain(|j| {
                matches!(
                    j.status,
                    JobStatus::Done | JobStatus::Failed | JobStatus::Cancelled
                )
            });
            jobs.truncate(100);
            return jobs;
        }
    }
    Vec::new()
}

pub fn save_history(jobs: &[DownloadJob]) {
    let path = history_file_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let finished: Vec<&DownloadJob> = jobs
        .iter()
        .filter(|j| {
            matches!(
                j.status,
                JobStatus::Done | JobStatus::Failed | JobStatus::Cancelled
            )
        })
        .take(100)
        .collect();
    if let Ok(json) = serde_json::to_string(&finished) {
        let _ = fs::write(&path, json);
    }
}

pub fn sweep_stale_temp_and_part_files(base_dir: Option<&Path>) {
    let tmp = temp_dir_path();
    if let Ok(entries) = fs::read_dir(&tmp) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("bad_") || name.starts_with("binatch_") || name.starts_with("bindrop_") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    if let Some(base) = base_dir {
        let dl_root = base.join("downloaded");
        sweep_part_files_recursive(&dl_root, 0);
    }
}

fn sweep_part_files_recursive(dir: &Path, depth: usize) {
    if depth > 3 {
        return;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                sweep_part_files_recursive(&path, depth + 1);
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.starts_with('.') && name.ends_with(".part") {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }
}

pub fn downloaded_dir_for(base_dir: &Path, platform: Platform) -> Result<PathBuf, String> {
    let dir = base_dir.join("downloaded").join(platform.folder_name());
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create output directory {}: {}", dir.display(), e))?;
    Ok(dir)
}

pub fn failed_dir_for(base_dir: &Path, platform: Platform) -> Result<PathBuf, String> {
    let dir = base_dir.join("not_downloaded").join(platform.folder_name());
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create error log directory {}: {}", dir.display(), e))?;
    Ok(dir)
}

pub fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            _ => c,
        })
        .collect();

    let mut trimmed = cleaned.trim().trim_matches('.').to_string();
    while trimmed.contains("  ") {
        trimmed = trimmed.replace("  ", " ");
    }

    if trimmed.is_empty() {
        trimmed = "audio".to_string();
    }

    let upper = trimmed.to_ascii_uppercase();
    let reserved = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
        "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if reserved.contains(&upper.as_str()) {
        trimmed = format!("_{}", trimmed);
    }

    if trimmed.chars().count() > 110 {
        trimmed = trimmed.chars().take(110).collect::<String>().trim().to_string();
    }

    trimmed
}

pub fn format_track_stem(artist: &str, title: &str, template: FilenameTemplate) -> String {
    let a = artist.trim();
    let t = title.trim();
    match template {
        FilenameTemplate::TitleOnly => {
            if t.is_empty() {
                "audio".to_string()
            } else {
                t.to_string()
            }
        }
        FilenameTemplate::ArtistTitle => {
            if a.is_empty() || t.to_ascii_lowercase().starts_with(&a.to_ascii_lowercase()) {
                t.to_string()
            } else if t.is_empty() {
                a.to_string()
            } else {
                format!("{} - {}", a, t)
            }
        }
    }
}

pub fn resolve_output_file(
    dir: &Path,
    stem: &str,
    ext: &str,
    duplicate_mode: DuplicateMode,
) -> (PathBuf, bool) {
    let safe_stem = sanitize_filename(stem);
    let candidate = dir.join(format!("{}.{}", safe_stem, ext));
    if !candidate.exists() {
        return (candidate, false);
    }
    if duplicate_mode == DuplicateMode::Skip {
        return (candidate, true);
    }
    for i in 2..1000 {
        let next = dir.join(format!("{} ({}).{}", safe_stem, i, ext));
        if !next.exists() {
            return (next, false);
        }
    }
    let ts = Local::now().format("%Y%m%d_%H%M%S");
    (dir.join(format!("{}_{}.{}", safe_stem, ts, ext)), false)
}

/// Writes a clean UTF-8 `.m3u8` playlist inside an album/playlist folder in exact track order.
pub fn write_m3u8_playlist(folder: &Path, playlist_name: &str, tracks: &[TrackEntry]) {
    if tracks.len() < 2 {
        return;
    }
    let mut out = String::from("#EXTM3U\r\n");
    for tr in tracks {
        let p = Path::new(&tr.output_path);
        let rel = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| tr.output_path.clone());
        let dur = tr.duration_secs.map(|d| d.round() as i64).unwrap_or(-1);
        out.push_str(&format!("#EXTINF:{},{}\r\n{}\r\n", dur, tr.title, rel));
    }
    let fname = format!("{}.m3u8", sanitize_filename(playlist_name));
    let _ = fs::write(folder.join(fname), out);
}

pub fn url_slug(url: &str) -> String {
    let raw = url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let tail = raw.rsplit('/').next().unwrap_or("item");
    let slug = sanitize_filename(tail);
    let truncated: String = slug.chars().take(48).collect();
    if truncated.is_empty() {
        "item".to_string()
    } else {
        truncated
    }
}

pub fn write_error_log(
    base_dir: &Path,
    platform: Platform,
    url: &str,
    format: AudioFormat,
    error_detail: &str,
) -> Result<PathBuf, String> {
    let dir = failed_dir_for(base_dir, platform)?;
    let now = Local::now();
    let ts = now.format("%Y%m%d_%H%M%S");
    let slug = url_slug(url);
    let (log_path, _) = resolve_output_file(
        &dir,
        &format!("{}_{}_error", ts, slug),
        "txt",
        DuplicateMode::Rename,
    );

    let body = format!(
        "time: {}\r\n\
         platform: {}\r\n\
         format: {}\r\n\
         url: {}\r\n\
         error: {}\r\n",
        now.format("%Y-%m-%d %H:%M:%S %z"),
        platform.folder_name(),
        format.display_label().to_ascii_lowercase(),
        url,
        error_detail.trim().replace("\r\n", "\n").replace('\n', "\r\n")
    );

    fs::write(&log_path, body)
        .map_err(|e| format!("Failed to write error log {}: {}", log_path.display(), e))?;
    Ok(log_path)
}
