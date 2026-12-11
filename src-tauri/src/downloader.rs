use reqwest::Client;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use tauri::window::{ProgressBarState, ProgressBarStatus};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use tauri::Manager;
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, Semaphore};
use tokio_util::sync::CancellationToken;

use bad_core::bandcamp;
use bad_core::models::{
    AppSettings, AudioFormat, DownloadJob, JobStatus, Platform, ProgressUpdate,
};
use bad_core::soundcloud;
use bad_core::storage::{
    downloaded_dir_for, load_history, load_settings, save_history,
    sweep_stale_temp_and_part_files, write_error_log,
};
use bad_core::youtube;

pub struct AppState {
    pub jobs: Arc<Mutex<Vec<DownloadJob>>>,
    pub cancels: Arc<Mutex<HashMap<String, CancellationToken>>>,
    pub net_sem: Arc<Mutex<Arc<Semaphore>>>,
    pub encode_sem: Arc<Semaphore>,
    pub http_client: Client,
}

impl AppState {
    pub fn new() -> Self {
        let settings = load_settings();
        let initial_jobs = load_history();
        let http_client = Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .connect_timeout(std::time::Duration::from_secs(20))
            .pool_max_idle_per_host(12)
            .redirect(reqwest::redirect::Policy::limited(10))
            .build()
            .expect("Failed to initialize HTTP client");

        // Adaptive CPU encoder pool decoupled from network downloads (2-4 workers based on core count)
        let cpu_workers = std::thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(2, 4))
            .unwrap_or(2);

        Self {
            jobs: Arc::new(Mutex::new(initial_jobs)),
            cancels: Arc::new(Mutex::new(HashMap::new())),
            net_sem: Arc::new(Mutex::new(Arc::new(Semaphore::new(
                settings.concurrency.clamp(1, 4),
            )))),
            encode_sem: Arc::new(Semaphore::new(cpu_workers)),
            http_client,
        }
    }

    pub async fn set_concurrency(&self, n: usize) {
        let mut guard = self.net_sem.lock().await;
        *guard = Arc::new(Semaphore::new(n.clamp(1, 4)));
    }

    pub async fn reorder_job(&self, job_id: &str, target_index: usize) -> Vec<DownloadJob> {
        let mut list = self.jobs.lock().await;
        if let Some(pos) = list.iter().position(|j| j.id == job_id) {
            let item = list.remove(pos);
            let idx = target_index.min(list.len());
            list.insert(idx, item);
            save_history(&list);
        }
        list.clone()
    }

    pub async fn graceful_shutdown(&self, base_dir: &Path) {
        let tokens: Vec<_> = {
            let map = self.cancels.lock().await;
            map.values().cloned().collect()
        };
        let had_active = !tokens.is_empty();
        for t in tokens {
            t.cancel();
        }
        if had_active {
            tokio::time::sleep(std::time::Duration::from_millis(140)).await;
        }
        sweep_stale_temp_and_part_files(Some(base_dir));
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub async fn sync_taskbar_progress(app: &AppHandle, jobs: &[DownloadJob]) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };

    let active: Vec<&DownloadJob> = jobs
        .iter()
        .filter(|j| {
            matches!(
                j.status,
                JobStatus::Queued
                    | JobStatus::Detecting
                    | JobStatus::Downloading
                    | JobStatus::Converting
            )
        })
        .collect();

    if active.is_empty() {
        let _ = win.set_progress_bar(ProgressBarState {
            status: Some(ProgressBarStatus::None),
            progress: None,
        });
        return;
    }

    let sum: f32 = active.iter().map(|j| j.progress.clamp(0.0, 100.0)).sum();
    let avg = (sum / active.len() as f32).round().clamp(1.0, 99.0) as u64;

    let _ = win.set_progress_bar(ProgressBarState {
        status: Some(ProgressBarStatus::Normal),
        progress: Some(avg),
    });
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub async fn sync_taskbar_progress(_app: &AppHandle, _jobs: &[DownloadJob]) {}

