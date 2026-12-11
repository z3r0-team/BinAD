pub mod artwork;
pub mod audio;
pub mod bandcamp;
pub mod detector;
pub mod dsp;
pub mod models;
pub mod net;
pub mod soundcloud;
pub mod storage;
pub mod youtube;

use id3::TagLike;
use reqwest::Client;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::audio::TrackMetadata;
use crate::bandcamp::NativeDownloadResult;
use crate::models::{AppSettings, AudioFormat, Platform, ProgressUpdate};

/// Builds the default pooled HTTP client used by both GUI and CLI.
pub fn build_http_client() -> Result<Client, String> {
    Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .connect_timeout(std::time::Duration::from_secs(20))
        .pool_max_idle_per_host(12)
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()
        .map_err(|e| format!("Failed to initialize HTTP client: {}", e))
}

/// Reads local ID3 metadata and cover art (if present) for local re-convert or clip operations.
pub fn read_local_metadata(source_path: &Path, fallback_title: Option<&str>) -> TrackMetadata {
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

/// High-level multi-platform native download dispatcher shared across GUI and CLI.
#[allow(clippy::too_many_arguments)]
pub async fn download_for_platform<F>(
    client: &Client,
    platform: Platform,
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
    match platform {
        Platform::Youtube => {
            youtube::download_native(
                client,
                url,
                output_dir,
                format,
                settings,
                encode_sem,
                cancel,
                on_progress,
            )
            .await
        }
        Platform::Soundcloud => {
            soundcloud::download_native(
                client,
                url,
                output_dir,
                format,
                settings,
                encode_sem,
                cancel,
                on_progress,
            )
            .await
        }
        Platform::Bandcamp => {
            bandcamp::download_native(
                client,
                url,
                output_dir,
                format,
                settings,
                encode_sem,
                cancel,
                on_progress,
            )
            .await
        }
        Platform::Unknown => Err(format!(
            "Unsupported URL (expected YouTube, SoundCloud, or Bandcamp): {}",
            url
        )),
    }
}
