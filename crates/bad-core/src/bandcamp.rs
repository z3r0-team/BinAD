use futures_util::StreamExt;
use regex::Regex;
use reqwest::Client;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::artwork::fetch_artwork;
use crate::audio::{transcode_input_streaming, TrackMetadata, TranscodeOptions};
use crate::models::{AppSettings, AudioFormat, JobStatus, ProgressUpdate, TrackEntry};
use crate::net::download_smart_input;
use crate::storage::{
    format_track_stem, resolve_output_file, sanitize_filename, write_m3u8_playlist,
};

#[derive(Debug, Clone)]
pub struct NativeDownloadResult {
    pub title: String,
    pub output_path: PathBuf,
    pub preview_path: Option<PathBuf>,
    pub engine: String,
    pub source_info: Option<String>,
    pub artwork_url: Option<String>,
    pub ambient_rgb: Option<[u8; 3]>,
    pub waveform: Option<Vec<u8>>,
    pub duration_secs: Option<f32>,
    pub file_size_bytes: Option<u64>,
    pub lufs: Option<f32>,
    pub true_peak_db: Option<f32>,
    pub tracks: Option<Vec<TrackEntry>>,
    pub skipped: bool,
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
        4.0,
        None,
        "Fetching Bandcamp page...".to_string(),
    ));

    let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

    let html = tokio::select! {
        _ = cancel.cancelled() => return Err("Cancelled by user".to_string()),
        res = client.get(url).header(reqwest::header::USER_AGENT, ua).send() => {
            res.map_err(|e| format!("Bandcamp request failed: {}", e))?
               .error_for_status()
               .map_err(|e| format!("Bandcamp HTTP error: {}", e))?
               .text()
               .await
               .map_err(|e| format!("Failed reading Bandcamp page: {}", e))?
        }
    };

    let re = Regex::new(r#"data-tralbum="([^"]+)""#).unwrap();
    let caps = re
        .captures(&html)
        .ok_or_else(|| "Not a valid Bandcamp track/album page (data-tralbum missing)".to_string())?;

    let decoded = html_escape::decode_html_entities(&caps[1]).to_string();
    let tralbum: Value = serde_json::from_str(&decoded)
        .map_err(|e| format!("Failed parsing Bandcamp metadata: {}", e))?;

    let artist = tralbum
        .get("artist")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown Artist")
        .trim()
        .to_string();

    let album_title = tralbum
        .get("current")
        .and_then(|c| c.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or("Bandcamp Audio")
        .trim()
        .to_string();

    let release_year = tralbum
        .pointer("/current/release_date")
        .and_then(|v| v.as_str())
        .and_then(|s| s.split_whitespace().find(|w| w.len() == 4 && w.chars().all(|c| c.is_ascii_digit())))
        .map(|s| s.to_string());

    let art_url = tralbum
        .get("art_id")
        .and_then(|v| v.as_u64())
        .map(|id| format!("https://f4.bcbits.com/img/a{}_10.jpg", id));

    let tracks = tralbum
        .get("trackinfo")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "No tracks found in Bandcamp metadata".to_string())?;

    let total_listed = tracks.len();
    let streamable: Vec<(usize, usize, String, String)> = tracks
        .iter()
        .enumerate()
        .filter_map(|(idx, t)| {
            let title = t
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("Track")
                .trim()
                .to_string();
            let stream_url = t
                .get("file")
                .and_then(|f| f.get("mp3-128"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())?;
            let track_num = t
                .get("track_num")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize)
                .unwrap_or(idx + 1);
            Some((idx, track_num, title, stream_url))
        })
        .collect();

    if streamable.is_empty() {
        return Err("No streamable tracks exposed on this Bandcamp page".to_string());
    }

    // Spawn artwork fetch in parallel so audio download starts with zero delay!
    let art_client = client.clone();
    let art_url_clone = art_url.clone();
    let artwork_task = tokio::spawn(async move {
        match art_url_clone {
            Some(u) => fetch_artwork(&art_client, &u).await,
            None => None,
        }
    });

    let is_album = streamable.len() > 1;
    let display_title = if is_album {
        format!("{} - {} ({} tracks)", artist, album_title, streamable.len())
    } else {
        format!("{} - {}", artist, streamable[0].2)
    };

    on_progress(ProgressUpdate {
        status: JobStatus::Downloading,
        progress: 8.0,
        title: Some(display_title.clone()),
        detail: if is_album {
            format!("Downloading {} tracks...", streamable.len())
        } else {
            "Downloading...".to_string()
        },
        artwork_url: art_url.clone(),
        ambient_rgb: None,
        source_info: Some("MP3 128k".to_string()),
        downloaded_bytes: None,
        total_bytes: None,
        speed_bps: None,
    });

    let target_dir = if is_album {
        let folder = output_dir.join(sanitize_filename(&format!("{} - {}", artist, album_title)));
        fs::create_dir_all(&folder)
            .map_err(|e| format!("Failed creating album folder: {}", e))?;
        folder
    } else {
        output_dir.to_path_buf()
    };

    let artwork = artwork_task.await.ok().flatten();
    let ambient_rgb = artwork.as_ref().map(|a| a.ambient_rgb);
    let total_count = streamable.len();

    // Parallel album tracks (up to 3 concurrent tracks!)
    let parallel_tracks = if is_album {
        settings.concurrency.clamp(2, 3)
    } else {
        1
    };

    let completed_tracks = Arc::new(AtomicUsize::new(0));
    let mut track_slots: Vec<Option<(TrackEntry, bool, bool)>> = vec![None; total_count];
    let mut last_err = String::new();

    let mut stream = futures_util::stream::iter(streamable.into_iter().enumerate())
        .map(|(slot_idx, (_raw_idx, track_num, track_title, stream_url))| {
            let client = client.clone();
            let target_dir = target_dir.clone();
            let artist = artist.clone();
            let album_title = album_title.clone();
            let release_year = release_year.clone();
            let artwork = artwork.clone();
            let art_url = art_url.clone();
            let display_title = display_title.clone();
            let settings = settings.clone();
            let encode_sem = encode_sem.clone();
            let cancel = cancel.clone();
            let on_progress = on_progress.clone();
            let completed = completed_tracks.clone();

            async move {
                if cancel.is_cancelled() {
                    return Err("Cancelled by user".to_string());
                }

                let stem = if is_album {
                    format!("{:02} - {}", track_num, track_title)
                } else {
                    format_track_stem(&artist, &track_title, settings.filename_template)
                };
                let (final_path, skipped) = resolve_output_file(
                    &target_dir,
                    &stem,
                    format.extension(),
                    settings.duplicate_mode,
                );

                if skipped {
                    let size = fs::metadata(&final_path).map(|m| m.len()).ok();
                    let done_n = completed.fetch_add(1, Ordering::Relaxed) + 1;
                    let entry = TrackEntry {
                        title: track_title,
                        output_path: final_path.to_string_lossy().to_string(),
                        duration_secs: None,
                        file_size_bytes: size,
                        waveform: None,
                        lufs: None,
                        true_peak_db: None,
                    };
                    on_progress(ProgressUpdate {
                        status: JobStatus::Downloading,
                        progress: ((done_n as f32 / total_count as f32) * 98.0).min(98.0),
                        title: Some(display_title),
                        detail: format!("Skipped existing ({}/{})", done_n, total_count),
                        artwork_url: art_url,
                        ambient_rgb,
                        source_info: Some("MP3 128k".to_string()),
                        downloaded_bytes: None,
                        total_bytes: None,
                        speed_bps: None,
                    });
                    return Ok((slot_idx, entry, true, false));
                }

                let cb_dl = on_progress.clone();
                let dt_dl = display_title.clone();
                let art_dl = art_url.clone();
                let tt_dl = track_title.clone();
                let comp_dl = completed.clone();

                let audio_input = download_smart_input(
                    &client,
                    &stream_url,
                    ua,
                    "mp3",
                    None,
                    &cancel,
                    move |got, total_b, speed| {
                        let frac = total_b
                            .map(|t| (got as f32 / t.max(1) as f32).clamp(0.0, 1.0))
                            .unwrap_or(0.5);
                        let done_so_far = comp_dl.load(Ordering::Relaxed);
                        let pct = if is_album {
                            (((done_so_far as f32 + frac * 0.6) / total_count as f32) * 96.0)
                                .clamp(6.0, 96.0)
                        } else {
                            (8.0 + frac * 56.0).min(64.0)
                        };
                        cb_dl(ProgressUpdate {
                            status: JobStatus::Downloading,
                            progress: pct,
                            title: Some(dt_dl.clone()),
                            detail: if is_album {
                                format!("Track {}/{}: {}", (done_so_far + 1).min(total_count), total_count, tt_dl)
                            } else {
                                format!("Downloading ({:.0}%)", frac * 100.0)
                            },
                            artwork_url: art_dl.clone(),
                            ambient_rgb,
                            source_info: Some("MP3 128k".to_string()),
                            downloaded_bytes: Some(got),
                            total_bytes: total_b,
                            speed_bps: Some(speed),
                        });
                    },
                )
                .await?;

                let _enc_permit = encode_sem
                    .acquire()
                    .await
                    .map_err(|_| "Encoder pool closed".to_string())?;

                let meta = TrackMetadata {
                    title: Some(track_title.clone()),
                    artist: Some(artist),
                    album: if is_album { Some(album_title) } else { None },
                    year: release_year,
                    artwork,
                };

                let cb_enc = on_progress.clone();
                let dt_enc = display_title.clone();
                let art_enc = art_url.clone();
                let fmt_label = format.display_label();
                let comp_enc = completed.clone();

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
                        let done_so_far = comp_enc.load(Ordering::Relaxed);
                        let pct = if is_album {
                            (((done_so_far as f32 + 0.6 + frac * 0.4) / total_count as f32) * 98.0)
                                .clamp(10.0, 98.0)
                        } else {
                            (64.0 + frac * 35.0).min(99.0)
                        };
                        cb_enc(ProgressUpdate {
                            status: JobStatus::Converting,
                            progress: pct,
                            title: Some(dt_enc.clone()),
                            detail: format!("Encoding {} ({:.0}%)", fmt_label, frac * 100.0),
                            artwork_url: art_enc.clone(),
                            ambient_rgb,
                            source_info: Some("MP3 128k".to_string()),
                            downloaded_bytes: None,
                            total_bytes: None,
                            speed_bps: None,
                        });
                    },
                )
                .await?;

                completed.fetch_add(1, Ordering::Relaxed);

                let entry = TrackEntry {
                    title: track_title,
                    output_path: final_path.to_string_lossy().to_string(),
                    duration_secs: Some(info.duration_secs),
                    file_size_bytes: Some(info.file_size_bytes),
                    waveform: Some(info.waveform),
                    lufs: Some(info.lufs),
                    true_peak_db: Some(info.true_peak_db),
                };

                Ok((slot_idx, entry, false, info.pass_through))
            }
        })
        .buffer_unordered(parallel_tracks);

    while let Some(res) = stream.next().await {
        match res {
            Ok((idx, entry, skipped, pt)) => {
                track_slots[idx] = Some((entry, skipped, pt));
            }
            Err(e) => {
                if cancel.is_cancelled() {
                    return Err("Cancelled by user".to_string());
                }
                last_err = e;
            }
        }
    }
    drop(stream);

    let mut ordered_tracks: Vec<TrackEntry> = Vec::new();
    let mut all_skipped = true;
    let mut any_passthrough = false;
    let mut total_size = 0u64;
    let mut total_dur = 0.0f32;

    for slot in track_slots.into_iter().flatten() {
        let (entry, skipped, pt) = slot;
        if !skipped {
            all_skipped = false;
        }
        if pt {
            any_passthrough = true;
        }
        total_size += entry.file_size_bytes.unwrap_or(0);
        total_dur += entry.duration_secs.unwrap_or(0.0);
        ordered_tracks.push(entry);
    }

    if ordered_tracks.is_empty() {
        return Err(if last_err.is_empty() {
            "All Bandcamp tracks failed to download".to_string()
        } else {
            last_err
        });
    }

    if is_album {
        write_m3u8_playlist(&target_dir, &format!("{} - {}", artist, album_title), &ordered_tracks);
    }

    let first = &ordered_tracks[0];
    let first_path = PathBuf::from(&first.output_path);
    let result_path = if is_album {
        target_dir
    } else {
        first_path.clone()
    };

    let src_tag = if is_album {
        if ordered_tracks.len() < total_listed {
            format!("{}/{} tracks · MP3 128k", ordered_tracks.len(), total_listed)
        } else {
            format!("{} tracks · MP3 128k", ordered_tracks.len())
        }
    } else if any_passthrough {
        "MP3 128k · Direct".to_string()
    } else {
        "MP3 128k · 44.1kHz".to_string()
    };

    Ok(NativeDownloadResult {
        title: if is_album {
            format!("{} - {} ({} tracks)", artist, album_title, ordered_tracks.len())
        } else {
            display_title
        },
        output_path: result_path,
        preview_path: Some(first_path),
        engine: "bandcamp".to_string(),
        source_info: Some(src_tag),
        artwork_url: art_url,
        ambient_rgb,
        waveform: first.waveform.clone(),
        duration_secs: if is_album {
            (total_dur > 0.0).then_some(total_dur)
        } else {
            first.duration_secs
        },
        file_size_bytes: (total_size > 0).then_some(total_size),
        lufs: first.lufs,
        true_peak_db: first.true_peak_db,
        tracks: if is_album { Some(ordered_tracks) } else { None },
        skipped: all_skipped,
    })
}