#[allow(clippy::too_many_arguments)]
pub fn spawn_download_job(
    app: AppHandle,
    state_jobs: Arc<Mutex<Vec<DownloadJob>>>,
    cancels: Arc<Mutex<HashMap<String, CancellationToken>>>,
    net_sem: Arc<Semaphore>,
    encode_sem: Arc<Semaphore>,
    http_client: Client,
    job: DownloadJob,
    settings: AppSettings,
) {
    let cancel_token = CancellationToken::new();
    let job_id_map = job.id.clone();
    let token_for_map = cancel_token.clone();
    let cancels_for_insert = cancels.clone();

    tokio::spawn(async move {
        {
            let mut map = cancels_for_insert.lock().await;
            map.insert(job_id_map.clone(), token_for_map);
        }

        let _net_permit = tokio::select! {
            _ = cancel_token.cancelled() => {
                finalize_cancelled(&app, &state_jobs, &cancels, &job_id_map).await;
                return;
            }
            p = net_sem.acquire() => match p {
                Ok(p) => p,
                Err(_) => return,
            }
        };

        let job_id = job.id.clone();
        let url = job.url.clone();
        let platform = job.platform;
        let format = job.format;
        let base_dir = PathBuf::from(&settings.output_dir);

        let app_cb = app.clone();
        let jobs_cb = state_jobs.clone();
        let id_cb = job_id.clone();

        let update_job = move |upd: ProgressUpdate| {
            let app_clone = app_cb.clone();
            let jobs_clone = jobs_cb.clone();
            let id_clone = id_cb.clone();
            tokio::spawn(async move {
                let (updated, snapshot) = {
                    let mut list = jobs_clone.lock().await;
                    let mut found = None;
                    if let Some(item) = list.iter_mut().find(|j| j.id == id_clone) {
                        if item.status == JobStatus::Cancelled {
                            return;
                        }
                        item.status = upd.status;
                        item.progress = upd.progress;
                        if let Some(t) = upd.title {
                            item.title = Some(t);
                        }
                        if let Some(a) = upd.artwork_url {
                            item.artwork_url = Some(a);
                        }
                        if let Some(rgb) = upd.ambient_rgb {
                            item.ambient_rgb = Some(rgb);
                        }
                        if let Some(s) = upd.source_info {
                            item.source_info = Some(s);
                        }
                        item.downloaded_bytes = upd.downloaded_bytes;
                        item.total_bytes = upd.total_bytes;
                        item.speed_bps = upd.speed_bps;
                        item.detail = upd.detail;
                        found = Some(item.clone());
                    }
                    (found, list.clone())
                };
                if let Some(ev) = updated {
                    let _ = app_clone.emit("job-updated", ev);
                    sync_taskbar_progress(&app_clone, &snapshot).await;
                }
            });
        };

        if platform == Platform::Unknown {
            let reason = format!(
                "Unsupported link (expected YouTube, SoundCloud, or Bandcamp): {}",
                url
            );
            finalize_failure(
                &app,
                &state_jobs,
                &cancels,
                &job_id,
                &base_dir,
                platform,
                &url,
                format,
                "detector",
                &reason,
            )
            .await;
            return;
        }

        let output_dir = match downloaded_dir_for(&base_dir, platform) {
            Ok(d) => d,
            Err(e) => {
                finalize_failure(
                    &app,
                    &state_jobs,
                    &cancels,
                    &job_id,
                    &base_dir,
                    platform,
                    &url,
                    format,
                    "storage",
                    &e,
                )
                .await;
                return;
            }
        };

        let result: Result<bandcamp::NativeDownloadResult, (String, String)> = match platform {
            Platform::Youtube => youtube::download_native(
                &http_client,
                &url,
                &output_dir,
                format,
                &settings,
                &encode_sem,
                &cancel_token,
                update_job,
            )
            .await
            .map_err(|e| ("youtube".to_string(), e)),
            Platform::Soundcloud => soundcloud::download_native(
                &http_client,
                &url,
                &output_dir,
                format,
                &settings,
                &encode_sem,
                &cancel_token,
                update_job,
            )
            .await
            .map_err(|e| ("soundcloud".to_string(), e)),
            Platform::Bandcamp => bandcamp::download_native(
                &http_client,
                &url,
                &output_dir,
                format,
                &settings,
                &encode_sem,
                &cancel_token,
                update_job,
            )
            .await
            .map_err(|e| ("bandcamp".to_string(), e)),
            Platform::Unknown => unreachable!(),
        };

        if cancel_token.is_cancelled() {
            finalize_cancelled(&app, &state_jobs, &cancels, &job_id).await;
            return;
        }

        match result {
            Ok(res) => {
                {
                    let mut map = cancels.lock().await;
                    map.remove(&job_id);
                }
                let (updated, snapshot) = {
                    let mut list = state_jobs.lock().await;
                    let mut found = None;
                    if let Some(item) = list.iter_mut().find(|j| j.id == job_id) {
                        item.status = JobStatus::Done;
                        item.progress = 100.0;
                        item.title = Some(res.title);
                        item.engine = Some(res.engine);
                        if res.source_info.is_some() {
                            item.source_info = res.source_info;
                        }
                        if res.artwork_url.is_some() {
                            item.artwork_url = res.artwork_url;
                        }
                        if res.ambient_rgb.is_some() {
                            item.ambient_rgb = res.ambient_rgb;
                        }
                        item.waveform = res.waveform;
                        item.duration_secs = res.duration_secs;
                        item.file_size_bytes = res.file_size_bytes;
                        item.lufs = res.lufs;
                        item.true_peak_db = res.true_peak_db;
                        item.tracks = res.tracks;
                        item.downloaded_bytes = None;
                        item.total_bytes = None;
                        item.speed_bps = None;
                        item.output_path = Some(res.output_path.to_string_lossy().to_string());
                        item.preview_path = res
                            .preview_path
                            .as_ref()
                            .map(|p| p.to_string_lossy().to_string());
                        item.detail = if res.skipped {
                            format!("Already exists in downloaded/{}", platform.folder_name())
                        } else {
                            format!("Saved to downloaded/{}", platform.folder_name())
                        };
                        item.error_log_path = None;
                        item.error_summary = None;
                        found = Some(item.clone());
                    }
                    save_history(&list);
                    (found, list.clone())
                };
                if let Some(ev) = updated {
                    let _ = app.emit("job-updated", ev);
                }
                sync_taskbar_progress(&app, &snapshot).await;
            }
            Err((engine, err_msg)) => {
                finalize_failure(
                    &app,
                    &state_jobs,
                    &cancels,
                    &job_id,
                    &base_dir,
                    platform,
                    &url,
                    format,
                    &engine,
                    &err_msg,
                )
                .await;
            }
        }
    });
}

async fn finalize_cancelled(
    app: &AppHandle,
    state_jobs: &Arc<Mutex<Vec<DownloadJob>>>,
    cancels: &Arc<Mutex<HashMap<String, CancellationToken>>>,
    job_id: &str,
) {
    {
        let mut map = cancels.lock().await;
        map.remove(job_id);
    }
    let (updated, snapshot) = {
        let mut list = state_jobs.lock().await;
        let mut found = None;
        if let Some(item) = list.iter_mut().find(|j| j.id == job_id) {
            item.status = JobStatus::Cancelled;
            item.progress = 0.0;
            item.speed_bps = None;
            item.detail = "Cancelled".to_string();
            found = Some(item.clone());
        }
        save_history(&list);
        (found, list.clone())
    };
    if let Some(ev) = updated {
        let _ = app.emit("job-updated", ev);
    }
    sync_taskbar_progress(app, &snapshot).await;
}

#[allow(clippy::too_many_arguments)]
async fn finalize_failure(
    app: &AppHandle,
    state_jobs: &Arc<Mutex<Vec<DownloadJob>>>,
    cancels: &Arc<Mutex<HashMap<String, CancellationToken>>>,
    job_id: &str,
    base_dir: &PathBuf,
    platform: Platform,
    url: &str,
    format: AudioFormat,
    engine: &str,
    error_detail: &str,
) {
    {
        let mut map = cancels.lock().await;
        map.remove(job_id);
    }
    let log_path = write_error_log(base_dir, platform, url, format, error_detail).ok();
    let short_err = summarize_error(error_detail);

    let (updated, snapshot) = {
        let mut list = state_jobs.lock().await;
        let mut found = None;
        if let Some(item) = list.iter_mut().find(|j| j.id == job_id) {
            item.status = JobStatus::Failed;
            item.progress = 0.0;
            item.engine = Some(engine.to_string());
            item.speed_bps = None;
            item.error_log_path = log_path.as_ref().map(|p| p.to_string_lossy().to_string());
            item.error_summary = Some(short_err.clone());
            item.detail = format!("Failed — log saved to not_downloaded/{}", platform.folder_name());
            found = Some(item.clone());
        }
        save_history(&list);
        (found, list.clone())
    };
    if let Some(ev) = updated {
        let _ = app.emit("job-updated", ev);
    }
    sync_taskbar_progress(app, &snapshot).await;
}

fn summarize_error(raw: &str) -> String {
    raw.lines()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())
        .unwrap_or("Download failed")
        .chars()
        .take(160)
        .collect()
}
